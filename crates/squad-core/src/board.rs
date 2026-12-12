use crate::cmds::{Exit, Ops};
use crate::fence;
use crate::journal::{int_of, or_empty, resolved};
use crate::json::Value;
use crate::queue::text;
use crate::status::{channel_name, channel_responder, lead_repos, queue_id, STEPS};
use crate::{iso, slug, Clock, Engine, Store};
use std::io;

pub const REACTIONS: [&str; 2] = ["👍", "👎"];
pub const POST_USAGE: &str =
    "usage: bin/squad post <project> <thread|-> <text> [--attach <file>]... [--schema <name> --data <json>]";
const HEADS: [&str; 4] = ["✅", "⏳", "❓", "🔴"];
const NEEDS_YOU: [&str; 3] = ["needs you", "нужно от тебя", "потрібно від тебе"];
const ASIDES: [&str; 4] = ["approve", "reject", "rework", "defer"];
const UNPORTED: &str = "not supported by this binary";

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Which chars of `said` sit in a backtick span or a fenced block.
fn code_chars(cs: &[char]) -> Vec<bool> {
    let mut code = vec![false; cs.len()];
    let fence = |i: usize| cs[i..].starts_with(&['`', '`', '`']);
    let mut i = 0;
    while i < cs.len() {
        if fence(i) {
            let end = (i + 3..cs.len())
                .find(|&j| fence(j))
                .map_or(cs.len(), |j| j + 3);
            code[i..end].iter_mut().for_each(|c| *c = true);
            i = end;
        } else if cs[i] == '`' {
            let end = (i + 1..cs.len())
                .find(|&j| cs[j] == '`')
                .map_or(i + 1, |j| j + 1);
            code[i..end].iter_mut().for_each(|c| *c = true);
            i = end;
        } else {
            i += 1;
        }
    }
    code
}

/// The `@name` mentions of `said`, each with whether it sits in code. A name ends at a boundary: one followed by a
/// letter, digit, `_` or `/` is a different, unknown token and is returned whole.
fn mention_names(said: &str) -> Vec<(String, bool)> {
    let cs: Vec<char> = said.chars().collect();
    let code = code_chars(&cs);
    let name_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    let mut out = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let after_ok = i == 0 || !(word(cs[i - 1]) || matches!(cs[i - 1], '.' | '@' | '/'));
        let first = cs
            .get(i + 1)
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if cs[i] == '@' && after_ok && first {
            let mut len = cs[i + 1..]
                .iter()
                .take(81)
                .take_while(|c| name_char(**c))
                .count();
            if cs.get(i + 1 + len).is_some_and(|c| word(*c) || *c == '/') {
                len += cs[i + 1 + len..]
                    .iter()
                    .take_while(|c| word(**c) || matches!(**c, '-' | '/'))
                    .count();
            }
            out.push((cs[i + 1..i + 1 + len].iter().collect(), code[i]));
            i += 1 + len;
        } else {
            i += 1;
        }
    }
    out
}

fn opens_with_state(said: &str) -> bool {
    let Some(rest) = HEADS.iter().find_map(|h| said.strip_prefix(h)) else {
        return false;
    };
    let Some(nl) = rest.find('\n') else {
        return false;
    };
    let rest = rest[nl..].trim_start_matches('\n').trim_start_matches('*');
    NEEDS_YOU.iter().any(|phrase| {
        let n = phrase.chars().count();
        let head: String = rest.chars().take(n).collect();
        head.to_lowercase() == *phrase
            && rest[head.len()..].trim_start_matches('*').starts_with(':')
    })
}

fn aside(said: &str) -> bool {
    let lower = said.trim_start().to_lowercase();
    let verb = ASIDES.iter().any(|v| {
        lower
            .strip_prefix(v)
            .is_some_and(|r| !r.chars().next().is_some_and(word))
    });
    verb || said.trim_end().ends_with('?')
}

fn squeeze_blank_lines(said: &str) -> String {
    let mut out = String::new();
    let mut run = 0;
    for c in said.chars() {
        run = if c == '\n' { run + 1 } else { 0 };
        if run <= 2 {
            out.push(c);
        }
    }
    out
}

fn size_words(max: u64) -> String {
    if max.is_multiple_of(1024 * 1024) {
        format!("{} MB", max / (1024 * 1024))
    } else {
        format!("{max} bytes")
    }
}

fn file_name(src: &str) -> String {
    let base = src.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let safe: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    match safe.trim_start_matches(['.', '-']) {
        "" => "file".into(),
        s => s.into(),
    }
}

fn with_project(p: &str, ev: Value) -> Value {
    let mut out = vec![("project".to_string(), Value::str(p))];
    if let Value::Obj(m) = ev {
        out.extend(m);
    }
    Value::Obj(out)
}

pub(crate) fn lead_thread(ops: &dyn Ops, fix: &str) -> Exit {
    Exit(format!(
        "ERROR [squad-lead-thread]: a lead answers in the thread it was addressed in; only the owner or the chief opens a topic.\nFIX: {fix}\nREF: {}",
        ops.head_ref()
    ))
}

fn strs(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

fn list(items: &[String]) -> Value {
    Value::Arr(items.iter().map(|s| Value::str(s)).collect())
}

impl<S: Store, C: Clock> Engine<S, C> {
    fn need_project(&self, p: &str) -> Result<(), Exit> {
        if self.exists(&format!("{p}/SQUAD.md")) {
            return Ok(());
        }
        Err(Exit(format!(
            "squad: no project {p}: start it with /squad {p}, bin/squad start {p} or bin/squad channel {p}"
        )))
    }

    fn thread_arg(&self, p: &str, t: &str, new: bool, ops: &dyn Ops) -> Result<String, Exit> {
        if t == "-" && new {
            let at = self.clock.stamp(self.clock.now()).replacen('T', "-", 1);
            return Ok(format!("t-{at}-{}", ops.hex4()));
        }
        if !self.known_thread(p, t) {
            let hint = if new { "; `-` opens a new one" } else { "" };
            return Err(Exit(format!("squad: no thread {t} in #{p}{hint}")));
        }
        Ok(self.thread(p, t))
    }

    fn is_card(&self, p: &str, t: &str) -> bool {
        self.journal(p, t).starts_with(&format!("{p}/cards/"))
    }

    fn member(&self, p: &str, name: &str) -> Option<String> {
        if name == "you" || name == "owner" {
            return Some("owner".into());
        }
        let (kind, rest) = name.split_once('-').unwrap_or((name, ""));
        let ok = match kind {
            "lead" | "coordinator" => slug(rest, 81) && self.exists(&format!("{rest}/SQUAD.md")),
            "worker" => slug(rest, 81) && self.exists(&format!("{p}/cards/{rest}.md")),
            _ => matches!(name, "reviewer" | "ci"),
        };
        ok.then(|| name.to_string())
    }

    /// The lead that answers a message in free channel `p` that mentions nobody, if the channel names one.
    fn responder_lead(&self, p: &str) -> Option<String> {
        let md = self.text_of(&format!("{p}/SQUAD.md"));
        if !self.free_channel(p) {
            return None;
        }
        channel_responder(&md)
            .filter(|r| self.exists(&format!("{r}/SQUAD.md")))
            .map(|r| format!("lead-{r}"))
    }

    /// A free channel's settings: its responder and the actors that took part.
    pub fn channel_settings(&self, p: &str) -> Value {
        let md = self.text_of(&format!("{p}/SQUAD.md"));
        let responder = channel_responder(&md);
        let mut members = vec!["owner".to_string()];
        members.extend(responder.iter().map(|r| format!("lead-{r}")));
        for (t, _) in self.threads(p).unwrap_or_default() {
            for e in self.events(p, &t) {
                members.push(text(&e, "actor").to_string());
                members.extend(strs(e.get("mentions")));
            }
        }
        members.retain(|m| self.member(p, m).is_some());
        let mut seen = Vec::new();
        members.retain(|m| {
            let new = !seen.contains(m);
            seen.push(m.clone());
            new
        });
        Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("channel".into(), Value::str("free")),
            ("name".into(), channel_name(&md)),
            (
                "responder".into(),
                responder.map_or(Value::Null, Value::Str),
            ),
            ("members".into(), list(&members)),
        ])
    }

    fn mentions(&self, p: &str, said: &str) -> Result<Vec<String>, Exit> {
        let mut out: Vec<String> = Vec::new();
        for (name, in_code) in mention_names(said) {
            let m = match self.member(p, &name) {
                Some(m) => m,
                // In a free channel `@<project>` is `@lead-<project>`; a project in code is not a mention.
                None if self.free_channel(p)
                    && slug(&name, 81)
                    && self.exists(&format!("{name}/SQUAD.md"))
                    && !self.free_channel(&name) =>
                {
                    if in_code {
                        continue;
                    }
                    format!("lead-{name}")
                }
                None => {
                    return Err(Exit(format!(
                        "squad: no member @{name} in #{p}: @you, @lead-<project>, @coordinator-<project>, \
                         @worker-<card>, @reviewer, @ci"
                    )))
                }
            };
            if !out.contains(&m) {
                out.push(m);
            }
        }
        Ok(out)
    }

    fn open_cards(&self, p: &str) -> Vec<String> {
        let names = self.store.list(&format!("{p}/cards")).unwrap_or_default();
        names
            .iter()
            .filter_map(|n| n.strip_suffix(".md"))
            .filter(|k| {
                let w = fence::read(&self.store, &format!("{p}/workers/{k}.json"));
                !matches!(
                    text(&w, "status"),
                    "done" | "failed" | "unmet" | "verified" | "cancelled"
                )
            })
            .map(String::from)
            .collect()
    }

    fn attachments(
        &self,
        p: &str,
        t: &str,
        files: &[String],
        ops: &dyn Ops,
    ) -> Result<Vec<Value>, Exit> {
        let max = self.config_or_default(p).limits.max_bytes as u64;
        let mut out = Vec::new();
        for src in files {
            let name = src.trim_end_matches('/').rsplit('/').next().unwrap_or(src);
            let Some(size) = ops.outside_size(src) else {
                return Err(Exit(format!("squad: no file {src}")));
            };
            if size > max {
                return Err(Exit(format!(
                    "squad: {name} is over {}; attach the part that matters",
                    size_words(max)
                )));
            }
            let bytes = ops.outside_bytes(src)?;
            if bytes.len() as u64 > max {
                return Err(Exit(format!(
                    "squad: {name} is over {}; attach the part that matters",
                    size_words(max)
                )));
            }
            let kinds = ops.secrets(&String::from_utf8_lossy(&bytes));
            if !kinds.is_empty() {
                return Err(Exit(format!(
                    "squad: {name} holds a secret ({}); attach it without the value",
                    kinds.join(", ")
                )));
            }
            let journal = self.journal(p, t);
            let dir = format!("{}/{t}", journal.rsplit_once('/').map_or("", |(d, _)| d));
            let safe = file_name(src);
            let (mut dst, mut n) = (format!("{dir}/{safe}"), 1);
            while self.exists(&dst) || self.store.is_dir(&dst) {
                n += 1;
                dst = format!("{dir}/{n}-{safe}");
            }
            self.store.write(&dst, &bytes)?;
            out.push(Value::Obj(vec![
                (
                    "name".into(),
                    Value::str(dst.rsplit('/').next().unwrap_or(&dst)),
                ),
                ("path".into(), Value::Str(ops.shown(&dst))),
                ("bytes".into(), Value::int(bytes.len() as i64)),
            ]));
        }
        Ok(out)
    }

    fn partner(&self, p: &str) -> String {
        let repos = lead_repos(&self.text_of(&format!("{p}/SQUAD.md")));
        if !repos.is_empty() && self.lead_ref(p).0.is_empty() {
            format!("coordinator-{p}")
        } else {
            format!("lead-{p}")
        }
    }

    fn free_channel(&self, q: &str) -> bool {
        let md = format!("{q}/SQUAD.md");
        self.exists(&md) && lead_repos(&self.text_of(&md)).is_empty()
    }

    fn targets(&self, p: &str, t: &str, who: &str, said: &[String], attached: bool) -> Vec<String> {
        let mut to: Vec<String> = said
            .iter()
            .filter(|m| *m != who && *m != "owner")
            .cloned()
            .collect();
        let desk = who.split('-').next() == Some("desktop");
        // In a free channel a message with no lead to reach (no mention, or only @reviewer, @ci, another channel)
        // goes to the responder.
        let no_lead = if self.free_channel(p) {
            !to.iter().any(|m| {
                m.strip_prefix("lead-")
                    .is_some_and(|q| !self.free_channel(q))
            })
        } else {
            to.is_empty()
        };
        if (who == "owner" || desk) && no_lead {
            let asked = self
                .events(p, t)
                .into_iter()
                .filter(|e| strs(e.get("mentions")).iter().any(|m| m == "owner"))
                .map(|e| text(&e, "actor").to_string())
                .rfind(|a| a != "owner" && a != "squad");
            to.push(
                asked
                    .or_else(|| self.responder_lead(p))
                    .unwrap_or_else(|| self.partner(p)),
            );
        }
        let worker = format!("worker-{t}");
        if self.is_card(p, t) && attached && who != worker && !to.contains(&worker) {
            to.push(worker);
        }
        to
    }

    fn wake(
        &self,
        p: &str,
        t: &str,
        ev: &Value,
        to: &str,
        words: bool,
        ops: &dyn Ops,
    ) -> io::Result<Option<String>> {
        let (kind, q) = to.split_once('-').unwrap_or((to, ""));
        let owner = text(ev, "actor") == "owner";
        if kind == "lead" && self.free_channel(q) {
            if q != p {
                return Ok(Some(format!(
                    "{to}: not woken, #{q} is a free channel whose threads answer in their own sessions; write in #{q}"
                )));
            }
            return Ok(None);
        }
        if kind == "lead" || kind == "coordinator" {
            let f = self.deliver(q, p, t, ev, words, ops)?;
            let summon = if owner { self.summon(q) } else { String::new() };
            return Ok(Some(format!("{to}: {f}{summon}")));
        }
        if kind == "worker" {
            return self.to_worker(p, q, ev, ops).map(Some);
        }
        Ok(None)
    }

    fn deliver(
        &self,
        q: &str,
        p: &str,
        t: &str,
        ev: &Value,
        words: bool,
        ops: &dyn Ops,
    ) -> io::Result<String> {
        let n = int_of(ev.get("n"));
        let now = self.clock.now();
        let path = format!(
            "{q}/inbox/{}-{p}-{t}-{n}-{}.md",
            self.clock.stamp(now),
            ops.hex4()
        );
        let said = text(ev, "text").trim();
        let actor = text(ev, "actor");
        let body = format!(
            "squad: {actor} in #{p}, thread {t}, message {n}:\n\n{said}\n\n\
             Answer in the thread: bin/squad post {p} {t} \"<reply>\"\n"
        );
        self.store.write(&path, body.as_bytes())?;
        let rel = ops.shown(&path);
        if words && actor == "owner" {
            let row = Value::Obj(vec![
                ("ts".into(), Value::Str(iso(now))),
                ("session_id".into(), Value::Str(format!("squad-tell-{q}"))),
                ("source".into(), Value::str("squad-post")),
                ("inbox".into(), Value::str(&rel)),
                ("prompt".into(), Value::str(said)),
            ]);
            ops.root_append(&format!("runs/.turns/squad-tell-{q}.jsonl"), &row)?;
        }
        // ponytail: a sleeping lead (lead.asleep) is not resumed here, as in tell; the message waits in inbox/.
        Ok(rel)
    }

    fn summon(&self, q: &str) -> String {
        let c = fence::read(&self.store, &format!("{q}/coordinator.json"));
        let running = c.get("session").is_some_and(Value::truthy)
            && !c.get("ended").is_some_and(Value::truthy);
        let repos = lead_repos(&self.text_of(&format!("{q}/SQUAD.md")));
        if repos.is_empty() || !self.lead_ref(q).0.is_empty() || running {
            return String::new();
        }
        // ponytail: the one-off coordinator is not started from the binary; the message waits in inbox/.
        "; no session started, the message waits in inbox/: the Rust squad starts no coordinator yet".into()
    }

    fn to_worker(&self, p: &str, key: &str, ev: &Value, ops: &dyn Ops) -> io::Result<String> {
        let files: Vec<String> = match ev.get("attachments") {
            Some(Value::Arr(a)) => a.iter().map(|f| text(f, "path").to_string()).collect(),
            _ => Vec::new(),
        };
        let ts = text(ev, "ts");
        let said = text(ev, "text").trim();
        let mut para = format!(
            "\n## {}, {} UTC (thread message {})\n\n{said}\n",
            text(ev, "actor"),
            ts.chars().take(16).collect::<String>().replace('T', " "),
            int_of(ev.get("n"))
        );
        if !files.is_empty() {
            para.push_str(&format!("\nattachments: {}\n", files.join(", ")));
        }
        let add = |path: &str| self.store.append(path, &mut |_| para.clone().into_bytes());
        add(&format!("{p}/cards/{key}.md"))?;
        let w = fence::read(&self.store, &format!("{p}/workers/{key}.json"));
        let status = text(&w, "status");
        let task = text(&w, "task_id");
        // ponytail: a worker with no task_id has no step; no adapter is asked to find its run.
        let past_contract = !task.is_empty()
            && STEPS[1..]
                .iter()
                .any(|(_, f)| ops.root_file(&format!("runs/{task}/{f}")).is_some());
        let owner = text(ev, "actor") == "owner";
        let (f, told) = if status == "running" && !past_contract {
            ("md", "it reads them at its next step")
        } else if owner
            && matches!(
                status,
                "running" | "waits_owner" | "failed" | "unmet" | "verified" | "stalled"
            )
        {
            (
                "rework.md",
                "they wait for its verdict, then start a rework round",
            )
        } else {
            return Ok(format!(
                "worker-{key}: in its card, which its next run starts from"
            ));
        };
        add(&format!("{p}/news/{key}.{f}"))?;
        if owner && !said.is_empty() && !task.is_empty() && status != "queued" {
            ops.request_add(task, said)?;
        }
        Ok(format!("worker-{key}: in its card; {told}"))
    }

    fn waits_on_decision(&self, p: &str, t: &str) -> bool {
        if self.is_card(p, t) {
            let w = fence::read(&self.store, &format!("{p}/workers/{t}.json"));
            if !queue_id(p, &w).is_empty() {
                return true;
            }
        }
        let evs = self.events(p, t);
        let asked = evs
            .iter()
            .rposition(|e| text(e, "schema") == "decision@1")
            .map(|i| {
                (
                    i,
                    text(evs[i].get("data").unwrap_or(&Value::Null), "id").to_string(),
                )
            });
        asked.is_some_and(|(i, id)| {
            !evs[i..]
                .iter()
                .any(|e| text(e, "type") == "decision" && text(e, "id") == id)
        })
    }

    pub fn post(
        &self,
        p: &str,
        t: &str,
        said: &str,
        attach: &[String],
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        self.need_project(p)?;
        let who = ops.actor();
        let mut said = said.trim().to_string();
        if said.starts_with('/') {
            return Err(Exit(format!("squad: post: a slash command is {UNPORTED}")));
        }
        let mut attach = attach.to_vec();
        if who == "owner" {
            let found: Vec<String> = ops
                .local_files(&said)
                .into_iter()
                .filter(|f| ops.outside_size(f).is_some())
                .collect();
            for f in &found {
                said = said.replace(f.as_str(), "");
            }
            said = squeeze_blank_lines(&said).trim().to_string();
            attach.extend(found);
        }
        if said.is_empty() && attach.is_empty() {
            return Err(Exit(POST_USAGE.into()));
        }
        let role = who.split('-').next().unwrap_or("");
        if t == "-" && matches!(role, "lead" | "coordinator") {
            let to = match self.lead_file(p) {
                Some(id) => format!("answer the owner in the lead chat: squad post <p> {id} \"<text>\""),
                None => "find the lead chat with squad lead-chat <p>, then answer the owner there: squad post <p> <lead chat> \"<text>\"".to_string(),
            };
            return Err(lead_thread(
                ops,
                &format!("{to}; a card's talk goes in the card's thread; for a choice, squad ask <p> <question> --thread <thread> --option <a> --option <b>."),
            ));
        }
        if matches!(role, "lead" | "coordinator")
            && said.chars().count() > 140
            && !opens_with_state(&said)
        {
            return Err(Exit(
                "ERROR [squad-post-head]: a lead's message longer than 140 characters opens with its state.\n\
                 FIX: first line ✅ Done, ⏳ Working, ❓ Need you or 🔴 Broken (in the owner's language); second line \
                 `Needs you: <one action>` or `Needs you: nothing`; then at most 3 short lines.\n\
                 REF: "
                    .to_string()
                    + &ops.head_ref(),
            ));
        }
        let mut t = self.thread_arg(p, t, true, ops)?;
        let named = self.mentions(p, &said)?;
        if who.starts_with("lead-")
            && named.iter().any(|m| m == "owner")
            && !self.exists(&format!("{p}/cards/{t}.md"))
        {
            let mut about: Vec<String> = self
                .open_cards(p)
                .iter()
                .filter(|k| self.card_from(p, k).as_deref() == Some(t.as_str()))
                .map(|k| self.thread(p, k))
                .collect();
            about.sort();
            about.dedup();
            if about.len() == 1 {
                t = about.remove(0);
            }
        }
        if who == "owner" && !said.is_empty() && !aside(&said) && self.waits_on_decision(p, &t) {
            return Err(Exit(format!(
                "squad: post: thread {t} waits on your decision; a reply that reworks it is {UNPORTED}"
            )));
        }
        let to = self.targets(p, &t, &who, &named, !attach.is_empty());
        if who == "owner"
            && to.iter().any(|m| m.strip_prefix("lead-") == Some(p))
            && self.free_channel(p)
        {
            return Err(Exit(format!(
                "squad: post: a free channel's thread session is {UNPORTED}"
            )));
        }
        let files = self.attachments(p, &t, &attach, ops)?;
        self.reopen_if_resolved(p, &t, &who)?;
        let data = vec![
            ("mentions", list(&named)),
            ("attachments", Value::Arr(files)),
        ];
        let ev = self.event(p, &t, "message", &who, Value::Str(said), data)?;
        let mut woke = Vec::new();
        let mut leads = Vec::new();
        for m in &to {
            let res = self.wake(p, &t, &ev, m, who == "owner", ops);
            if let Some(q) = m.strip_prefix("lead-") {
                if res.is_ok() && !self.free_channel(q) {
                    leads.push(m.clone());
                }
            }
            match res {
                Ok(Some(x)) if !x.is_empty() => woke.push(x),
                Ok(_) => {}
                Err(e) => woke.push(format!("{m}: not woken: {e}")),
            }
        }
        let mut out = with_project(p, ev);
        out.set("woke", list(&woke));
        if self.free_channel(p) {
            out.set("leads", list(&leads));
        }
        Ok(out)
    }

    pub fn mark_read(
        &self,
        p: &str,
        t: &str,
        upto: Option<&str>,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        self.need_project(p)?;
        let t = self.thread_arg(p, t, false, ops)?;
        let who = ops.actor();
        let n = self.events(p, &t).len() as i64;
        let to = match upto {
            None => n,
            Some(u) => match u.parse::<i64>() {
                Ok(k) if u.bytes().all(|c| c.is_ascii_digit()) && (1..=n).contains(&k) => k,
                _ => {
                    return Err(Exit(format!(
                        "squad: thread {t} has no message {u} (1 to {n})"
                    )))
                }
            },
        };
        let mut now = 0;
        self.locked(&format!("{p}/reads.json"), |r| {
            let mut mine = or_empty(r.get(&who));
            now = to.max(int_of(mine.get(&t)));
            mine.set(&t, Value::int(now));
            r.set(&who, mine);
            Ok(())
        })?;
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("thread".into(), Value::Str(t)),
            ("read".into(), Value::int(now)),
        ]))
    }

    pub fn react(
        &self,
        p: &str,
        t: &str,
        n: &str,
        emoji: &str,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        self.need_project(p)?;
        if !REACTIONS.contains(&emoji) {
            return Err(Exit("squad: a reaction is 👍 or 👎".into()));
        }
        let evs = self.events(p, &self.thread_arg(p, t, false, ops)?);
        let k = n
            .parse::<usize>()
            .ok()
            .filter(|k| n.bytes().all(|c| c.is_ascii_digit()) && (1..=evs.len()).contains(k));
        let Some(target) = k
            .map(|k| &evs[k - 1])
            .filter(|e| text(e, "type") == "message")
        else {
            return Err(Exit(format!("squad: thread {t} has no message {n}")));
        };
        let who = ops.actor();
        let author = text(target, "actor").to_string();
        if who == "owner" && author.strip_prefix("lead-") == Some(p) && self.free_channel(p) {
            return Err(Exit(format!(
                "squad: react: a free channel's thread session is {UNPORTED}"
            )));
        }
        let asked = strs(target.get("mentions")).iter().any(|m| m == "owner");
        let yes = emoji == "👍" && asked && who == "owner";
        let quote: String = text(target, "text")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(80)
            .collect();
        let note = format!(
            "{emoji} on your message {n} «{quote}»{}",
            if yes {
                ": a yes to your question, go ahead"
            } else {
                ""
            }
        );
        let data = vec![
            ("target", Value::int(k.unwrap_or(0) as i64)),
            ("emoji", Value::str(emoji)),
            ("mentions", list(std::slice::from_ref(&author))),
        ];
        let ev = self.event(p, t, "reaction", &who, Value::Str(note), data)?;
        let woke: Vec<String> = self
            .wake(p, t, &ev, &author, false, ops)?
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect();
        let mut out = with_project(p, ev);
        out.set("woke", list(&woke));
        Ok(out)
    }

    pub fn resolve(&self, p: &str, t: &str, ops: &dyn Ops) -> Result<Value, Exit> {
        self.need_project(p)?;
        let t = self.thread_arg(p, t, false, ops)?;
        let role = ops.actor();
        if matches!(role.split('-').next(), Some("lead" | "coordinator"))
            && self.lead_file(p).as_deref() == Some(t.as_str())
        {
            return Err(Exit("squad: resolve: the lead chat stays open".into()));
        }
        if self.is_card(p, &t) {
            return Err(Exit(format!(
                "squad: {t} is a card's thread; it ends with an outcome: bin/squad end {p} {t} \
                 <complete|fail|release|block|cancel>"
            )));
        }
        if resolved(&self.events(p, &t)) {
            return Ok(Value::Obj(vec![
                ("project".into(), Value::str(p)),
                ("thread".into(), Value::Str(t)),
                ("resolved".into(), Value::Bool(true)),
            ]));
        }
        Ok(with_project(
            p,
            self.event(p, &t, "resolve", &ops.actor(), Value::Null, Vec::new())?,
        ))
    }

    pub fn settle(&self, p: &str, t: &str, ops: &dyn Ops) -> Result<Value, Exit> {
        self.need_project(p)?;
        if ops.actor() != "owner" {
            return Err(Exit(
                "squad: settle is the owner's: it shapes their inbox".into(),
            ));
        }
        let t = self.thread_arg(p, t, false, ops)?;
        let n = self.events(p, &t).len() as i64;
        self.locked(&format!("{p}/board.json"), |b| {
            let mut settled = or_empty(b.get("settled"));
            settled.set(&t, Value::int(n));
            b.set("settled", settled);
            Ok(())
        })?;
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("thread".into(), Value::Str(t)),
            ("settled".into(), Value::int(n)),
        ]))
    }

    pub fn board_call(&self, cmd: &str, mut a: Vec<String>, ops: &dyn Ops) -> Result<Value, Exit> {
        let p = a[1].clone();
        if cmd == "post" {
            let files = take_opts(&mut a, "--attach")?;
            let named = a.len() > 4 && a[a.len() - 2] == "--as";
            for flag in ["--schema", "--data", "--as"] {
                if a.iter().any(|x| x == flag) && (flag != "--as" || named) {
                    return Err(Exit(format!(
                        "squad: post {flag}: not supported by this binary"
                    )));
                }
            }
            if a.len() < 3 {
                return Err(Exit(POST_USAGE.into()));
            }
            return self.post(&p, &a[2], &a[3..].join(" "), &files, ops);
        }
        if a.len() < 3 {
            return Err(Exit(format!(
                "usage: bin/squad {cmd} <project> <thread> ..."
            )));
        }
        match cmd {
            "react" if a.len() < 5 => Err(Exit(
                "usage: bin/squad react <project> <thread> <message n> <👍|👎>".into(),
            )),
            "react" => self.react(&p, &a[2], &a[3], &a[4], ops),
            "resolve" => self.resolve(&p, &a[2], ops),
            "settle" => self.settle(&p, &a[2], ops),
            _ => self.mark_read(&p, &a[2], a.get(3).map(String::as_str), ops),
        }
    }
}

fn take_opts(a: &mut Vec<String>, name: &str) -> Result<Vec<String>, Exit> {
    let mut out = Vec::new();
    while let Some(i) = a.iter().position(|x| x == name) {
        if i + 1 == a.len() {
            return Err(Exit(format!("squad: {name} needs a value")));
        }
        a.remove(i);
        out.push(a.remove(i));
    }
    Ok(out)
}

use crate::api::{Api, ApiError, DecideRequest, QueueRequest, Reply};
use crate::cmds::{Exit, Ops};
use crate::fence::{self, FenceError, Want};
use crate::journal::{
    chars, first_line, get_or_null, int_of, iso_epoch, jsonl, jsonl_lines, or_empty,
};
use crate::json::{dumps, parse, py_str, Value};
use crate::queue::text;
use crate::status::queue_id;
use crate::{iso, slug, Clock, Engine, Store};
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io;

pub const VERBS: [&str; 4] = ["approve", "reject", "rework", "defer"];
const DEAD_VERBS: [&str; 2] = ["restart", "cancel"];
const DAY: f64 = 86400.0;
const RECENT_DAYS: f64 = 30.0;
const OWNER_TTL: f64 = 600.0;
const RISKS: [&str; 3] = ["low", "medium", "high"];
const REWORK_PASS: [&str; 2] = ["all-met", "all-met-with-unverified"];
const EMPTY_DIFF: &str = "(the exact change; the owner approves this text)";
const DECISIONS: &str = "decisions.jsonl";
const OWNER_DECISIONS: &str = "owner-decisions.jsonl";
const ASKS: [&str; 3] = ["merge", "review", "question"];
const HOUR: f64 = 3600.0;
const STOPPED_LABELS: [&str; 4] = [
    "progressed_failed",
    "format_refused",
    "blocked",
    "interrupted",
];
const NOT_STOPPED: [&str; 5] = ["running", "queued", "done", "cancelled", "needs_owner"];

pub trait Desk {
    fn runs(&self) -> Vec<String>;
    fn mr_infos(&self, asks: &[(String, String)]) -> Vec<Option<Value>>;
    fn description(&self, repo: &str, url: &str) -> Option<String>;
    fn ready(&self, repo: &str, url: &str) -> Result<(), String>;
    fn merge(&self, repo: &str, url: &str) -> Result<(), String>;
    fn close(&self, repo: &str, url: &str, reason: &str) -> Result<(), String>;
    fn write(&self, rel: &str, text: &str) -> io::Result<()>;
    fn resume(&self, r: &Resume) -> Result<u32, String>;
    fn apply_patch(&self, rel: &str, diff: &str, message: &str) -> (String, String);
    fn session(&self) -> String;
    fn home_repo(&self) -> String;
}

pub struct Resume {
    pub runner: String,
    pub project: String,
    pub task_id: String,
    pub session: String,
    pub prompt: String,
    pub log: String,
    pub env: Vec<(String, String)>,
}

pub struct Found {
    pub status: String,
    pub message: String,
}

fn dead_card(id: &str) -> Option<(&str, &str)> {
    let (p, rest) = id.split_once(':')?;
    let key = rest
        .strip_prefix("orphan-")
        .or_else(|| rest.strip_prefix("after-"))?;
    (slug(p, 200) && slug(key, 81)).then_some((p, key))
}

fn stopped_card(id: &str) -> Option<(&str, &str)> {
    let (p, rest) = id.split_once(':')?;
    let key = rest.strip_prefix("stopped-")?;
    (slug(p, 200) && slug(key, 81)).then_some((p, key))
}

fn s(v: &str) -> Value {
    Value::str(v)
}

fn o(pairs: Vec<(&str, Value)>) -> Value {
    Value::Obj(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn or_str(v: Option<&Value>) -> String {
    v.filter(|v| v.truthy()).map(py_str).unwrap_or_default()
}

fn first_of<'a>(xs: &[&'a str]) -> &'a str {
    xs.iter().copied().find(|x| !x.is_empty()).unwrap_or("")
}

fn line(row: &Value) -> Vec<u8> {
    format!("{}\n", dumps(row, None)).into_bytes()
}

pub fn mr_number(url: &str) -> String {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        .unwrap_or("")
        .to_string()
}

fn number_value(n: &str) -> Value {
    match n.parse::<i64>() {
        Ok(n) if n != 0 => Value::int(n),
        _ => Value::Null,
    }
}

struct Item<'a> {
    id: String,
    project: &'a str,
    kind: &'a str,
    title: String,
    created: Value,
    risk: Value,
    detail: String,
    source: Value,
    actions: Vec<&'a str>,
    extra: Vec<(&'a str, Value)>,
}

impl Item<'_> {
    fn value(self) -> Value {
        let mut i = o(vec![
            ("id", s(&self.id)),
            ("project", s(self.project)),
            ("kind", s(self.kind)),
            ("title", s(&self.title)),
            ("detail", s(&chars(&self.detail, 2048))),
            ("risk", self.risk),
            ("created_at", self.created),
            ("review_round", Value::Null),
            ("review_max", Value::Null),
            ("source", self.source),
            ("diff", Value::Null),
            (
                "actions",
                Value::Arr(self.actions.iter().map(|a| s(a)).collect()),
            ),
        ]);
        for (k, v) in self.extra {
            i.set(k, v);
        }
        i
    }
}

fn level(i: &Value) -> i64 {
    let (kind, risk) = (text(i, "kind"), text(i, "risk"));
    let asks = ASKS.contains(&kind);
    if kind == "stopped" {
        4
    } else if kind == "stuck" || asks && risk == "high" {
        0
    } else if risk == "medium" {
        1
    } else if asks {
        2
    } else {
        3
    }
}

fn intake_source(url: Value) -> Value {
    o(vec![
        ("type", s("intake")),
        ("url", url),
        ("session_id", Value::Null),
        ("task_id", Value::Null),
    ])
}

fn mr_of(i: &Value) -> Value {
    or_empty(i.get("mr"))
}

fn chain_line(r: &Value) -> String {
    let risk = get_or_null(r, "risk");
    let tag = match risk.truthy() {
        true => format!(" ({} risk)", py_str(&risk)),
        false => String::new(),
    };
    let n = py_str(&get_or_null(&mr_of(r), "number"));
    format!("!{n} {}{tag}", text(r, "title"))
}

fn chained(items: Vec<Value>) -> Vec<Value> {
    let below: Vec<Option<usize>> = items
        .iter()
        .map(|i| {
            let target = get_or_null(&mr_of(i), "target_branch");
            items.iter().rposition(|j| {
                let src = get_or_null(&mr_of(j), "source_branch");
                src.truthy() && text(j, "project") == text(i, "project") && src.py_eq(&target)
            })
        })
        .collect();
    let (mut out, mut seen) = (Vec::new(), vec![false; items.len()]);
    for (n, i) in items.iter().enumerate() {
        if below[n].is_some() {
            continue;
        }
        let mut chain = vec![n];
        let mut k = 0;
        while k < chain.len() {
            let c = chain[k];
            chain.extend((0..items.len()).filter(|j| below[*j] == Some(c)));
            k += 1;
        }
        chain.iter().for_each(|c| seen[*c] = true);
        let mut i = i.clone();
        if chain.len() > 1 {
            let worst = chain
                .iter()
                .filter_map(|c| RISKS.iter().position(|r| *r == text(&items[*c], "risk")))
                .max();
            let lines: Vec<String> = chain.iter().map(|c| chain_line(&items[*c])).collect();
            let detail = format!("{}\n{}", text(&i, "detail"), lines.join("\n"));
            let bottom = py_str(&get_or_null(&mr_of(&i), "number"));
            let title = format!(
                "{}: {} MRs, merge from !{bottom}",
                text(&i, "project"),
                chain.len()
            );
            i.set("title", s(&title));
            if let Some(w) = worst {
                i.set("risk", s(RISKS[w]));
            }
            i.set("detail", s(&chars(&detail, 2048)));
            i.set(
                "chain",
                Value::Arr(chain.iter().map(|c| mr_of(&items[*c])).collect()),
            );
        }
        out.push(i);
    }
    let rest = items.into_iter().enumerate().filter(|(n, _)| !seen[*n]);
    out.extend(rest.map(|(_, i)| i));
    out
}

fn flat(t: &str) -> String {
    let t = t.replace(['"', '\'', '`'], " ");
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn diff_block(t: &str) -> Option<&str> {
    let start = t.find("```diff\n")? + 8;
    let end = t[start..].find("```")?;
    Some(&t[start..start + end])
}

fn dated(name: &str) -> Option<&str> {
    let date = name.get(..10)?;
    let shape = |(n, c): (usize, u8)| match n {
        4 | 7 => c == b'-',
        _ => c.is_ascii_digit(),
    };
    date.bytes().enumerate().all(shape).then_some(date)
}

fn md_kind(id: &str) -> Option<&'static str> {
    let (_, rest) = id.split_once(":proposal-")?;
    let tail = rest.get(10..)?;
    dated(rest)?;
    ["lead", "squad"]
        .into_iter()
        .find(|k| tail.starts_with(&format!("-{k}-md-")))
}

fn in_screenshots(f: &str) -> bool {
    let dirs: Vec<&str> = f.split('/').collect();
    dirs.len() > 2 && dirs[1..dirs.len() - 1].contains(&"screenshots")
}

fn session_id(sid: &str) -> bool {
    let ok = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    !sid.is_empty() && sid.chars().count() <= 80 && sid.chars().all(ok)
}

impl<S: Store, C: Clock> Engine<S, C> {
    fn projects(&self) -> Vec<String> {
        let names = self.store.list("").unwrap_or_default();
        names.into_iter().filter(|p| self.store.is_dir(p)).collect()
    }

    fn all_workers(&self) -> Vec<(String, String, Value)> {
        let mut out = Vec::new();
        for p in self.projects() {
            for f in self.store.list(&format!("{p}/workers")).unwrap_or_default() {
                if let Some(stem) = f.strip_suffix(".json") {
                    let w = fence::read(&self.store, &format!("{p}/workers/{f}"));
                    out.push((p.clone(), stem.to_string(), w));
                }
            }
        }
        out
    }

    fn root_text(&self, ops: &dyn Ops, rel: &str) -> String {
        let bytes = ops.root_file(rel).map(|(b, _)| b).unwrap_or_default();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    fn shipped_runs(&self, desk: &dyn Desk, ops: &dyn Ops) -> Vec<(String, Value, String, String)> {
        let now = self.clock.now();
        let mut runs = Vec::new();
        for t in desk.runs() {
            let Ok(sh @ Value::Obj(_)) =
                parse(&self.root_text(ops, &format!("runs/{t}/SHIPPED.json")))
            else {
                continue;
            };
            let (url, held) = (text(&sh, "mr_url").to_string(), or_str(sh.get("merge")));
            let recent = now - iso_epoch(text(&sh, "ts")) <= RECENT_DAYS * DAY;
            if !url.is_empty() && !held.starts_with("merged") && recent {
                runs.push((t, sh, url, held));
            }
        }
        runs
    }

    fn merge_items(&self, forge: bool, desk: &dyn Desk, ops: &dyn Ops) -> Vec<Value> {
        let rounds: Vec<Value> = self
            .all_workers()
            .into_iter()
            .map(|(_, _, w)| or_empty(w.get("rework")))
            .filter(|r| !text(r, "task_id").is_empty())
            .collect();
        let runs = self.shipped_runs(desk, ops);
        let infos: Vec<Option<Value>> = match forge {
            true => {
                let asks: Vec<(String, String)> = runs
                    .iter()
                    .map(|(_, sh, url, _)| (text(sh, "repo").to_string(), url.clone()))
                    .collect();
                desk.mr_infos(&asks)
            }
            false => runs
                .iter()
                .map(|(_, _, url, _)| {
                    let mr = o(vec![
                        ("number", number_value(&mr_number(url))),
                        ("url", s(url)),
                    ]);
                    Some(o(vec![
                        ("state", s("open")),
                        ("mr", mr),
                        ("ci", Value::Null),
                    ]))
                })
                .collect(),
        };
        let mut out = Vec::new();
        for ((t, sh, url, held), info) in runs.into_iter().zip(infos) {
            let Some(info) = info.filter(|i| text(i, "state") == "open") else {
                continue;
            };
            let task = get_or_null(&sh, "task_id");
            let round = rounds
                .iter()
                .rfind(|r| task.truthy() && get_or_null(r, "task_id").py_eq(&task));
            out.push(self.merge_item(&t, &sh, &url, &held, &info, round, ops));
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn merge_item(
        &self,
        t: &str,
        sh: &Value,
        url: &str,
        held: &str,
        info: &Value,
        round: Option<&Value>,
        ops: &dyn Ops,
    ) -> Value {
        let (mr, ci) = (mr_of(info), get_or_null(info, "ci"));
        let rk = or_empty(sh.get("risk"));
        let risk = get_or_null(&rk, "level");
        let kind = match held.contains("AI review used all") {
            true => "review",
            false => "merge",
        };
        let reason = or_str(rk.get("reason"));
        let named = format!("risk {}: {reason}", py_str(&risk));
        let said = risk.truthy() && !reason.is_empty() && held.contains(&named);
        let mut detail = match said {
            true => held.to_string(),
            false => {
                let rated = if risk.truthy() {
                    py_str(&risk)
                } else {
                    "not rated".into()
                };
                format!("{held}. risk: {rated}: {reason}")
            }
        };
        let mut created = get_or_null(sh, "ts");
        let mut actions: Vec<&str> = VERBS.to_vec();
        let mut rw = Value::Null;
        let r = round.cloned().unwrap_or_else(|| o(vec![]));
        let has = r.truthy();
        let shipped = has
            && REWORK_PASS.contains(&text(&r, "verdict"))
            && iso_epoch(text(sh, "ts")) >= iso_epoch(text(&r, "started"));
        let ended = r.get("ended").is_some_and(Value::truthy);
        let replied = ended && text(&r, "verdict") == "none";
        let later = |created: &Value| {
            let (c, e) = (or_str(Some(created)), or_str(r.get("ended")));
            match c.clone().max(e) {
                m if m.is_empty() => created.clone(),
                m => s(&m),
            }
        };
        if has && !shipped && !replied {
            let state = if ended { "ended" } else { "running" };
            rw = o(vec![
                ("status", s(state)),
                ("verdict", get_or_null(&r, "verdict")),
                ("why", get_or_null(&r, "why")),
            ]);
            let why = or_str(r.get("why"));
            let why = first_of(&[&why, "no verdict"]);
            detail = match ended {
                true => format!(
                    "rework {}: {why}. {detail}",
                    py_str(&get_or_null(&r, "verdict"))
                ),
                false => format!("rework running. {detail}"),
            };
            actions.retain(|v| *v != "approve");
            created = later(&created);
        } else if replied {
            created = later(&created);
        }
        let n = mr_number(url);
        let request = first_line(&self.root_text(ops, &format!("runs/{t}/REQUEST.md")), 100);
        let fallback = format!("MR !{n}");
        let title = first_of(&[&or_str(mr.get("title")), &request, &fallback]).to_string();
        let repo = py_str(&get_or_null(sh, "repo"));
        let source = o(vec![
            ("type", s("mr")),
            ("url", s(url)),
            ("session_id", get_or_null(sh, "session_id")),
            ("task_id", get_or_null(sh, "task_id")),
        ]);
        Item {
            id: format!("{repo}:mr-{n}"),
            project: &repo,
            kind,
            title,
            created,
            risk,
            detail,
            source,
            actions,
            extra: vec![
                ("review_round", get_or_null(sh, "review_rounds")),
                ("review_max", get_or_null(sh, "review_max")),
                ("mr", mr),
                ("ci", ci),
                ("rework", rw),
            ],
        }
        .value()
    }

    fn proposal_items(&self, ops: &dyn Ops) -> Vec<Value> {
        let mut files: Vec<(String, String, String)> = Vec::new();
        for p in self.projects() {
            for f in self
                .store
                .list(&format!("{p}/proposals"))
                .unwrap_or_default()
            {
                if f.ends_with(".md") {
                    files.push((format!("{p}/proposals/{f}"), p.clone(), f));
                }
            }
        }
        files.sort();
        let mut out = Vec::new();
        for (f, p, name) in files {
            let Some((b, mtime)) = ops.root_file(&ops.shown(&f)) else {
                continue;
            };
            let body = String::from_utf8_lossy(&b).into_owned();
            let Some(diff) = diff_block(&body).filter(|d| d.trim() != EMPTY_DIFF) else {
                continue;
            };
            let created = match dated(&name) {
                Some(d) => format!("{d}T00:00:00Z"),
                None => iso(mtime),
            };
            let source = o(vec![
                ("type", s("mono")),
                ("url", Value::Null),
                ("session_id", Value::Null),
                ("task_id", Value::Null),
            ]);
            let item = Item {
                id: format!("{p}:proposal-{}", name.trim_end_matches(".md")),
                project: &p,
                kind: "rule_change",
                title: first_line(&body, 100),
                created: s(&created),
                risk: Value::Null,
                detail: body.clone(),
                source,
                actions: VERBS.to_vec(),
                extra: vec![("diff", s(diff)), ("label", s("rule"))],
            };
            out.push(item.value());
        }
        out
    }

    fn worker_items(&self, ops: &dyn Ops) -> Vec<Value> {
        let mut out = Vec::new();
        for (p, stem, w) in self.all_workers() {
            let status = text(&w, "status");
            let no_run = !w.get("task_id").is_some_and(Value::truthy);
            if !(matches!(status, "stalled" | "needs_owner") || status == "failed" && no_run) {
                continue;
            }
            let key = py_str(&get_or_null(&w, "key"));
            let f = format!("{p}/workers/{stem}.json");
            let created = ["finished", "started"]
                .iter()
                .filter_map(|k| w.get(k).filter(|v| v.truthy()).cloned())
                .next()
                .unwrap_or_else(|| {
                    let mtime = ops.root_file(&ops.shown(&f)).map_or(0.0, |(_, m)| m);
                    s(&iso(mtime))
                });
            let source = o(vec![
                ("type", s("session")),
                ("url", Value::Null),
                ("session_id", get_or_null(&w, "session")),
                ("task_id", get_or_null(&w, "task_id")),
            ]);
            let item = Item {
                id: format!("{p}:worker-{key}"),
                project: first_of(&[text(&w, "repo"), &p]),
                kind: "stuck",
                title: format!(
                    "squad {p}: worker {key} {}",
                    py_str(&get_or_null(&w, "status"))
                ),
                created,
                risk: s("high"),
                detail: or_str(w.get("reason")),
                source,
                actions: vec!["rework", "reject", "defer"],
                extra: vec![],
            };
            out.push(item.value());
        }
        out
    }

    fn intake_items(&self, ops: &dyn Ops) -> Vec<Value> {
        let mut out = Vec::new();
        for p in self.projects() {
            for row in self.stuck_sources(&p) {
                let fails = int_of(row.get("failed_passes"));
                let name = text(&row, "name");
                let item = Item {
                    id: format!("{p}:source-{name}"),
                    project: &p,
                    kind: "stuck",
                    title: format!("squad {p}: source {name} failed {fails} passes in a row"),
                    created: get_or_null(&row, "last_pass"),
                    risk: s("high"),
                    detail: or_str(row.get("error")),
                    source: intake_source(Value::Null),
                    actions: vec!["defer"],
                    extra: vec![],
                };
                out.push(item.value());
            }
            for (stem, d) in self.drafts(&p) {
                if text(&d, "status") != "open" {
                    continue;
                }
                let created = match d.get("created_at").filter(|v| v.truthy()) {
                    Some(v) => v.clone(),
                    None => {
                        let f = ops.shown(&format!("{p}/drafts/{stem}.json"));
                        s(&iso(ops.root_file(&f).map_or(0.0, |(_, m)| m)))
                    }
                };
                let url = get_or_null(&d, "url");
                let title = format!("{}: {}", text(&d, "source_id"), text(&d, "title"));
                let item = Item {
                    id: format!("{p}:draft-{stem}"),
                    project: &p,
                    kind: "question",
                    title: chars(title.lines().next().unwrap_or(""), 200),
                    created,
                    risk: Value::Null,
                    detail: or_str(d.get("question")),
                    source: intake_source(url.clone()),
                    actions: vec!["approve", "reject", "defer"],
                    extra: vec![("source_url", url), ("repo", get_or_null(&d, "repo"))],
                };
                out.push(item.value());
            }
        }
        out
    }

    fn stopped_label(&self, p: &str, w: &Value, ops: &dyn Ops) -> Option<String> {
        let (key, task) = (text(w, "key"), text(w, "task_id"));
        let held = !queue_id(p, w).is_empty()
            || w.get("mr_url").is_some_and(Value::truthy)
            || w.get("waits_main").is_some_and(Value::truthy);
        if NOT_STOPPED.contains(&text(w, "status")) || held || !slug(key, 81) || !slug(task, 200) {
            return None;
        }
        let run = |f: &str| {
            parse(&self.root_text(ops, &format!("runs/{task}/{f}"))).unwrap_or(Value::Null)
        };
        if run("SHIPPED.json").get("mr_url").is_some_and(Value::truthy) {
            return None;
        }
        let decided = jsonl(&self.store.read(DECISIONS).unwrap_or_default());
        let asked = ["orphan", "after"]
            .iter()
            .any(|k| self.unanswered(p, key, &format!("{p}:{k}-{key}"), &decided));
        if asked {
            return None;
        }
        match crate::result::label_of(w, &self.events(p, key)) {
            Some(l) => STOPPED_LABELS.contains(&l.as_str()).then_some(l),
            None => REWORK_PASS
                .contains(&text(&run("verdict.json"), "overall"))
                .then(|| "verified".to_string()),
        }
    }

    fn stopped_items(&self, ops: &dyn Ops) -> Vec<Value> {
        let now = self.clock.now();
        let mut out = Vec::new();
        for (p, _, w) in self.all_workers() {
            let Some(label) = self.stopped_label(&p, &w, ops) else {
                continue;
            };
            let key = text(&w, "key");
            let ended = first_of(&[text(&w, "finished"), text(&w, "started")]).to_string();
            let hours = ((now - iso_epoch(&ended)) / HOUR).max(0.0) as i64;
            let reason = or_str(w.get("reason"));
            let line = chars(reason.lines().next().unwrap_or("").trim(), 300);
            let source = o(vec![
                ("type", s("session")),
                ("url", Value::Null),
                ("session_id", get_or_null(&w, "session")),
                ("task_id", get_or_null(&w, "task_id")),
            ]);
            let item = Item {
                id: format!("{p}:stopped-{key}"),
                project: first_of(&[text(&w, "repo"), &p]),
                kind: "stopped",
                title: format!("squad {p}: card {key} stopped, {label}"),
                created: s(&ended),
                risk: Value::Null,
                detail: reason.clone(),
                source,
                actions: DEAD_VERBS.to_vec(),
                extra: vec![
                    ("key", s(key)),
                    ("label", s(&label)),
                    ("reason", s(&line)),
                    ("run", get_or_null(&w, "task_id")),
                    ("hours", Value::int(hours)),
                ],
            };
            out.push(item.value());
        }
        out
    }

    fn hidden(&self, i: &Value, decided: &[Value], now: f64) -> bool {
        let id = get_or_null(i, "id");
        let Some(d) = decided.iter().rfind(|d| get_or_null(d, "id").py_eq(&id)) else {
            return false;
        };
        let ts = iso_epoch(text(d, "ts"));
        match text(d, "verb") {
            "defer" => ts + DAY > now,
            _ => text(d, "status") != "failed" && ts >= iso_epoch(text(i, "created_at")),
        }
    }

    pub fn owner_queue(
        &self,
        forge: bool,
        everything: bool,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Vec<Value> {
        let mut items = self.worker_items(ops);
        items.extend(self.merge_items(forge, desk, ops));
        items.extend(self.proposal_items(ops));
        items.extend(self.stopped_items(ops));
        items.extend(self.intake_items(ops));
        let decided = jsonl(&self.store.read(DECISIONS).unwrap_or_default());
        let now = self.clock.now();
        items.retain(|i| everything || !self.hidden(i, &decided, now));
        let mut shown = chained(items);
        for i in shown.iter_mut() {
            i.set("priority", Value::int(level(i)));
        }
        shown.sort_by(|a, b| {
            (level(a), text(a, "created_at")).cmp(&(level(b), text(b, "created_at")))
        });
        shown
    }

    pub fn queue_text(&self, items: &[Value]) -> String {
        if items.is_empty() {
            return "Nothing waits for you.".into();
        }
        let now = self.clock.now();
        let mut lines = vec![format!("Waiting for you: {}", items.len())];
        for (n, i) in items.iter().enumerate() {
            let age = ((now - iso_epoch(text(i, "created_at"))) / DAY) as i64;
            let tag = first_of(&[text(i, "risk"), text(i, "label"), text(i, "kind")]);
            let url = text(&or_empty(i.get("source")), "url").to_string();
            let tail = if url.is_empty() {
                String::new()
            } else {
                format!("  {url}")
            };
            let (id, kind, title) = (text(i, "id"), text(i, "kind"), text(i, "title"));
            lines.push(format!(
                "{}. [{tag}] {id} {kind}, {age}d: {title}{tail}",
                n + 1
            ));
        }
        lines.join("\n")
    }

    fn owner_record(
        &self,
        id: &str,
        verb: &str,
        feedback: &str,
        desk: &dyn Desk,
    ) -> io::Result<bool> {
        let sid = desk.session();
        if !session_id(&sid) || !self.exists(OWNER_DECISIONS) {
            return Ok(false);
        }
        let _lock = self.store.lock(OWNER_DECISIONS)?;
        let rows = jsonl_lines(&self.store.read(OWNER_DECISIONS).unwrap_or_default());
        let spent: Vec<String> = rows
            .iter()
            .filter_map(|r| r.get("used").map(py_str))
            .collect();
        let now = self.clock.now();
        for r in rows.iter().rev() {
            let key = format!(
                "{} {}",
                py_str(&get_or_null(r, "ts")),
                py_str(&get_or_null(r, "prompt_hash"))
            );
            let other =
                text(r, "id") != id || text(r, "verb") != verb || text(r, "session_id") != sid;
            if r.get("used").is_some() || spent.contains(&key) || other {
                continue;
            }
            let age = now - iso_epoch(text(r, "ts"));
            if flat(&or_str(r.get("text"))) == flat(feedback) && (0.0..=OWNER_TTL).contains(&age) {
                let row = o(vec![
                    ("ts", s(&iso(now))),
                    ("used", s(&key)),
                    ("id", s(id)),
                    ("verb", s(verb)),
                ]);
                self.store.append(OWNER_DECISIONS, &mut |_| line(&row))?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn agent_refusal(
        &self,
        i: &Value,
        verb: &str,
        feedback: &str,
        desk: &dyn Desk,
    ) -> io::Result<Option<String>> {
        let id = text(i, "id");
        // ponytail: a bare OK to a LEAD.md proposal (bash-guard's apply_ordered) is not applied; such an approve is refused.
        if self.owner_record(id, verb, feedback, desk)? {
            return Ok(None);
        }
        if verb == "rework" && text(i, "kind") == "stuck" && id.contains(":worker-") {
            return Ok(None);
        }
        let tag = first_of(&[text(i, "risk"), text(i, "kind")]);
        if verb == "defer" && level(i) == 0 {
            return Ok(Some(format!(
                "squad: {id} is {tag}; only the owner defers it. Put it under Needs you"
            )));
        }
        let decided = jsonl(&self.store.read(DECISIONS).unwrap_or_default());
        if verb == "defer"
            && decided
                .iter()
                .any(|d| text(d, "id") == id && text(d, "verb") == "defer")
        {
            return Ok(Some(format!(
                "squad: {id} was deferred once; it goes to the owner now. Put it under Needs you"
            )));
        }
        if verb == "defer" {
            return Ok(None);
        }
        let more = if feedback.is_empty() {
            ""
        } else {
            " <the feedback>"
        };
        Ok(Some(format!(
            "squad: `decide {id} {verb}` is the owner's: they run it in their terminal, or send the message `{verb} \
             {id}{more}`, which holds 10 minutes, once, in that session. Put it under Needs you"
        )))
    }

    fn feedback_row(&self, i: &Value, verb: &str, feedback: &str) -> io::Result<()> {
        let src = or_empty(i.get("source"));
        let row = o(vec![
            ("ts", s(&iso(self.clock.now()))),
            ("id", get_or_null(i, "id")),
            ("verb", s(verb)),
            ("feedback", s(feedback)),
            ("task_id", get_or_null(&src, "task_id")),
            ("mr", get_or_null(&src, "url")),
        ]);
        let f = format!("{}/feedback.jsonl", text(i, "project"));
        self.store.append(&f, &mut |_| line(&row))
    }

    fn lock_held(&self, lock: &str, ops: &dyn Ops) -> bool {
        if !self.exists(lock) {
            return false;
        }
        let h = fence::read(&self.store, lock);
        let pid = h.get("pid").and_then(Value::as_f64).map(|n| n as i64);
        if h.get("pid").is_some_and(Value::truthy) && !pid.is_some_and(|n| ops.alive(n)) {
            let _ = self.store.take(lock);
            return false;
        }
        true
    }

    fn rework_card(
        &self,
        i: &Value,
        task: &str,
        feedback: &str,
        desk: &dyn Desk,
    ) -> Result<Found, Exit> {
        let project = text(i, "project");
        let safe: String = task
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "_.-".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let rel = format!("queue/{project}-rework-{safe}.md");
        let src = or_empty(i.get("source"));
        let of = first_of(&[text(&src, "url"), text(i, "id")]);
        desk.write(
            &rel,
            &format!("---\nrepo: {project}\n---\n{feedback}\n\n(rework of {of})\n"),
        )?;
        Ok(Found {
            status: "queued".into(),
            message: format!("no session on record: card {rel} for bin/drain"),
        })
    }

    fn claim_round(
        &self,
        p: &str,
        key: &str,
        stem: &str,
        ops: &dyn Ops,
    ) -> Result<Result<String, Found>, Exit> {
        let (lock, wf) = (
            format!("{p}/locks/{key}"),
            format!("{p}/workers/{stem}.json"),
        );
        let now = self.clock.now();
        let dispatch = format!(
            "{:012x}",
            RandomState::new().hash_one((p, key, now.to_bits(), ops.pid())) & 0xffff_ffff_ffff
        );
        let failed = |message: String| {
            Ok(Err(Found {
                status: "failed".into(),
                message,
            }))
        };
        {
            let _g = self.store.lock(&lock)?;
            let w = fence::read(&self.store, &wf);
            if ["running", "queued"].contains(&text(&w, "status")) || self.lock_held(&lock, ops) {
                return failed(format!(
                    "card {key} has a worker or a rework round now (locks/{key}); rework it once that ends"
                ));
            }
            let row = o(vec![
                ("dispatch", s(&dispatch)),
                ("pid", Value::Null),
                ("rework", Value::Bool(true)),
            ]);
            self.store.write(&lock, dumps(&row, Some(1)).as_bytes())?;
        }
        let was = fence::read(&self.store, &wf);
        let attempt = was.get("attempt").and_then(Value::as_f64).unwrap_or(0.0) as i64 + 1;
        let mut data = was.clone();
        data.set("dispatch", s(&dispatch));
        data.set("attempt", Value::int(attempt));
        data.set("retry_of", get_or_null(&was, "dispatch"));
        let expect = [
            ("dispatch", Want::Is(get_or_null(&was, "dispatch"))),
            ("attempt", Want::Is(get_or_null(&was, "attempt"))),
        ];
        match fence::put(&self.store, &wf, data, &expect) {
            Ok(_) => Ok(Ok(dispatch)),
            Err(e) => {
                let _ = self.store.take(&lock);
                match e {
                    FenceError::Io(e) => Err(e.into()),
                    FenceError::Refused(_) => failed(format!(
                        "card {key}'s record moved on meanwhile; rework it again"
                    )),
                }
            }
        }
    }

    fn rework(
        &self,
        i: &Value,
        feedback: &str,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Result<Found, Exit> {
        let src = or_empty(i.get("source"));
        let id = text(i, "id");
        let task = first_of(&[
            text(&src, "task_id"),
            id.split_once(':').map_or("", |x| x.1),
        ])
        .to_string();
        let session = text(&src, "session_id").to_string();
        if session.is_empty() {
            return self.rework_card(i, &task, feedback, desk);
        }
        let project = text(i, "project");
        let now = self.clock.now();
        let log = format!("runs/{task}/rework-{}.log", now as i64);
        let of = first_of(&[text(&src, "url"), id]);
        let prompt = format!("The owner reviewed {of} and asks for a rework: {feedback}");
        let mine = self
            .all_workers()
            .into_iter()
            .rfind(|(_, _, w)| text(w, "session") == session)
            .map(|(p, stem, w)| (p, first_of(&[text(&w, "key"), &stem]).to_string(), stem));
        let owner = mine.as_ref().map_or(project, |(p, _, _)| p.as_str());
        let Some(runner) = self
            .config_or_default(owner)
            .worker_command
            .first()
            .cloned()
        else {
            return Err(Exit(format!(
                "squad: no worker command; set spec.worker.command in {owner}/squad.yaml, then run squad apply {owner}"
            )));
        };
        let mut env = Vec::new();
        let mut held = None;
        if let Some((p, key, stem)) = &mine {
            let dispatch = match self.claim_round(p, key, stem, ops)? {
                Ok(d) => d,
                Err(found) => return Ok(found),
            };
            env = vec![
                ("SQUAD_PROJECT".to_string(), p.clone()),
                ("SQUAD_KEY".to_string(), key.clone()),
                ("SQUAD_DISPATCH".to_string(), dispatch.clone()),
            ];
            let wf = format!("{p}/workers/{stem}.json");
            let attempt = get_or_null(&fence::read(&self.store, &wf), "attempt");
            env.push(("SQUAD_ATTEMPT".to_string(), py_str(&attempt)));
            held = Some((format!("{p}/locks/{key}"), wf, dispatch));
        }
        let r = Resume {
            runner,
            project: project.to_string(),
            task_id: task.clone(),
            session: session.clone(),
            prompt,
            log: log.clone(),
            env,
        };
        let pid = match desk.resume(&r) {
            Ok(pid) => pid,
            Err(e) => {
                if let Some((lock, _, _)) = &held {
                    let _ = self.store.take(lock);
                }
                return Err(Exit(format!("squad: {e}")));
            }
        };
        if let Some((lock, wf, dispatch)) = held {
            let pid = Value::int(i64::from(pid));
            let row = o(vec![
                ("dispatch", s(&dispatch)),
                ("pid", pid.clone()),
                ("rework", Value::Bool(true)),
            ]);
            self.store.write(&lock, dumps(&row, Some(1)).as_bytes())?;
            if !text(&src, "task_id").is_empty() {
                let mut w = fence::read(&self.store, &wf);
                let round = o(vec![
                    ("started", s(&iso(now))),
                    ("pid", pid),
                    ("task_id", s(&task)),
                    ("dispatch", s(&dispatch)),
                    ("log", s(&log)),
                ]);
                w.set("rework", round);
                let _ = fence::put(&self.store, &wf, w, &[("dispatch", Want::Is(s(&dispatch)))]);
            }
        }
        Ok(Found {
            status: "applied".into(),
            message: format!("resumed session {session}, log {log}"),
        })
    }

    pub fn card_reworks(&self, p: &str, desk: &dyn Desk, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        let mut names = self.store.list(&format!("{p}/news"))?;
        names.sort();
        for key in names.iter().filter_map(|n| n.strip_suffix(".rework.md")) {
            let w = self.record(p, key);
            let status = text(&w, "status");
            if matches!(status, "queued" | "running") || self.holder(p, key, ops)?.is_some() {
                continue;
            }
            let Some(words) = self.store.take(&format!("{p}/news/{key}.rework.md"))? else {
                continue;
            };
            let session = text(&w, "session");
            if !matches!(status, "waits_owner" | "failed" | "stalled") || session.is_empty() {
                let shown = |k: &str| match w.get(k).filter(|v| v.truthy()) {
                    Some(v) => py_str(v),
                    None if k == "session" => "none".into(),
                    None => py_str(w.get(k).unwrap_or(&Value::Null)),
                };
                let why = format!(
                    "no round to resume (status {}, session {}); the words wait in the card for its next run",
                    shown("status"),
                    shown("session")
                );
                self.journal_event(p, key, "rework", "squad", s(&why), Vec::new())?;
                continue;
            }
            let said = String::from_utf8_lossy(&words)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            let card = format!("{p}/cards/{key}.md");
            let id = match queue_id(p, &w) {
                q if q.is_empty() => format!("{p}:worker-{key}"),
                q => q,
            };
            let repo = text(&w, "repo");
            let i = o(vec![
                ("id", s(&id)),
                ("project", s(if repo.is_empty() { p } else { repo })),
                (
                    "source",
                    o(vec![
                        ("session_id", s(session)),
                        ("task_id", get_or_null(&w, "task_id")),
                        ("url", get_or_null(&w, "mr_url")),
                    ]),
                ),
            ]);
            let task = text(&w, "task_id");
            // ponytail: a worker with no task_id has no run; no adapter is asked to find it.
            if !task.is_empty()
                && !repo.is_empty()
                && self.exists(&card)
                && desk.runs().iter().any(|r| r == task)
            {
                desk.write(&format!("runs/{task}/card.md"), &self.text_of(&card))?;
            }
            let feedback = format!(
                "the owner added words to the card {} after its contract froze; re-read the card and do a rework \
                 round from it. The words: {said}",
                ops.shown(&card)
            );
            let found = self
                .rework(&i, &feedback, desk, ops)
                .unwrap_or_else(|e| Found {
                    status: "failed".into(),
                    message: e.0,
                });
            let row = o(vec![
                ("ts", s(&iso(self.clock.now()))),
                ("id", s(&id)),
                ("verb", s("rework")),
                ("feedback", s(&said)),
                ("kind", s("card")),
                ("project", s(p)),
                ("status", s(&found.status)),
                ("message", s(&found.message)),
                ("actor", s("owner")),
            ]);
            self.store.append(DECISIONS, &mut |_| line(&row))?;
            self.journal_event(p, key, "rework", "squad", s(&found.message), Vec::new())?;
            out.push(format!(
                "{key}: a rework round from its card ({})",
                found.message
            ));
        }
        Ok(out)
    }

    fn screenshots_kept(&self, i: &Value, ui: &Value, desk: &dyn Desk) -> Result<(), Exit> {
        let id = text(i, "id");
        let shots: Vec<String> = match ui.get("links") {
            Some(Value::Obj(m)) => m
                .iter()
                .filter(|(f, u)| u.truthy() && in_screenshots(f))
                .map(|(_, u)| py_str(u))
                .collect(),
            _ => return Ok(()),
        };
        if shots.is_empty() {
            return Ok(());
        }
        let src = or_empty(i.get("source"));
        let url = text(&src, "url");
        let Some(body) = desk.description(text(i, "project"), url) else {
            eprintln!("squad: {id}: the description could not be read, so its screenshots are not checked");
            return Ok(());
        };
        let lost: Vec<&String> = shots
            .iter()
            .filter(|u| !body.contains(&format!("]({u})")))
            .collect();
        match lost.first() {
            None => Ok(()),
            Some(first) => Err(Exit(format!(
                "squad: {id} is a UI change whose description no longer embeds {} of its {} screenshots (first: \
                 {first}): put the ## Screenshots section back, or rework it",
                lost.len(),
                shots.len()
            ))),
        }
    }

    fn decide_mr(
        &self,
        i: &Value,
        verb: &str,
        feedback: &str,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Result<Found, Exit> {
        let (id, project) = (text(i, "id"), text(i, "project"));
        let src = or_empty(i.get("source"));
        let url = text(&src, "url");
        let shipped = format!("runs/{}/SHIPPED.json", or_str(src.get("task_id")));
        let ui = or_empty(
            parse(&self.root_text(ops, &shipped))
                .unwrap_or(Value::Null)
                .get("ui"),
        );
        let needs = or_str(ui.get("needs_owner"));
        if verb == "approve" && !needs.is_empty() {
            return Err(Exit(format!(
                "squad: {id} is a UI change with no UI test (needs-owner: {needs}): rework it with a test and \
                 screenshots, or take it out of draft in the forge yourself"
            )));
        }
        if verb == "approve" {
            self.screenshots_kept(i, &ui, desk)?;
        }
        let done = |r: Result<(), String>, ok: &str| match r {
            Ok(()) => Found {
                status: "applied".into(),
                message: ok.into(),
            },
            Err(out) => Found {
                status: "failed".into(),
                message: out,
            },
        };
        Ok(match verb {
            "approve" => {
                let _ = desk.ready(project, url);
                match self.personal(url, ops) {
                    true => done(desk.merge(project, url), "merged"),
                    false => Found {
                        status: "queued".into(),
                        message: "ready for review; an employer repository merges in its own forge"
                            .into(),
                    },
                }
            }
            "reject" => {
                let reason = first_of(&[feedback, "rejected by the owner"]);
                let found = done(desk.close(project, url, reason), "closed");
                self.feedback_row(i, verb, reason)?;
                found
            }
            "rework" => {
                let found = self.rework(i, feedback, desk, ops)?;
                self.feedback_row(i, verb, feedback)?;
                found
            }
            _ => Found {
                status: "applied".into(),
                message: String::new(),
            },
        })
    }

    fn decide_rule(
        &self,
        i: &Value,
        verb: &str,
        feedback: &str,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Result<Found, Exit> {
        let (id, project) = (text(i, "id"), text(i, "project"));
        let stem = id.split_once(":proposal-").map_or("", |x| x.1);
        let f = format!("{project}/proposals/{stem}.md");
        let applied = |message: String| Found {
            status: "applied".into(),
            message,
        };
        Ok(match (verb, md_kind(id)) {
            ("approve", Some(k)) => {
                let rel = ops.shown(&format!("{project}/{}.md", k.to_uppercase()));
                let name = rel.rsplit('/').next().unwrap_or("");
                let msg = format!(
                    "squad: {project} {name}, {} (the owner approved {id})",
                    text(i, "title")
                );
                let (status, message) = desk.apply_patch(&rel, &or_str(i.get("diff")), &msg);
                Found { status, message }
            }
            ("approve", None) => {
                let body = self.text_of(&f);
                let target = body
                    .lines()
                    .find_map(|l| l.strip_prefix("target:"))
                    .unwrap_or("")
                    .trim();
                let home = desk.home_repo();
                let repo = match target.strip_prefix("../") {
                    Some(r) if target.matches('/').count() > 1 => r.split('/').next().unwrap_or(""),
                    _ => &home,
                };
                let rel = format!("queue/{repo}-proposal-{stem}.md");
                let goal = first_of(&[target, "its target"]);
                let card = format!(
                    "---\nrepo: {repo}\nauthor: squad-{project}\ndone_condition: The diff below is applied to {goal} \
                     and the repo's own checks pass.\n---\nThe owner approved {id}; apply its diff.\n\n{body}"
                );
                desk.write(&rel, &card)?;
                Found {
                    status: "queued".into(),
                    message: format!("card {rel} written for bin/drain"),
                }
            }
            ("rework", _) => {
                let day = chars(&iso(self.clock.now()), 10);
                let add = format!("\n## Owner's feedback ({day})\n{feedback}\n");
                self.store.append(&f, &mut |_| add.clone().into_bytes())?;
                applied(format!("feedback added to {}", ops.shown(&f)))
            }
            _ => applied(String::new()),
        })
    }

    fn decide_dead(
        &self,
        id: &str,
        p: &str,
        key: &str,
        verb: &str,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        let decided = jsonl(&self.store.read(DECISIONS).unwrap_or_default());
        if !self.carded(p, key) || !self.unanswered(p, key, id, &decided) {
            return Err(Exit(format!("squad: no queue item {id}")));
        }
        if !DEAD_VERBS.contains(&verb) {
            return Err(Exit(format!("squad: {id} takes {}", DEAD_VERBS.join(", "))));
        }
        if ops.agent() {
            let i = o(vec![("id", s(id)), ("kind", s("card"))]);
            if let Some(why) = self.agent_refusal(&i, verb, "", desk)? {
                return Err(Exit(why));
            }
        }
        let message = self.answer_dead(p, key, verb, ops)?;
        self.dead_answered(id, p, key, verb, &message, ops)
    }

    fn dead_answered(
        &self,
        id: &str,
        p: &str,
        key: &str,
        verb: &str,
        message: &str,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        let actor = ops.actor();
        let row = o(vec![
            ("ts", s(&iso(self.clock.now()))),
            ("id", s(id)),
            ("verb", s(verb)),
            ("feedback", s("")),
            ("kind", s("card")),
            ("project", s(p)),
            ("status", s("applied")),
            ("message", s(message)),
            ("actor", s(&actor)),
        ]);
        self.store.append(DECISIONS, &mut |_| line(&row))?;
        let data = vec![
            ("id", s(id)),
            ("verb", s(verb)),
            ("status", s("applied")),
            ("feedback", Value::Null),
        ];
        self.journal_event(p, key, "decision", &actor, s(message), data)?;
        Ok(o(vec![
            ("id", s(id)),
            ("verb", s(verb)),
            ("status", s("applied")),
            ("message", s(message)),
        ]))
    }

    fn join_open_batch(&self, p: &str, key: &str) -> io::Result<()> {
        let _run = self.store.lock(&format!("{p}/run"))?;
        let all = self.batches(p)?;
        let open = all
            .iter()
            .rev()
            .find(|b| !b.get("finished").is_some_and(Value::truthy));
        let mut b = match open {
            Some(b) => b.clone(),
            None => {
                let top = all
                    .iter()
                    .filter_map(|b| b.get("id").and_then(Value::as_f64))
                    .fold(0.0, f64::max) as i64;
                o(vec![
                    ("id", Value::int(top + 1)),
                    ("started", s(&iso(self.clock.now()))),
                    ("keys", Value::Arr(Vec::new())),
                    ("finished", Value::Null),
                    ("report", Value::Null),
                ])
            }
        };
        let mut keys = match b.get("keys") {
            Some(Value::Arr(a)) => a.clone(),
            _ => Vec::new(),
        };
        if !keys.iter().any(|k| k.as_str() == Some(key)) {
            keys.push(s(key));
        }
        b.set("keys", Value::Arr(keys));
        let id = py_str(&get_or_null(&b, "id"));
        self.store.write(
            &format!("{p}/batches/{id}.json"),
            dumps(&b, Some(1)).as_bytes(),
        )
    }

    fn decide_stopped(
        &self,
        id: &str,
        verb: &str,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        let Some(i) = self
            .stopped_items(ops)
            .into_iter()
            .find(|i| text(i, "id") == id)
        else {
            return Err(Exit(format!("squad: no queue item {id}")));
        };
        if !DEAD_VERBS.contains(&verb) {
            return Err(Exit(format!(
                "squad: stopped takes {}",
                DEAD_VERBS.join(", ")
            )));
        }
        if ops.agent() {
            if let Some(why) = self.agent_refusal(&i, verb, "", desk)? {
                return Err(Exit(why));
            }
        }
        let (p, key) = stopped_card(id).unwrap_or_default();
        let message = self.answer_stopped(p, key, verb, ops)?;
        self.dead_answered(id, p, key, verb, &message, ops)
    }

    fn answer_stopped(
        &self,
        p: &str,
        key: &str,
        verb: &str,
        ops: &dyn Ops,
    ) -> Result<String, Exit> {
        let who = ops.actor();
        let w = self.record(p, key);
        let now = s(&iso(self.clock.now()));
        let mut data = w.clone();
        let message = match verb {
            "restart" => {
                if let Value::Obj(m) = &mut data {
                    m.retain(|(k, _)| k != "finished");
                }
                for (k, v) in [
                    ("status", s("queued")),
                    ("hold", s("owner")),
                    ("reason", s(&format!("restarted by {who}"))),
                    ("prior_status", s("interrupted")),
                    ("pid", Value::Null),
                    ("queued_at", now),
                ] {
                    data.set(k, v);
                }
                format!("{key}: back in the queue")
            }
            _ => {
                data.set("status", s("cancelled"));
                data.set("hold", Value::Null);
                data.set("reason", s(&format!("cancelled by {who}")));
                data.set("finished", now);
                format!("{key}: cancelled")
            }
        };
        if verb == "restart" {
            self.join_open_batch(p, key)?;
        }
        let expect = [
            ("dispatch", Want::Is(get_or_null(&w, "dispatch"))),
            ("attempt", Want::Is(get_or_null(&w, "attempt"))),
        ];
        match fence::put(
            &self.store,
            &format!("{p}/workers/{key}.json"),
            data,
            &expect,
        ) {
            Ok(_) => {}
            Err(FenceError::Io(e)) => return Err(e.into()),
            Err(FenceError::Refused(_)) => {
                return Err(Exit(format!("squad: card {key} changed meanwhile")))
            }
        }
        if verb == "restart" {
            ops.watcher(p);
        } else {
            let why = s(&format!("cancelled by {who}"));
            let ended = vec![("outcome", s("cancel"))];
            self.journal_event(p, key, "outcome", &who, why, ended)?;
        }
        Ok(message)
    }

    pub fn decide(
        &self,
        id: &str,
        verb: &str,
        feedback: &str,
        desk: &dyn Desk,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        if let Some((p, key)) = dead_card(id) {
            return self.decide_dead(id, p, key, verb, desk, ops);
        }
        if stopped_card(id).is_some() {
            return self.decide_stopped(id, verb, desk, ops);
        }
        if !VERBS.contains(&verb) {
            return Err(Exit(format!(
                "squad: the decision is one of {}",
                VERBS.join(", ")
            )));
        }
        if verb == "rework" && feedback.is_empty() {
            return Err(Exit("squad: rework needs the feedback".into()));
        }
        let all = self.owner_queue(false, true, desk, ops);
        let Some(i) = all.into_iter().find(|i| text(i, "id") == id) else {
            return Err(Exit(format!("squad: no queue item {id}")));
        };
        let actions: Vec<String> = match i.get("actions") {
            Some(Value::Arr(a)) => a.iter().map(py_str).collect(),
            _ => Vec::new(),
        };
        let kind = text(&i, "kind").to_string();
        if !actions.iter().any(|a| a == verb) {
            let rw = or_empty(i.get("rework"));
            let verdict = or_str(rw.get("verdict"));
            let tail = match verb == "approve" && rw.truthy() {
                true => format!(
                    ": its rework round {}, so the merge request lacks the owner's last words",
                    first_of(&[&verdict, "is running"])
                ),
                false => String::new(),
            };
            return Err(Exit(format!(
                "squad: {kind} takes {}{tail}",
                actions.join(", ")
            )));
        }
        if ops.agent() {
            if let Some(why) = self.agent_refusal(&i, verb, feedback, desk)? {
                return Err(Exit(why));
            }
        }
        let found = match kind.as_str() {
            "merge" | "review" => self.decide_mr(&i, verb, feedback, desk, ops)?,
            "rule_change" => self.decide_rule(&i, verb, feedback, desk, ops)?,
            "stuck" if verb == "rework" => self.rework(&i, feedback, desk, ops)?,
            "question" if text(&or_empty(i.get("source")), "type") == "intake" => {
                self.decide_draft(id, verb)?
            }
            _ => Found {
                status: "applied".into(),
                message: String::new(),
            },
        };
        let status = found.status;
        let message = match (found.message.is_empty(), verb) {
            (false, _) => found.message,
            (true, "approve") => "accepted".into(),
            (true, "reject") => "rejected".into(),
            (true, "defer") => "hidden for a day".into(),
            _ => String::new(),
        };
        let actor = ops.actor();
        let project = text(&i, "project");
        let row = o(vec![
            ("ts", s(&iso(self.clock.now()))),
            ("id", s(id)),
            ("verb", s(verb)),
            ("feedback", s(feedback)),
            ("kind", s(&kind)),
            ("project", s(project)),
            ("status", s(&status)),
            ("message", s(&message)),
            ("actor", s(&actor)),
        ]);
        self.store.append(DECISIONS, &mut |_| line(&row))?;
        let fb = if feedback.is_empty() {
            Value::Null
        } else {
            s(feedback)
        };
        for (p, _, w) in self.all_workers() {
            let key = text(&w, "key");
            if queue_id(&p, &w) == id && slug(key, 81) {
                let data = vec![
                    ("id", s(id)),
                    ("verb", s(verb)),
                    ("status", s(&status)),
                    ("feedback", fb.clone()),
                ];
                self.journal_event(&p, key, "decision", &actor, s(&message), data)?;
            }
        }
        Ok(o(vec![
            ("id", s(id)),
            ("verb", s(verb)),
            ("status", s(&status)),
            ("message", s(&message)),
        ]))
    }

    fn personal(&self, url: &str, ops: &dyn Ops) -> bool {
        let policy = parse(&self.root_text(ops, "merge-policy.json")).unwrap_or(Value::Null);
        let path = url.split_once("://").map_or(url, |x| x.1);
        let owner = path
            .split_once('/')
            .map_or("", |x| x.1)
            .split('/')
            .next()
            .unwrap_or("");
        match policy.get("personal_owners") {
            Some(Value::Arr(a)) => a.iter().any(|x| x.as_str() == Some(owner)),
            _ => false,
        }
    }
}

pub struct Front<'a, S, C> {
    pub engine: &'a Engine<S, C>,
    pub desk: &'a dyn Desk,
    pub ops: &'a dyn Ops,
}

impl<S: Store, C: Clock> Api for Front<'_, S, C> {
    fn queue(&self, req: QueueRequest) -> Result<Reply, ApiError> {
        let e = self.engine;
        if let Some(m) = &req.mv {
            return e.queue_move(m, req.json);
        }
        let items = e.owner_queue(true, false, self.desk, self.ops);
        let text = match req.json {
            true => dumps(
                &o(vec![
                    ("version", Value::int(1)),
                    ("generated_at", s(&iso(e.clock.now()))),
                    ("items", Value::Arr(items)),
                ]),
                Some(2),
            ),
            false => e.queue_text(&items),
        };
        Ok(Reply {
            text,
            json: None,
            exit: 0,
        })
    }

    fn decide(&self, req: DecideRequest) -> Result<Reply, ApiError> {
        if req.verb.is_empty() {
            return Err(ApiError::Refused(
                "usage: bin/squad decide <id> <approve|reject|rework|defer> [feedback] [--request-id <key>]".into(),
            ));
        }
        let mut args = vec![req.id.clone(), req.verb.clone()];
        args.extend(req.words.iter().cloned());
        let feedback = req.words.join(" ").trim().to_string();
        let e = self.engine;
        let r = e.once("decide", req.request_id.as_deref(), &args, || {
            e.decide(&req.id, &req.verb, &feedback, self.desk, self.ops)
        });
        match r {
            Ok(v) => Ok(Reply {
                text: String::new(),
                json: Some(v),
                exit: 0,
            }),
            Err(Exit(why)) => Err(ApiError::Refused(why)),
        }
    }
}

use crate::fence;
use crate::journal::{chars, first_line, get_or_null, jsonl, obj, or_empty};
use crate::json::{dumps, py_str, Value};
use crate::queue::{after, k_project, text, whole, Forge, DEAD_ENDS, PROJECT_CAP};
use crate::{epoch, iso, slug, Clock, Engine, Store};
use std::collections::BTreeMap;
use std::io;

pub const STEPS: [(&str, &str); 7] = [
    ("Claimed", "REQUEST.md"),
    ("Contract", "CONTRACT.md"),
    ("Implementing", "NOTES.md"),
    ("Review", "REVIEW.md"),
    ("Evidence", "EVIDENCE.md"),
    ("Verdict", "verdict.json"),
    ("Shipped", "SHIPPED.json"),
];
const ON_OWNER: [&str; 5] = ["waits_owner", "stalled", "failed", "unmet", "verified"];
const ENDED: [&str; 2] = ["waits_owner", "done"];
const ROW_FIELDS: [&str; 9] = [
    "key", "repo", "status", "session", "task_id", "mr_url", "risk", "reason", "proof",
];
const TYPING_WINDOW_SEC: f64 = 120.0;
const NO_REPORT: &str = "finished without a report";
const ORPHANED: &str = "orphaned";
const WAITING: &str = "waiting";
const NO_RECORD: &str = "the card file has no worker record";
const ASKED: &str = "_asked";
const ASK_EVERY_SEC: f64 = 86_400.0;

fn or_null(s: &str) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        Value::str(s)
    }
}

fn section(text: &str, name: &str) -> String {
    let head = format!("## {name}\n");
    let at = if text.starts_with(&head) {
        Some(0)
    } else {
        text.find(&format!("\n{head}")).map(|i| i + 1)
    };
    let Some(at) = at else {
        return String::new();
    };
    let body = &text[at + head.len()..];
    let end = if body.starts_with("## ") {
        0
    } else {
        body.find("\n## ").map_or(body.len(), |i| i + 1)
    };
    body[..end].trim().to_string()
}

pub fn lead_repos(squad_md: &str) -> Vec<String> {
    squad_md
        .split('\n')
        .filter_map(|l| l.strip_prefix("repos:"))
        .find(|rest| !rest.is_empty())
        .map(|rest| {
            rest.trim_start_matches([' ', '\t'])
                .split(',')
                .map(str::trim)
                .filter(|r| !r.is_empty())
                .map(String::from)
                .collect()
        })
        .unwrap_or_default()
}

/// The project whose lead answers a message that mentions nobody: the `responder:` line right under `channel: free`.
pub fn channel_responder(squad_md: &str) -> Option<String> {
    let (_, after) = squad_md.split_once("channel: free\n")?;
    let name = after.lines().next()?.strip_prefix("responder:")?.trim();
    (!name.is_empty()).then(|| name.to_string())
}

pub fn channel_name(squad_md: &str) -> Value {
    let after_heading = squad_md
        .strip_prefix("# ")
        .and_then(|r| r.split_once('\n'))
        .and_then(|(_, r)| r.strip_prefix('\n'))
        .and_then(|r| r.strip_prefix("name:"));
    let line = after_heading.or_else(|| squad_md.strip_prefix("name:"));
    let name = line.map_or("", |l| {
        l.trim_start_matches([' ', '\t'])
            .split('\n')
            .next()
            .unwrap_or("")
            .trim()
    });
    or_null(name)
}

pub fn waiting(workers: &[Value]) -> i64 {
    let mut latest: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    for w in workers {
        let key = text(w, "key");
        let card = match text(w, "thread") {
            "" => key,
            t => t,
        };
        let line = (card.to_string(), lineage(key).to_string());
        let since = match text(w, "started") {
            "" => text(w, "queued_at"),
            s => s,
        };
        let status = if w.get("waits_main").is_some_and(Value::truthy) {
            "waits_main"
        } else {
            text(w, "status")
        };
        if latest
            .get(&line)
            .is_none_or(|(was, _)| since >= was.as_str())
        {
            latest.insert(line, (since.to_string(), status.to_string()));
        }
    }
    let mut cards: Vec<&str> = latest
        .iter()
        .filter(|(_, (_, s))| ON_OWNER.contains(&s.as_str()))
        .map(|((card, _), _)| card.as_str())
        .collect();
    cards.dedup();
    cards.len() as i64
}

pub fn project_cap<S: Store, C: Clock>(e: &Engine<S, C>, p: &str) -> i64 {
    let model = fence::read(&e.store, &format!("{p}/model.json"));
    whole(model.get("workers"), PROJECT_CAP)
}

const NOW_MAX: usize = 200;

impl<S: Store, C: Clock> Engine<S, C> {
    /// The lead's one-line "now" in `<p>/now.json`: whitespace (newlines too) collapses to single spaces,
    /// the text is cut at 200 characters, an empty text clears the line (the command asks for that with `--clear`). Returns the stored line or null.
    pub fn set_now(&self, p: &str, text: &str) -> io::Result<Value> {
        if !slug(p, 61) || !self.store.is_dir(p) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no project {p}"),
            ));
        }
        let path = format!("{p}/now.json");
        let _lock = self.store.lock(&path)?;
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if line.is_empty() {
            self.store.take(&path)?;
            return Ok(Value::Null);
        }
        let now = Value::Obj(vec![
            (
                "text".into(),
                Value::str(&line.chars().take(NOW_MAX).collect::<String>()),
            ),
            ("at".into(), Value::str(&iso(self.clock.now()))),
        ]);
        self.store.write(&path, dumps(&now, Some(1)).as_bytes())?;
        Ok(now)
    }

    /// The project's line as `squad now <p>` prints it: `{"text","at"}`, or null. Changes nothing.
    pub fn get_now(&self, p: &str) -> io::Result<Value> {
        if !slug(p, 61) || !self.store.is_dir(p) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no project {p}"),
            ));
        }
        Ok(self.now_line(p).unwrap_or(Value::Null))
    }

    /// The stored "now" line, or None when there is none.
    pub fn now_line(&self, p: &str) -> Option<Value> {
        let n = fence::read(&self.store, &format!("{p}/now.json"));
        n.get("text")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())?;
        Some(n)
    }

    pub fn status(&self, p: &str, forge: &dyn Forge, lead: Value) -> io::Result<Value> {
        let forge = &self.in_runs(p, forge);
        let workers = self.workers(p)?;
        let seen = fence::read(&self.store, &format!("{p}/watch.json"));
        let batches = self.batches(p)?;
        let mut rows = Vec::new();
        let mut synced: Option<Value> = None;
        let orphans = self.orphans(p, forge)?;
        for (w, recorded) in workers
            .iter()
            .map(|w| (w, true))
            .chain(orphans.iter().map(|w| (w, false)))
        {
            let w = &crate::result::read_as(w, forge);
            let key = text(w, "key");
            let st = self.step(w, forge);
            let mut r = obj();
            for k in ROW_FIELDS {
                r.set(k, get_or_null(w, k));
            }
            // ponytail: the title comes from cards/<key>.md, where squad writes every card; a worker's own `card` path is not read.
            let card_text = self.text_of(&format!("{p}/cards/{key}.md"));
            let title = self
                .card(p, key)
                .and_then(|c| c.get("title").map(String::from))
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| first_line(&card_text, 100));
            r.set("title", or_null(&title));
            r.set("started", get_or_null(w, "started"));
            let at = seen
                .get(key)
                .and_then(|s| s.get("at"))
                .filter(|a| a.truthy());
            r.set(
                "last_progress",
                at.and_then(Value::as_f64)
                    .map_or(Value::Null, |t| Value::str(&iso(t))),
            );
            r.set("queue_id", or_null(&queue_id(p, w)));
            r.set("step", st.clone());
            r.set("finished", get_or_null(w, "finished"));
            let batch = batches.iter().find(|b| match b.get("keys") {
                Some(Value::Arr(ks)) => ks.iter().any(|k| k.as_str() == Some(key)),
                _ => false,
            });
            r.set("batch", batch.map_or(Value::Null, |b| get_or_null(b, "id")));
            r.set("queued_at", get_or_null(w, "queued_at"));
            r.set("thread", Value::str(&self.thread(p, key)));
            r.set("outcome", or_null(&self.outcome(p, key, w)));
            if crate::result::finished(w) && slug(key, 81) {
                if let Some(l) = crate::result::label_of(w, &self.events(p, key)) {
                    r.set("outcome_label", Value::str(&l));
                }
            }
            r.set("lease_until", self.lease_until(p, key, w));
            rows.push(r);
            if recorded {
                self.sync(p, w, &st, forge, &mut synced)?;
            }
        }
        let state_file = format!("{p}/state.json");
        let mut state = fence::read(&self.store, &state_file);
        let squad_md = self.text_of(&format!("{p}/SQUAD.md"));
        let repos = lead_repos(&squad_md);
        let channel = Value::Obj(vec![
            (
                "kind".into(),
                Value::str(if repos.is_empty() { "free" } else { "project" }),
            ),
            (
                "repos".into(),
                Value::Arr(repos.iter().map(|r| Value::str(r)).collect()),
            ),
            ("name".into(), channel_name(&squad_md)),
        ]);
        let finished: Vec<Value> = batches
            .iter()
            .take(batches.len().saturating_sub(1))
            .rev()
            .filter(|b| b.get("finished").is_some_and(Value::truthy))
            .take(5)
            .map(|b| {
                let report = or_empty(b.get("report"));
                let summary = match report.get("summary") {
                    Some(v) if v.truthy() => v.clone(),
                    _ => Value::str(NO_REPORT),
                };
                Value::Obj(vec![
                    ("id".into(), get_or_null(b, "id")),
                    ("finished".into(), get_or_null(b, "finished")),
                    ("summary".into(), summary),
                ])
            })
            .collect();
        let coordinator = fence::read(&self.store, &format!("{p}/coordinator.json"));
        let schedules = fence::read(&self.store, &format!("{p}/schedules.json"));
        state.set("project", Value::str(p));
        state.set("updated", Value::str(&iso(self.clock.now())));
        let mut lead = lead;
        if let (true, Some(now)) = (lead.truthy(), self.now_line(p)) {
            lead.set("now", now);
        }
        state.set("lead", lead.clone());
        state.set("workers", Value::Arr(rows));
        state.set("waiting_on_owner", Value::int(waiting(&workers)));
        state.set("batch", batches.last().cloned().unwrap_or(Value::Null));
        state.set("batches", Value::Arr(finished));
        state.set("channel", channel);
        state.set("threads", Value::Arr(self.thread_rows(p)?));
        state.set(
            "coordinator",
            if coordinator.get("session").is_some_and(Value::truthy) {
                coordinator
            } else {
                Value::Null
            },
        );
        state.set("typing", Value::Arr(self.typing(p, &lead)?));
        state.set(
            "schedules",
            schedules
                .get("items")
                .cloned()
                .unwrap_or(Value::Arr(Vec::new())),
        );
        if self.project_initialized(p) {
            let text = crate::json::dumps(&state, Some(1));
            let mut stored = fence::read(&self.store, &state_file);
            stored.set("updated", get_or_null(&state, "updated"));
            if crate::json::dumps(&stored, Some(1)) != text {
                self.store.write(&state_file, text.as_bytes())?;
            }
        }
        Ok(state)
    }

    fn orphans(&self, p: &str, forge: &dyn Forge) -> io::Result<Vec<Value>> {
        let recorded = self.store.list(&format!("{p}/workers"))?;
        Ok(self
            .store
            .list(&format!("{p}/cards"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".md"))
            .filter(|key| !recorded.contains(&format!("{key}.json")))
            .map(|key| {
                let held_for_owner = |k: &str| {
                    self.after_record(p, k)
                        .is_ok_and(|w| DEAD_ENDS.contains(&text(&w, "status")))
                };
                let open = self
                    .card(p, key)
                    .filter(|c| !after(c).any(held_for_owner))
                    .and_then(|c| {
                        after(&c)
                            .find(|k| !self.merged_in(p, k, forge))
                            .map(String::from)
                    });
                let (status, reason) = match open {
                    Some(k) => (WAITING, format!("after {k}")),
                    None => (ORPHANED, NO_RECORD.to_string()),
                };
                Value::Obj(vec![
                    ("key".into(), Value::str(key)),
                    ("status".into(), Value::str(status)),
                    ("reason".into(), Value::str(&reason)),
                ])
            })
            .collect())
    }

    fn dead_after(
        &self,
        p: &str,
        k: &str,
        orphaned: &mut dyn FnMut(&str, &str) -> io::Result<bool>,
    ) -> io::Result<Option<String>> {
        let Ok(w) = self.after_record(p, k) else {
            return Ok(None);
        };
        if w.truthy() {
            let s = text(&w, "status");
            return Ok(matches!(s, "failed" | "cancelled").then(|| s.to_string()));
        }
        let (q, key) = (k_project(p, k), k.rsplit('/').next().unwrap_or(k));
        let gone = self.carded(q, key) && orphaned(q, key)?;
        Ok(gone.then(|| ORPHANED.to_string()))
    }

    pub(crate) fn unanswered(&self, p: &str, key: &str, id: &str, decided: &[Value]) -> bool {
        let evs = self.events(p, key);
        let Some(i) = evs.iter().rposition(|e| {
            text(e, "schema") == "decision@1" && e.get("data").is_some_and(|d| text(d, "id") == id)
        }) else {
            return false;
        };
        let asked = epoch(text(&evs[i], "ts")).unwrap_or(0.0);
        let in_thread = evs[i..]
            .iter()
            .any(|e| text(e, "type") == "decision" && text(e, "id") == id);
        let in_log = decided
            .iter()
            .any(|d| text(d, "id") == id && epoch(text(d, "ts")).unwrap_or(0.0) >= asked);
        !in_thread && !in_log
    }

    pub(crate) fn ask_dead(
        &self,
        p: &str,
        seen: &mut Value,
        now: f64,
        forge: &dyn Forge,
    ) -> io::Result<Vec<String>> {
        let last = seen.get(ASKED).and_then(Value::as_f64);
        let decided = jsonl(&self.store.read("decisions.jsonl").unwrap_or_default());
        let mut keys: Vec<String> = self
            .store
            .list(&format!("{p}/cards"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".md"))
            .filter(|k| slug(k, 81))
            .map(String::from)
            .collect();
        keys.sort();
        let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut orphaned = |q: &str, key: &str| -> io::Result<bool> {
            if !found.contains_key(q) {
                let keys = self
                    .orphans(q, forge)?
                    .iter()
                    .filter(|o| text(o, "status") == ORPHANED)
                    .map(|o| text(o, "key").to_string())
                    .collect();
                found.insert(q.to_string(), keys);
            }
            Ok(found[q].iter().any(|k| k == key))
        };
        // ponytail: only a same-project orphan names its waiters; other dead waits keep their own question.
        let mut waits: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut found_dead: Vec<(String, Option<(String, String)>)> = Vec::new();
        for key in &keys {
            let w = self.record(p, key);
            if w.truthy() && text(&w, "status") != "queued" {
                continue;
            }
            let Some(card) = self.card(p, key) else {
                continue;
            };
            let mut dead = None;
            for k in after(&card) {
                if let Some(s) = self.dead_after(p, k, &mut orphaned)? {
                    dead = Some((k.to_string(), s));
                    break;
                }
            }
            match dead {
                Some((k, s)) if s == ORPHANED && k_project(p, &k) == p => {
                    let root = k.rsplit('/').next().unwrap_or(&k).to_string();
                    waits.entry(root).or_default().push(key.clone());
                }
                Some(d) => found_dead.push((key.clone(), Some(d))),
                None if !w.truthy() && orphaned(p, key)? => found_dead.push((key.clone(), None)),
                None => {}
            }
        }
        let wanted: Vec<(String, String, String)> = found_dead
            .into_iter()
            .map(|(key, dead)| {
                let (id, mut said) = match dead {
                    Some((k, s)) => (
                        format!("{p}:after-{key}"),
                        format!("{key} waits after {k}, which is {s}"),
                    ),
                    None => (
                        format!("{p}:orphan-{key}"),
                        format!("{key} is orphaned: {NO_RECORD}"),
                    ),
                };
                if let Some(w) = waits.get(&key) {
                    let n = match w.len() {
                        1 => "1 card waits".to_string(),
                        n => format!("{n} cards wait"),
                    };
                    said.push_str(&format!("; {n} on it: {}", w.join(", ")));
                }
                (id, said, key)
            })
            .collect();
        for key in &keys {
            for id in [format!("{p}:orphan-{key}"), format!("{p}:after-{key}")] {
                if wanted.iter().any(|(want, _, _)| *want == id)
                    || !self.unanswered(p, key, &id, &decided)
                {
                    continue;
                }
                let data = vec![("id", Value::str(&id)), ("verb", Value::str("withdrawn"))];
                let why = Value::str("the question no longer holds");
                self.journal_event(p, key, "decision", "squad", why, data)?;
            }
        }
        if last.is_some_and(|t| (0.0..ASK_EVERY_SEC).contains(&(now - t))) {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for (id, said, key) in wanted {
            if self.unanswered(p, &key, &id, &decided) {
                continue;
            }
            let ask = format!("{said}. Restart {key} or cancel {key}?");
            let actions = Value::Arr(vec![Value::str("restart"), Value::str("cancel")]);
            let data = vec![
                ("mentions", Value::Arr(vec![Value::str("owner")])),
                ("schema", Value::str("decision@1")),
                (
                    "data",
                    Value::Obj(vec![
                        ("id".into(), Value::str(&id)),
                        ("actions".into(), actions),
                    ]),
                ),
            ];
            self.journal_event(p, &key, "message", "squad", Value::str(&ask), data)?;
            out.push(format!("{key}: asked the owner: {said}"));
        }
        if !out.is_empty() {
            seen.set(ASKED, Value::Num(crate::json::py_float(now)));
        }
        Ok(out)
    }

    pub fn batches(&self, p: &str) -> io::Result<Vec<Value>> {
        let mut out: Vec<Value> = self
            .store
            .list(&format!("{p}/batches"))?
            .iter()
            .filter(|f| f.ends_with(".json"))
            .map(|f| fence::read(&self.store, &format!("{p}/batches/{f}")))
            .filter(Value::truthy)
            .collect();
        let id = |b: &Value| b.get("id").and_then(Value::as_f64).unwrap_or(0.0);
        out.sort_by(|a, b| id(a).total_cmp(&id(b)));
        Ok(out)
    }

    pub fn lead_ref(&self, p: &str) -> (String, &'static str) {
        let marker = self
            .text_of(&format!("{p}/lead-session"))
            .trim()
            .to_string();
        if !marker.is_empty() {
            return (marker, "interactive");
        }
        let id = self.text_of(&format!("{p}/lead.id")).trim().to_string();
        (id, "background")
    }

    fn typing(&self, p: &str, lead: &Value) -> io::Result<Vec<Value>> {
        let live = lead.get("alive").is_some_and(Value::truthy);
        let starting = self.exists(&format!("{p}/lead.starting"));
        let waiting = text(lead, "waiting");
        // ponytail: no transcript is read, so a lead shows typing only while it waits on a prompt, starts or lives with no turn seen.
        let (word, any_age) = if live && !waiting.is_empty() {
            (format!("waiting for your {waiting}"), true)
        } else if starting || live {
            ("starting".to_string(), false)
        } else {
            return Ok(Vec::new());
        };
        let now = self.clock.now();
        let mut out = Vec::new();
        for (t, f) in self.threads(p)? {
            let evs = jsonl(&self.store.read(&f).unwrap_or_default());
            let Some(last) = evs.iter().rev().find(|e| text(e, "type") == "message") else {
                continue;
            };
            let at = epoch(&chars(text(last, "ts"), 20)).unwrap_or(0.0);
            let fresh = any_age || now - at <= TYPING_WINDOW_SEC;
            if text(last, "actor") == "owner" && at > 0.0 && at <= now && fresh {
                out.push(Value::Obj(vec![
                    ("thread".into(), Value::str(&t)),
                    ("actor".into(), Value::str(&format!("lead-{p}"))),
                    ("doing".into(), Value::str(&word)),
                ]));
            }
        }
        Ok(out)
    }

    fn sync(
        &self,
        p: &str,
        w: &Value,
        st: &Value,
        forge: &dyn Forge,
        synced: &mut Option<Value>,
    ) -> io::Result<()> {
        let k = text(w, "key");
        if !self.carded(p, k) {
            return Ok(());
        }
        let now = Value::Obj(vec![
            ("status".into(), get_or_null(w, "status")),
            ("step".into(), get_or_null(st, "name")),
            ("mr".into(), get_or_null(w, "mr_url")),
        ]);
        let file = format!("{p}/journal-sync.json");
        let known = synced.get_or_insert_with(|| fence::read(&self.store, &file));
        if now.py_eq(&or_empty(known.get(k).filter(|v| v.truthy()))) {
            return Ok(());
        }
        *synced = None;
        self.locked(&file, |seen| {
            let was = or_empty(seen.get(k).filter(|v| v.truthy()));
            if now.py_eq(&was) {
                return Ok(());
            }
            seen.set(k, now.clone());
            let me = format!("worker-{k}");
            let changed = |f: &str| !get_or_null(&now, f).py_eq(&get_or_null(&was, f));
            if changed("status") {
                let status = vec![("status", get_or_null(&now, "status"))];
                self.journal_event(p, k, "state", &me, get_or_null(w, "reason"), status)?;
            }
            if now.get("step").is_some_and(Value::truthy) && changed("step") {
                self.journal_event(p, k, "step", &me, Value::Null, vec![("step", st.clone())])?;
            }
            let mr = get_or_null(&now, "mr");
            if mr.truthy() && changed("mr") {
                let risk = vec![("risk", get_or_null(w, "risk"))];
                self.journal_event(p, k, "mr", &me, mr.clone(), risk)?;
                let proof = or_empty(w.get("proof"));
                let tests: Vec<Value> = match proof.get("tests_added") {
                    Some(Value::Arr(a)) => a
                        .iter()
                        .filter_map(|x| x.get("name").filter(|n| n.truthy()).cloned())
                        .collect(),
                    _ => Vec::new(),
                };
                if !tests.is_empty() {
                    let data = Value::Obj(vec![("tests".into(), Value::Arr(tests))]);
                    let proof = vec![("schema", Value::str("proof@1")), ("data", data)];
                    self.journal_event(p, k, "proof", &me, Value::Null, proof)?;
                }
            }
            let status = text(&now, "status");
            let task = text(w, "task_id");
            if ENDED.contains(&status) && !ENDED.contains(&text(&was, "status")) && !task.is_empty()
            {
                let state_md = forge.run_text(task, "STATE.md");
                let decided: Vec<Value> = section(&state_md, "assumptions")
                    .lines()
                    .filter_map(|x| x.strip_prefix("- "))
                    .map(|x| Value::str(x.trim()))
                    .collect();
                let data = Value::Obj(vec![
                    (
                        "verdict".into(),
                        get_or_null(&forge.run_file(task, "verdict.json"), "overall"),
                    ),
                    ("decided".into(), Value::Arr(decided)),
                    ("mr".into(), get_or_null(w, "mr_url")),
                ]);
                let said = or_null(&section(&state_md, "behaviour"));
                let summary = vec![("schema", Value::str("summary@1")), ("data", data)];
                self.journal_event(p, k, "summary", &me, said, summary)?;
            }
            if status == "waits_owner" && mr.truthy() && text(&was, "status") != "waits_owner" {
                if let Some(from) = self.card_from(p, k) {
                    if self.thread(p, &from) != self.thread(p, k) {
                        let title = self
                            .card(p, k)
                            .and_then(|c| c.get("title").map(String::from))
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| k.to_string());
                        let said = format!(
                            "@you {title}: the merge request waits for you, {}",
                            text(&now, "mr")
                        );
                        let to = vec![("mentions", Value::Arr(vec![Value::str("owner")]))];
                        self.journal_event(
                            p,
                            &from,
                            "message",
                            &format!("lead-{p}"),
                            Value::str(&said),
                            to,
                        )?;
                    }
                }
            }
            Ok(())
        })
    }

    fn step(&self, w: &Value, forge: &dyn Forge) -> Value {
        let task = text(w, "task_id");
        if text(w, "status") == "queued" || text(w, "repo").is_empty() || task.is_empty() {
            return Value::Null;
        }
        match (1..=STEPS.len())
            .rev()
            .find(|&n| forge.run_has(task, STEPS[n - 1].1))
        {
            None => Value::Null,
            Some(n) => Value::Obj(vec![
                ("name".into(), Value::str(STEPS[n - 1].0)),
                ("n".into(), Value::int(n as i64)),
                ("of".into(), Value::int(STEPS.len() as i64)),
            ]),
        }
    }

    pub(crate) fn thread(&self, p: &str, key: &str) -> String {
        let mut seen = vec![key.to_string()];
        let mut t = key.to_string();
        while let Some(k) = self
            .card(p, &t)
            .and_then(|c| c.get("continues").map(String::from))
            .filter(|k| !k.is_empty() && self.card(p, k).is_some())
        {
            if let Some(i) = seen.iter().position(|s| *s == k) {
                return seen[i..].iter().min().cloned().unwrap_or(k);
            }
            seen.push(k.clone());
            t = k;
        }
        t
    }

    fn outcome(&self, p: &str, key: &str, w: &Value) -> String {
        let since = match text(w, "started") {
            "" => text(w, "reserved"),
            s => s,
        };
        let since = crate::journal::iso_epoch(since);
        let last = if slug(key, 81) {
            self.events(p, key).into_iter().rfind(|e| {
                text(e, "type") == "outcome" && crate::journal::iso_epoch(text(e, "ts")) >= since
            })
        } else {
            None
        };
        match last {
            Some(e) => text(&e, "outcome").to_string(),
            None => match text(w, "status") {
                "done" | "waits_owner" => "complete",
                "failed" | "unmet" | "verified" | "stalled" => "fail",
                "cancelled" => "cancel",
                _ => "",
            }
            .to_string(),
        }
    }

    fn lease_until(&self, p: &str, key: &str, w: &Value) -> Value {
        if text(w, "status") != "running" {
            return Value::Null;
        }
        let lease = fence::read(&self.store, &format!("{p}/leases/{key}.json"));
        let since = match text(w, "started") {
            "" => text(w, "reserved"),
            s => s,
        };
        let fresh = epoch(text(&lease, "at")).zip(epoch(since));
        if fresh.is_some_and(|(at, since)| at >= since) {
            or_null(text(&lease, "until"))
        } else {
            Value::Null
        }
    }
}

pub(crate) fn queue_id(p: &str, w: &Value) -> String {
    let status = text(w, "status");
    let mr = text(w, "mr_url");
    // ponytail: the merge request number is the URL's last digits; the Forge adapter is not asked.
    let number: String = mr
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        .unwrap_or("")
        .to_string();
    if status == "waits_owner" && !mr.is_empty() {
        format!("{}:mr-{number}", py_str(&get_or_null(w, "repo")))
    } else if status == "stalled" || status == "failed" && text(w, "task_id").is_empty() {
        format!("{p}:worker-{}", py_str(&get_or_null(w, "key")))
    } else {
        String::new()
    }
}

fn lineage(key: &str) -> &str {
    match key.rfind("-r") {
        Some(i) if i + 2 < key.len() && key[i + 2..].bytes().all(|c| c.is_ascii_digit()) => {
            &key[..i]
        }
        _ => key,
    }
}

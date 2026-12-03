use crate::card::Card;
use crate::fence::{self, FenceError, Want};
use crate::json::{dumps, parse, Value};
use crate::{iso, slug, Clock, Engine, Store};
use std::collections::hash_map::RandomState;
use std::collections::HashSet;
use std::fmt;
use std::hash::BuildHasher;
use std::io;

pub trait Load {
    fn load1(&self) -> Option<f64>;
    fn cpus(&self) -> usize;
}

pub trait Forge {
    fn mr_state(&self, repo: &str, url: &str) -> Option<String>;
    fn shipped_mr(&self, task_id: &str) -> Option<String>;
}

pub trait Launch {
    fn start(&self, p: &str, key: &str) -> Result<(), String>;
}

pub struct Host<'a> {
    pub load: &'a dyn Load,
    pub forge: &'a dyn Forge,
    pub launch: &'a dyn Launch,
    pub load_max: Option<f64>,
}

pub const FORGE_TRIES: usize = 3;
pub const DIGEST_WAIT_SEC: f64 = 2.0 * 3600.0;
pub const TICK_SEC: f64 = 60.0;
const PROJECT_CAP: (i64, i64, i64) = (3, 1, 10);
const MACHINE_CAP: (i64, i64, i64) = (6, 1, 20);
const DEAD_ENDS: [&str; 2] = ["cancelled", "needs_owner"];
const LEFT_THE_QUEUE: [&str; 6] = [
    "running",
    "stopping",
    "done",
    "cancelled",
    "waits_owner",
    "needs_owner",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub project: String,
    pub key: String,
    pub priority: i64,
    pub queued_at: String,
    pub kind: String,
    pub text: String,
}

impl Entry {
    fn value(&self) -> Value {
        Value::Obj(vec![
            ("project".into(), Value::str(&self.project)),
            ("key".into(), Value::str(&self.key)),
            ("priority".into(), Value::int(self.priority)),
            ("queued_at".into(), Value::str(&self.queued_at)),
            (
                "blocker".into(),
                Value::Obj(vec![
                    ("kind".into(), Value::str(&self.kind)),
                    ("text".into(), Value::str(&self.text)),
                ]),
            ),
        ])
    }

    fn from(v: &Value) -> Option<Entry> {
        let s = |v: Option<&Value>| v.and_then(Value::as_str).map(String::from);
        let b = v.get("blocker");
        Some(Entry {
            project: s(v.get("project"))?,
            key: s(v.get("key"))?,
            priority: v.get("priority").and_then(Value::as_f64).unwrap_or(0.0) as i64,
            queued_at: s(v.get("queued_at"))?,
            kind: s(b.and_then(|b| b.get("kind"))).unwrap_or_default(),
            text: s(b.and_then(|b| b.get("text"))).unwrap_or_default(),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Started(String),
    Waiting(Entry),
    Dropped(String, String),
    Refused(String, String),
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Step::Started(k) => write!(f, "started {k}"),
            Step::Waiting(e) => write!(f, "waiting {}: {}: {}", e.key, e.kind, e.text),
            Step::Dropped(k, why) => write!(f, "dropped {k}: {why}"),
            Step::Refused(k, why) => write!(f, "refused {k}: {why}"),
        }
    }
}

struct Claim {
    project: String,
    key: String,
    repo: String,
    scope: Vec<(String, String)>,
}

pub fn scope(touches: &str) -> Vec<(String, String)> {
    touches
        .split(',')
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(|x| {
            let mut parts: Vec<&str> = Vec::new();
            for seg in x.split('/') {
                match seg {
                    "" | "." => {}
                    ".." if parts.last().is_some_and(|l| *l != "..") => {
                        parts.pop();
                    }
                    s => parts.push(s),
                }
            }
            let g = if parts.is_empty() {
                ".".to_string()
            } else {
                parts.join("/")
            };
            let prefix = match g.find(['*', '?', '[']) {
                _ if g == "." => String::new(),
                Some(i) => g[..i].to_string(),
                None => format!("{g}/"),
            };
            (g, prefix)
        })
        .collect()
}

fn overlap<'a>(a: &'a [(String, String)], b: &'a [(String, String)]) -> Option<(&'a str, &'a str)> {
    a.iter().find_map(|(x, px)| {
        b.iter()
            .find(|(_, py)| px.starts_with(py.as_str()) || py.starts_with(px.as_str()))
            .map(|(y, _)| (x.as_str(), y.as_str()))
    })
}

fn whole(v: Option<&Value>, (dflt, lo, hi): (i64, i64, i64)) -> i64 {
    let n = match v {
        Some(Value::Num(t)) if t.bytes().all(|c| c.is_ascii_digit() || c == b'-') => t.parse().ok(),
        Some(Value::Str(s))
            if (1..=3).contains(&s.len()) && s.bytes().all(|c| c.is_ascii_digit()) =>
        {
            s.parse().ok()
        }
        _ => None,
    };
    n.filter(|n| (lo..=hi).contains(n)).unwrap_or(dflt)
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn priority(card: &Card) -> i64 {
    card.get("priority")
        .and_then(|p| p.parse().ok())
        .unwrap_or(0)
}

fn without(v: &Value, drop: &[&str]) -> Value {
    match v {
        Value::Obj(m) => Value::Obj(
            m.iter()
                .filter(|(k, _)| !drop.contains(&k.as_str()))
                .cloned()
                .collect(),
        ),
        _ => Value::Obj(Vec::new()),
    }
}

fn after(card: &Card) -> impl Iterator<Item = &str> {
    card.get("after")
        .unwrap_or("")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|k| !k.is_empty())
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn queue(&self, p: &str) -> Vec<Entry> {
        match self
            .store
            .read(&format!("{p}/queue.json"))
            .map(|b| parse(&String::from_utf8_lossy(&b)))
        {
            Ok(Ok(Value::Arr(a))) => a.iter().filter_map(Entry::from).collect(),
            _ => Vec::new(),
        }
    }

    pub fn digest(&self, p: &str) -> Vec<Entry> {
        let old = iso(self.clock.now() - DIGEST_WAIT_SEC);
        self.queue(p)
            .into_iter()
            .filter(|e| e.kind == "waits_owner" || e.queued_at <= old)
            .collect()
    }

    pub fn run(&self, p: &str, key: &str, host: &Host) -> io::Result<Step> {
        let merged = self.merged_before_lock(p, Some(key), host);
        let _run = self.store.lock(&format!("{p}/run"))?;
        let _slots = self.store.lock("slots")?;
        let refused = |why: String| Ok(Step::Refused(key.into(), why));
        let Some(card) = slug(key, 81).then(|| self.card(p, key)).flatten() else {
            return refused(format!("no {p}/cards/{key}.md"));
        };
        let status = text(&self.record(p, key), "status").to_string();
        if card.get("repo").unwrap_or("").is_empty() {
            return refused(format!("no {p}/cards/{key}.md with a repo: line"));
        }
        if card.get("title").unwrap_or("").is_empty() {
            return refused(format!("no title: line in {p}/cards/{key}.md"));
        }
        if status == "running" {
            return refused("a worker runs it".into());
        }
        if fence::FINAL.contains(&status.as_str()) {
            return refused(format!(
                "it is {status}, a final state; a new card asks for more work"
            ));
        }
        if after(&card).any(|k| k == key) {
            return refused("its after: names the card itself".into());
        }
        let mut q = self.queue(p);
        let now = iso(self.clock.now());
        match q.iter_mut().find(|e| e.key == key) {
            Some(e) if self.owner_blocked(p, key, &e.queued_at) => {
                e.kind = "new".into();
                e.queued_at = now;
            }
            Some(e) => e.kind = "new".into(),
            None => q.push(Entry {
                project: p.into(),
                key: key.into(),
                priority: priority(&card),
                queued_at: now,
                kind: "new".into(),
                text: String::new(),
            }),
        }
        let steps = self.pass(p, q, host, Some(key), &merged)?;
        Ok(steps
            .into_iter()
            .find(|s| match s {
                Step::Started(k) | Step::Dropped(k, _) | Step::Refused(k, _) => k == key,
                Step::Waiting(e) => e.key == key,
            })
            .unwrap_or_else(|| Step::Dropped(key.into(), "not in the queue".into())))
    }

    pub fn tick(&self, p: &str, host: &Host) -> io::Result<Vec<Step>> {
        if self.queue(p).is_empty() {
            return Ok(Vec::new());
        }
        let merged = self.merged_before_lock(p, None, host);
        let _run = self.store.lock(&format!("{p}/run"))?;
        let _slots = self.store.lock("slots")?;
        let q = self.queue(p);
        self.pass(p, q, host, None, &merged)
    }

    pub fn tick_loop(
        &self,
        p: &str,
        host: &Host,
        every: f64,
        rounds: Option<u64>,
        out: &mut dyn FnMut(io::Result<Vec<Step>>),
    ) {
        let mut n = 0;
        loop {
            out(self.tick(p, host));
            n += 1;
            if rounds.is_some_and(|r| n >= r) {
                return;
            }
            self.clock.sleep(every);
        }
    }

    fn pass(
        &self,
        p: &str,
        mut q: Vec<Entry>,
        host: &Host,
        owner_run: Option<&str>,
        merged: &HashSet<String>,
    ) -> io::Result<Vec<Step>> {
        let before = dumps(&Value::Arr(q.iter().map(Entry::value).collect()), Some(1));
        let now = self.clock.now();
        let mut running = self.running_all()?;
        let cap = whole(
            fence::read(&self.store, &format!("{p}/model.json")).get("workers"),
            PROJECT_CAP,
        );
        let mcap = whole(
            fence::read(&self.store, "config.json").get("max_workers"),
            MACHINE_CAP,
        );
        let limit = host.load_max.unwrap_or(2.0 * host.load.cpus() as f64);
        let load = host.load.load1();
        q.sort_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then(a.queued_at.cmp(&b.queued_at))
        });
        let (mut keep, mut steps) = (Vec::new(), Vec::new());
        for mut e in q {
            let rec = self.record(p, &e.key);
            let status = text(&rec, "status");
            let card = self.card(p, &e.key);
            let gone = if LEFT_THE_QUEUE.contains(&status) && owner_run != Some(&e.key) {
                Some(format!("it is {status}"))
            } else if card.is_none() {
                Some(format!("no {p}/cards/{}.md", e.key))
            } else if self.owner_blocked(p, &e.key, &e.queued_at) {
                Some("the owner blocked it".into())
            } else {
                None
            };
            let card = match (gone, card) {
                (None, Some(c)) => c,
                (why, _) => {
                    steps.push(Step::Dropped(e.key, why.unwrap_or_default()));
                    continue;
                }
            };
            e.priority = priority(&card);
            let repo = card.get("repo").unwrap_or("").to_string();
            let mine = scope(card.get("touches").unwrap_or(""));
            let busy = running.iter().filter(|c| c.project == p).count() as i64;
            let until = text(&rec, "until");
            let hit = running
                .iter()
                .filter(|c| c.repo == repo && (c.project != p || c.key != e.key))
                .find_map(|c| overlap(&mine, &c.scope).map(|(x, y)| (x, y, &c.key)));
            let blocker = if let Some(b) = self.after_blocker(p, &card, merged) {
                Some(b)
            } else if text(&rec, "hold") == "limit"
                && status == "queued"
                && until > iso(now).as_str()
            {
                Some(("limit", format!("the usage limit holds it until {until}")))
            } else if let Some((x, y, k)) = hit {
                Some((
                    "touches",
                    format!("touches: {x} overlaps {y} of {k} in {repo}"),
                ))
            } else if busy >= cap {
                Some(("slots", format!("{cap} workers run")))
            } else if running.len() as i64 >= mcap {
                Some((
                    "machine",
                    format!("the machine runs {} of {mcap} workers", running.len()),
                ))
            } else {
                load.filter(|l| *l >= limit).map(|l| {
                    (
                        "load",
                        format!("the 1-minute load average {l:.2} is not below {limit}"),
                    )
                })
            };
            let (kind, why) = match blocker {
                Some((k, t)) => (k.to_string(), t),
                None => match self.start(p, &e.key, &repo, &rec, now, host)? {
                    Ok(()) => {
                        running.push(Claim {
                            project: p.into(),
                            key: e.key.clone(),
                            repo,
                            scope: mine,
                        });
                        steps.push(Step::Started(e.key));
                        continue;
                    }
                    Err(why) => ("start".to_string(), why),
                },
            };
            if kind == "waits_owner" && e.kind != "waits_owner" {
                self.emit(p, &e.key, &why, now)?;
            }
            if (&kind, &why) != (&e.kind, &e.text) {
                e.kind = kind;
                e.text = why;
                self.hold(p, &e, &repo, &self.record(p, &e.key))?;
            }
            steps.push(Step::Waiting(e.clone()));
            keep.push(e);
        }
        let after = dumps(
            &Value::Arr(keep.iter().map(Entry::value).collect()),
            Some(1),
        );
        if after != before || self.store.read(&format!("{p}/queue.json")).is_err() {
            self.store
                .write(&format!("{p}/queue.json"), after.as_bytes())?;
        }
        Ok(steps)
    }

    fn card(&self, p: &str, key: &str) -> Option<Card> {
        let b = self.store.read(&format!("{p}/cards/{key}.md")).ok()?;
        Card::parse(&String::from_utf8_lossy(&b))
    }

    fn record(&self, p: &str, key: &str) -> Value {
        fence::read(&self.store, &format!("{p}/workers/{key}.json"))
    }

    fn running_all(&self) -> io::Result<Vec<Claim>> {
        let mut out = Vec::new();
        for q in self.store.list("")? {
            for f in self.store.list(&format!("{q}/workers"))? {
                let Some(key) = f.strip_suffix(".json") else {
                    continue;
                };
                let rec = self.record(&q, key);
                if text(&rec, "status") == "running" {
                    let card = self.card(&q, key);
                    out.push(Claim {
                        project: q.clone(),
                        key: key.into(),
                        repo: text(&rec, "repo").into(),
                        scope: scope(card.as_ref().and_then(|c| c.get("touches")).unwrap_or("")),
                    });
                }
            }
        }
        Ok(out)
    }

    fn merged_before_lock(&self, p: &str, extra: Option<&str>, host: &Host) -> HashSet<String> {
        let keys: HashSet<String> = self
            .queue(p)
            .iter()
            .map(|e| e.key.as_str())
            .chain(extra)
            .filter_map(|k| self.card(p, k))
            .flat_map(|c| after(&c).map(String::from).collect::<Vec<_>>())
            .collect();
        keys.into_iter()
            .filter(|k| self.merged(p, k, host))
            .collect()
    }

    fn after_blocker(
        &self,
        p: &str,
        card: &Card,
        merged: &HashSet<String>,
    ) -> Option<(&'static str, String)> {
        let mut wait = None;
        for k in after(card) {
            if merged.contains(k) {
                continue;
            }
            let status = text(&self.record(p, k), "status").to_string();
            if DEAD_ENDS.contains(&status.as_str()) {
                return Some(("waits_owner", format!("after {k} is {status}")));
            }
            let shown = if status.is_empty() {
                "no worker yet"
            } else {
                &status
            };
            wait.get_or_insert((
                "after",
                format!("after {k}, which has not merged ({shown})"),
            ));
        }
        wait
    }

    pub fn merged(&self, p: &str, key: &str, host: &Host) -> bool {
        let w = self.record(p, key);
        if text(&w, "status") == "done" {
            return true;
        }
        let url = match (text(&w, "mr_url"), text(&w, "task_id")) {
            ("", "") => None,
            ("", task) => host.forge.shipped_mr(task),
            (u, _) => Some(u.to_string()),
        };
        let Some(url) = url else { return false };
        (0..FORGE_TRIES)
            .find_map(|_| host.forge.mr_state(text(&w, "repo"), &url))
            .is_some_and(|s| s == "merged")
    }

    fn owner_blocked(&self, p: &str, key: &str, since: &str) -> bool {
        let Ok(b) = self.store.read(&format!("{p}/cards/{key}.events.jsonl")) else {
            return false;
        };
        let last = String::from_utf8_lossy(&b)
            .lines()
            .filter_map(|l| parse(l).ok())
            .rfind(|ev| text(ev, "type") == "outcome");
        last.is_some_and(|ev| text(&ev, "outcome") == "block" && text(&ev, "ts") > since)
    }

    fn start(
        &self,
        p: &str,
        key: &str,
        repo: &str,
        old: &Value,
        now: f64,
        host: &Host,
    ) -> io::Result<Result<(), String>> {
        let wf = format!("{p}/workers/{key}.json");
        let status = old.get("status").cloned().unwrap_or(Value::Null);
        let dispatch = format!(
            "{:012x}",
            RandomState::new().hash_one((p, key, now.to_bits())) & 0xffff_ffff_ffff
        );
        let attempt = old.get("attempt").and_then(Value::as_f64).unwrap_or(0.0) as i64 + 1;
        let mut data = without(old, &["hold", "reason", "finished", "until"]);
        for (k, v) in [
            ("key", Value::str(key)),
            ("repo", Value::str(repo)),
            ("status", Value::str("running")),
            ("pid", Value::Null),
            ("reserved", Value::str(&iso(now))),
            ("dispatch", Value::str(&dispatch)),
            ("attempt", Value::int(attempt)),
            (
                "retry_of",
                old.get("dispatch").cloned().unwrap_or(Value::Null),
            ),
            ("prior_status", status.clone()),
        ] {
            data.set(k, v);
        }
        match fence::put(&self.store, &wf, data, &[("status", Want::Is(status))]) {
            Err(FenceError::Refused(why)) => return Ok(Err(why)),
            Err(FenceError::Io(e)) => return Err(e),
            Ok(_) => {}
        }
        let Err(why) = host.launch.start(p, key) else {
            return Ok(Ok(()));
        };
        let mut back = without(old, &["finished"]);
        back.set("status", Value::str("queued"));
        let mine = [("dispatch", Want::Is(Value::str(&dispatch)))];
        match fence::put(&self.store, &wf, back, &mine) {
            Err(FenceError::Io(e)) => Err(e),
            _ => Ok(Err(format!("the worker did not start: {why}"))),
        }
    }

    fn hold(&self, p: &str, e: &Entry, repo: &str, old: &Value) -> io::Result<()> {
        let status = old.get("status").cloned().unwrap_or(Value::Null);
        let mut data = without(old, &["finished"]);
        for (k, v) in [
            ("key", Value::str(&e.key)),
            ("repo", Value::str(repo)),
            ("status", Value::str("queued")),
            ("hold", Value::str(&e.kind)),
            ("reason", Value::str(&e.text)),
            ("queued_at", Value::str(&e.queued_at)),
        ] {
            data.set(k, v);
        }
        match fence::put(
            &self.store,
            &format!("{p}/workers/{}.json", e.key),
            data,
            &[("status", Want::Is(status))],
        ) {
            Err(FenceError::Io(e)) => Err(e),
            _ => Ok(()),
        }
    }

    fn emit(&self, p: &str, key: &str, why: &str, now: f64) -> io::Result<()> {
        let f = format!("{p}/cards/{key}.events.jsonl");
        let _lock = self.store.lock(&f)?;
        let mut have = self.store.read(&f).unwrap_or_default();
        let n = String::from_utf8_lossy(&have)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        let ev = Value::Obj(vec![
            ("n".into(), Value::int(n as i64 + 1)),
            ("ts".into(), Value::str(&iso(now))),
            ("thread".into(), Value::str(key)),
            ("actor".into(), Value::str("squad")),
            ("type".into(), Value::str("state")),
            ("text".into(), Value::str(why)),
            ("status".into(), Value::str("waits_owner")),
        ]);
        have.extend_from_slice(format!("{}\n", dumps(&ev, None)).as_bytes());
        self.store.write(&f, &have)
    }
}

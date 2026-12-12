use crate::api::{ApiError, QueueMove, Reply};
use crate::card::Card;
use crate::config::Machine;
use crate::engine::setting;
use crate::feed::AskState;
use crate::fence::{self, FenceError, Want};
use crate::journal;
use crate::json::{dumps, parse, py_float, Value};
use crate::result::{DIED, LOST};
use crate::{epoch, iso, slug, Clock, Engine, Store};
use std::cmp::Ordering;
use std::collections::hash_map::RandomState;
use std::collections::HashSet;
use std::fmt;
use std::hash::BuildHasher;
use std::io;

pub(crate) const WEEK_SECONDS: f64 = 7.0 * 86_400.0;

pub(crate) fn over_week(started: &[String], key: &str, kind: &str, week: i64) -> Option<i64> {
    if week <= 0 || kind == "fix-main" {
        return None;
    }
    let n = started.iter().filter(|k| *k != key).count() as i64;
    (n >= week).then_some(n)
}

pub trait Load {
    fn load1(&self) -> Option<f64>;
    fn cpus(&self) -> usize;
}

pub trait Forge {
    fn mr_state(&self, repo: &str, url: &str) -> Option<String>;
    fn mr_states(&self, asks: &[(String, String)], limit: usize) -> MrStates {
        let mut out = MrStates::default();
        for (repo, url) in asks.iter().take(limit) {
            out.sent += 1;
            if let Some(s) = self.mr_state(repo, url) {
                out.states.push((url.clone(), s));
            }
        }
        out
    }
    /// The merge request's description and comments; `None` when the forge could not be read.
    fn mr_review(&self, _repo: &str, _url: &str) -> Option<crate::ports::Review> {
        None
    }
    fn shipped_mr(&self, task_id: &str) -> Option<String>;
    fn shipped_mr_in(&self, _runs: &str, task_id: &str) -> Option<String> {
        self.shipped_mr(task_id)
    }
    fn run_file(&self, _task_id: &str, _file: &str) -> Value {
        Value::Obj(Vec::new())
    }
    fn run_has(&self, _task_id: &str, _file: &str) -> bool {
        false
    }
    fn run_text(&self, _task_id: &str, _file: &str) -> String {
        String::new()
    }
    fn run_file_in(&self, _runs: &str, task_id: &str, file: &str) -> Value {
        self.run_file(task_id, file)
    }
    fn run_has_in(&self, _runs: &str, task_id: &str, file: &str) -> bool {
        self.run_has(task_id, file)
    }
    fn run_text_in(&self, _runs: &str, task_id: &str, file: &str) -> String {
        self.run_text(task_id, file)
    }
}

pub struct InRuns<'a> {
    pub inner: &'a dyn Forge,
    pub runs: String,
}

impl Forge for InRuns<'_> {
    fn mr_state(&self, repo: &str, url: &str) -> Option<String> {
        self.inner.mr_state(repo, url)
    }
    fn mr_states(&self, asks: &[(String, String)], limit: usize) -> MrStates {
        self.inner.mr_states(asks, limit)
    }
    fn mr_review(&self, repo: &str, url: &str) -> Option<crate::ports::Review> {
        self.inner.mr_review(repo, url)
    }
    fn shipped_mr(&self, task_id: &str) -> Option<String> {
        self.inner.shipped_mr_in(&self.runs, task_id)
    }
    fn run_file(&self, task_id: &str, file: &str) -> Value {
        self.inner.run_file_in(&self.runs, task_id, file)
    }
    fn run_has(&self, task_id: &str, file: &str) -> bool {
        self.inner.run_has_in(&self.runs, task_id, file)
    }
    fn run_text(&self, task_id: &str, file: &str) -> String {
        self.inner.run_text_in(&self.runs, task_id, file)
    }
    fn shipped_mr_in(&self, runs: &str, task_id: &str) -> Option<String> {
        self.inner.shipped_mr_in(runs, task_id)
    }
    fn run_file_in(&self, runs: &str, task_id: &str, file: &str) -> Value {
        self.inner.run_file_in(runs, task_id, file)
    }
    fn run_has_in(&self, runs: &str, task_id: &str, file: &str) -> bool {
        self.inner.run_has_in(runs, task_id, file)
    }
    fn run_text_in(&self, runs: &str, task_id: &str, file: &str) -> String {
        self.inner.run_text_in(runs, task_id, file)
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct MrStates {
    pub states: Vec<(String, String)>,
    pub sent: usize,
    pub reset: Option<f64>,
}

pub trait Launch {
    fn card(&self, p: &str, key: &str) -> String;
    fn start(
        &self,
        p: &str,
        key: &str,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<u32, String>;
    fn alive(&self, pid: i64) -> bool;
    fn working(&self, _w: &Value, _since: f64) -> bool {
        false
    }
    fn busy(&self, _w: &Value) -> bool {
        false
    }
    fn kill(&self, pid: i64);
    /// Why no worker can sign in to its agent on this machine (its login is gone), or None when it can or the
    /// check cannot tell. Asked at most once per queue pass, and only when a card is about to start.
    fn signed_out(&self) -> Option<String> {
        None
    }
}

pub struct Host<'a> {
    pub load: &'a dyn Load,
    pub forge: &'a dyn Forge,
    pub launch: &'a dyn Launch,
    pub load_max: Option<f64>,
    pub machine: &'a Machine,
}

pub const FORGE_TRIES: usize = 3;
pub const DIGEST_WAIT_SEC: f64 = 2.0 * 3600.0;
pub const TICK_SEC: f64 = 60.0;
pub(crate) const PROJECT_CAP: (i64, i64, i64) = (3, 1, 10);
pub const MACHINE_CAP: (i64, i64, i64) = (6, 1, 20);
pub(crate) const DEAD_ENDS: [&str; 2] = ["cancelled", "needs_owner"];

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub project: String,
    pub key: String,
    pub priority: i64,
    pub queued_at: String,
    pub kind: String,
    pub text: String,
    /// Set by `squad queue move`: the owner's place in the queue. Ranked entries start before unranked ones.
    pub rank: Option<i64>,
}

/// Where `squad queue move` puts a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place<'a> {
    Top,
    Before(&'a str),
    After(&'a str),
}

impl Entry {
    pub(crate) fn value(&self) -> Value {
        let mut v = Value::Obj(vec![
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
        ]);
        if let Some(r) = self.rank {
            v.set("rank", Value::int(r));
        }
        v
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
            rank: v.get("rank").and_then(Value::as_f64).map(|r| r as i64),
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Started(String),
    Waiting(Entry),
    Dropped(String, String),
    Refused(String, String),
    Note(String),
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Step::Started(k) => write!(f, "started {k}"),
            Step::Waiting(e) => {
                let named = e.text.starts_with(&format!("{}: ", e.kind));
                let kind = if named {
                    String::new()
                } else {
                    format!("{}: ", e.kind)
                };
                write!(f, "waiting {}: {kind}{}", e.key, e.text)
            }
            Step::Dropped(k, why) => write!(f, "dropped {k}: {why}"),
            Step::Refused(k, why) => write!(f, "refused {k}: {why}"),
            Step::Note(line) => f.write_str(line),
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

pub(crate) fn overlap<'a>(
    a: &'a [(String, String)],
    b: &'a [(String, String)],
) -> Option<(&'a str, &'a str)> {
    a.iter().find_map(|(x, px)| {
        b.iter()
            .find(|(_, py)| px.starts_with(py.as_str()) || py.starts_with(px.as_str()))
            .map(|(y, _)| (x.as_str(), y.as_str()))
    })
}

pub fn whole(v: Option<&Value>, (dflt, lo, hi): (i64, i64, i64)) -> i64 {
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

pub(crate) fn text<'a>(v: &'a Value, k: &str) -> &'a str {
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

/// The owner's order (`rank`) first, then priority, then `queued_at`.
pub(crate) fn start_order(q: &mut [Entry]) {
    q.sort_by(|a, b| match (a.rank, b.rank) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => b
            .priority
            .cmp(&a.priority)
            .then(a.queued_at.cmp(&b.queued_at)),
    });
}

pub(crate) fn names_itself(p: &str, key: &str, k: &str) -> bool {
    k == key || k.split_once('/') == Some((p, key))
}

pub(crate) fn unmerged(k: &str, status: &str) -> String {
    let shown = if status.is_empty() {
        "no worker yet"
    } else {
        status
    };
    format!("after {k}, which has not merged ({shown})")
}

pub(crate) fn k_project<'a>(p: &'a str, k: &'a str) -> &'a str {
    k.split_once('/').map_or(p, |(q, _)| q)
}

pub(crate) fn after_url(w: &Value, forge: &dyn Forge) -> Option<String> {
    match (text(w, "mr_url"), text(w, "task_id")) {
        ("", "") => None,
        ("", task) => forge.shipped_mr(task),
        (u, _) => Some(u.to_string()),
    }
}

pub(crate) fn after(card: &Card) -> impl Iterator<Item = &str> {
    card.get("after")
        .unwrap_or("")
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|k| !k.is_empty())
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn queue(&self, p: &str) -> Vec<Entry> {
        let mut q = match self
            .store
            .read(&format!("{p}/queue.json"))
            .map(|b| parse(&String::from_utf8_lossy(&b)))
        {
            Ok(Ok(Value::Arr(a))) => a.iter().filter_map(Entry::from).collect(),
            _ => Vec::new(),
        };
        let listed: Vec<String> = q.iter().map(|e| e.key.clone()).collect();
        q.extend(
            self.queued_records(p)
                .into_iter()
                .filter(|e| !listed.contains(&e.key)),
        );
        q
    }

    fn queued_records(&self, p: &str) -> Vec<Entry> {
        let keys = self.store.list(&format!("{p}/workers")).unwrap_or_default();
        keys.iter()
            .filter_map(|f| f.strip_suffix(".json"))
            .filter_map(|key| {
                let rec = self.record(p, key);
                let at = text(&rec, "queued_at");
                let live = text(&rec, "status") == "queued"
                    && self.card(p, key).is_some()
                    && !self.owner_blocked(p, key, at);
                live.then(|| Entry {
                    project: p.into(),
                    key: key.into(),
                    priority: self.card(p, key).as_ref().map_or(0, priority),
                    queued_at: at.into(),
                    kind: text(&rec, "hold").into(),
                    text: text(&rec, "reason").into(),
                    rank: None,
                })
            })
            .collect()
    }

    /// Puts `key` at `place` in the project's queue and numbers the whole queue, so the tick starts cards in
    /// this order. The queue is read and written under the lock the tick holds. `Err` is a refusal.
    pub fn move_in_queue(
        &self,
        p: &str,
        key: &str,
        place: Place,
    ) -> io::Result<Result<Vec<Entry>, String>> {
        if !slug(p, 61) || !self.project_initialized(p) {
            return Ok(Err(format!("unknown project {p}")));
        }
        let _run = self.store.lock(&format!("{p}/run"))?;
        let mut q = self.queue(p);
        start_order(&mut q);
        let at = |q: &[Entry], k: &str| q.iter().position(|e| e.key == k);
        let Some(i) = at(&q, key) else {
            return Ok(Err(format!("{key} is not in {p}'s queue")));
        };
        let anchor = match place {
            Place::Top => None,
            Place::Before(a) | Place::After(a) => Some(a),
        };
        if anchor == Some(key) {
            return Ok(Err(format!("{key} cannot move next to itself")));
        }
        let entry = q.remove(i);
        let to = match (place, anchor.map(|a| at(&q, a))) {
            (Place::Top, _) => 0,
            (_, Some(None)) => {
                return Ok(Err(format!(
                    "{} is not in {p}'s queue",
                    anchor.unwrap_or("")
                )))
            }
            (Place::After(_), Some(Some(j))) => j + 1,
            (_, Some(Some(j))) => j,
            (_, None) => 0,
        };
        q.insert(to, entry);
        for (n, e) in q.iter_mut().enumerate() {
            e.rank = Some(n as i64);
        }
        let all = dumps(&Value::Arr(q.iter().map(Entry::value).collect()), Some(1));
        self.store
            .write(&format!("{p}/queue.json"), all.as_bytes())?;
        Ok(Ok(q))
    }

    /// `squad queue move`: the reply lists the project's queue in its new order, as `{version, project, items}`.
    pub fn queue_move(&self, m: &QueueMove, json: bool) -> Result<Reply, ApiError> {
        let place = match (&m.before, &m.after) {
            (Some(a), _) => Place::Before(a),
            (_, Some(a)) => Place::After(a),
            _ => Place::Top,
        };
        let q = match self.move_in_queue(&m.project, &m.key, place) {
            Ok(Ok(q)) => q,
            Ok(Err(why)) => return Err(ApiError::Refused(format!("squad: queue move: {why}"))),
            Err(e) => return Err(ApiError::Failed(e.to_string())),
        };
        let text = if json {
            let items = q.iter().enumerate().map(|(n, e)| {
                let mut v = e.value();
                v.set("position", Value::int(n as i64 + 1));
                v
            });
            let out = Value::Obj(vec![
                ("version".into(), Value::int(1)),
                ("project".into(), Value::str(&m.project)),
                ("items".into(), Value::Arr(items.collect())),
            ]);
            dumps(&out, Some(2))
        } else {
            let at = q.iter().position(|e| e.key == m.key).map_or(0, |n| n + 1);
            format!("moved {} to {at} of {}", m.key, q.len())
        };
        Ok(Reply {
            text,
            json: None,
            exit: 0,
        })
    }

    pub fn digest(&self, p: &str) -> Vec<Entry> {
        let old = iso(self.clock.now() - DIGEST_WAIT_SEC);
        self.queue(p)
            .into_iter()
            .filter(|e| e.kind == "waits_owner" || (e.queued_at <= old && e.kind != "week"))
            .collect()
    }

    pub fn enqueue(&self, p: &str, key: &str, host: &Host) -> io::Result<Step> {
        if !self.project_initialized(p) {
            return Ok(Step::Refused(
                key.into(),
                format!("project {p} is not initialized (no {p}/SQUAD.md or {p}/squad.yaml)"),
            ));
        }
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
        if after(&card).any(|k| names_itself(p, key, k)) {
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
                rank: None,
            }),
        }
        let steps = self.pass(p, q, host, Some(key), &merged)?;
        Ok(steps
            .into_iter()
            .find(|s| match s {
                Step::Started(k) | Step::Dropped(k, _) | Step::Refused(k, _) => k == key,
                Step::Waiting(e) => e.key == key,
                Step::Note(_) => false,
            })
            .unwrap_or_else(|| Step::Dropped(key.into(), "not in the queue".into())))
    }

    pub fn tick(&self, p: &str, host: &Host) -> io::Result<Vec<Step>> {
        if !self.project_initialized(p) {
            return Ok(Vec::new());
        }
        let mut steps = self.reap(p, host)?;
        if self.queue(p).is_empty() {
            return Ok(steps);
        }
        let merged = self.merged_before_lock(p, None, host);
        let _run = self.store.lock(&format!("{p}/run"))?;
        let _slots = self.store.lock("slots")?;
        let q = self.queue(p);
        steps.extend(self.pass(p, q, host, None, &merged)?);
        Ok(steps)
    }

    pub fn reap(&self, p: &str, host: &Host) -> io::Result<Vec<Step>> {
        let running: Vec<String> = self
            .store
            .list(&format!("{p}/workers"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".json"))
            .filter(|k| matches!(text(&self.record(p, k), "status"), "running" | "stopping"))
            .map(String::from)
            .collect();
        if running.is_empty() {
            return Ok(Vec::new());
        }
        let _run = self.store.lock(&format!("{p}/run"))?;
        let now = self.clock.now();
        let lim = self.config_or_default(p).limits;
        self.slept_by(p, &running, now)?;
        let mut steps = Vec::new();
        for key in running {
            let w = self.record(p, &key);
            if text(&w, "status") != "running" {
                continue;
            }
            let lf = format!("{p}/leases/{key}.json");
            let lease = fence::read(&self.store, &lf);
            let until = text(&lease, "until");
            let since = match text(&w, "started") {
                "" => text(&w, "reserved"),
                s => s,
            };
            let at = text(&lease, "at");
            if !until.is_empty() && at >= since && until <= iso(now).as_str() {
                let step = match text(&lease, "step") {
                    "" => at,
                    s => s,
                };
                let step_t = epoch(step).unwrap_or(0.0);
                if now - step_t < lim.heartbeat_max_seconds
                    && host.launch.working(&w, epoch(at).unwrap_or(0.0))
                {
                    if text(&fence::read(&self.store, &lf), "at") == at {
                        let renewed = Value::Obj(vec![
                            ("until".into(), Value::str(&iso(now + lim.lease_seconds))),
                            ("at".into(), Value::str(&iso(now))),
                            ("by".into(), Value::str("heartbeat")),
                            ("step".into(), Value::str(step)),
                        ]);
                        self.store.write(&lf, dumps(&renewed, Some(1)).as_bytes())?;
                    }
                    continue;
                }
                let why = format!("lease lost: no step since its lease ran out at {until}");
                if self.stop_worker(p, &key, &w, "interrupted", &why, host)? {
                    let back = format!("{why}; back in the queue");
                    self.requeue(p, &key, "lease", &back, now, None)?;
                    self.store.take(&lf)?;
                    self.emit(
                        p,
                        &key,
                        "lease_lost",
                        &format!("{why}; the card is back in the queue"),
                        vec![],
                        now,
                    )?;
                    self.emit(
                        p,
                        &key,
                        "outcome",
                        &why,
                        vec![("outcome", Value::str("release"))],
                        now,
                    )?;
                    steps.push(Step::Note(format!("{key}: lease lost, back in the queue")));
                }
                continue;
            }
            let pid = w.get("pid").and_then(Value::as_f64);
            if !pid.is_some_and(|pid| host.launch.alive(pid as i64)) {
                if let Some(back) = self.lost_back(p, &key, &w, lim.restart_max, host)? {
                    if back {
                        steps.push(Step::Note(format!("{key}: died, back in the queue")));
                    }
                    continue;
                }
                let (end, why) = crate::result::ended(&w, DIED, &self.in_runs(p, host.forge));
                self.stop_worker(p, &key, &w, end, &why, host)?;
                steps.push(Step::Note(format!("{key}: died")));
            }
        }
        Ok(steps)
    }

    fn slept_by(&self, p: &str, running: &[String], now: f64) -> io::Result<()> {
        let Some(mono) = self.clock.mono() else {
            return Ok(());
        };
        let wf = format!("{p}/watch.json");
        let seen = fence::read(&self.store, &wf);
        let last = seen.get("_pass").cloned().unwrap_or(Value::Null);
        let mut seen = without(&seen, &["_pass"]);
        let num = |k| {
            last.get(k)
                .filter(|v| matches!(v, Value::Num(_)))
                .and_then(Value::as_f64)
        };
        if let (Some(wall), Some(was)) = (num("wall"), num("mono")) {
            let gap = if mono >= was {
                (now - wall) - (mono - was)
            } else {
                0.0
            };
            if gap >= self.config_or_default(p).limits.sleep_min_seconds {
                for key in running {
                    let lf = format!("{p}/leases/{key}.json");
                    let mut lease = fence::read(&self.store, &lf);
                    if let Some(until) = epoch(text(&lease, "until")) {
                        lease.set("until", Value::str(&iso(until + gap)));
                        self.store.write(&lf, dumps(&lease, Some(1)).as_bytes())?;
                    }
                }
                if let Value::Obj(m) = &mut seen {
                    for (_, v) in m.iter_mut() {
                        if let Some(at) = v.get("at").filter(|a| matches!(a, Value::Num(_))) {
                            let moved = Value::Num(py_float(at.as_f64().unwrap_or(0.0) + gap));
                            v.set("at", moved);
                        }
                    }
                }
            }
        }
        seen.set(
            "_pass",
            Value::Obj(vec![
                ("wall".into(), Value::Num(py_float(now))),
                ("mono".into(), Value::Num(py_float(mono))),
            ]),
        );
        self.store.write(&wf, dumps(&seen, Some(1)).as_bytes())
    }

    fn stop_worker(
        &self,
        p: &str,
        key: &str,
        w: &Value,
        status: &str,
        reason: &str,
        host: &Host,
    ) -> io::Result<bool> {
        let wf = format!("{p}/workers/{key}.json");
        let mine = |k: &'static str| (k, Want::Is(w.get(k).cloned().unwrap_or(Value::Null)));
        let mut cur = self.record(p, key);
        cur.set("status", Value::str("stopping"));
        let running = [
            mine("dispatch"),
            mine("attempt"),
            ("status", Want::Is(Value::str("running"))),
        ];
        match fence::put(&self.store, &wf, cur, &running) {
            Err(FenceError::Refused(_)) => return Ok(false),
            Err(FenceError::Io(e)) => return Err(e),
            Ok(_) => {}
        }
        if let Some(pid) = w.get("pid").and_then(Value::as_f64) {
            host.launch.kill(pid as i64);
        }
        let lock = format!("{p}/locks/{key}");
        let held = fence::read(&self.store, &lock)
            .get("dispatch")
            .cloned()
            .unwrap_or(Value::Null);
        if held == Value::Null || Some(&held) == w.get("dispatch") {
            self.store.take(&lock)?;
        }
        let mut end = self.record(p, key);
        for (k, v) in [
            ("status", status),
            ("reason", reason),
            ("finished", &iso(self.clock.now())),
        ] {
            end.set(k, Value::str(v));
        }
        match fence::put(&self.store, &wf, end, &[mine("dispatch"), mine("attempt")]) {
            Err(FenceError::Refused(_)) => Ok(false),
            Err(FenceError::Io(e)) => Err(e),
            Ok(_) => Ok(true),
        }
    }

    pub(crate) fn lost_back(
        &self,
        p: &str,
        key: &str,
        w: &Value,
        restart_max: f64,
        host: &Host,
    ) -> io::Result<Option<bool>> {
        if !self.lost_once(p, key, w, restart_max, host) {
            return Ok(None);
        }
        if !self.stop_worker(p, key, w, "interrupted", DIED, host)? {
            return Ok(Some(false));
        }
        let kept = w.get("failures").cloned().unwrap_or(Value::int(0));
        let now = self.clock.now();
        Ok(Some(self.requeue(
            p,
            key,
            "lost",
            LOST,
            now,
            Some(&kept),
        )?))
    }

    fn lost_once(&self, p: &str, key: &str, w: &Value, restart_max: f64, host: &Host) -> bool {
        let restarts = fence::read(&self.store, &format!("{p}/restarts.json"));
        let n = restarts.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        let lost_before = matches!(
            restarts.get("_why").and_then(|w| w.get(key)),
            Some(Value::Arr(a)) if a.iter().any(|r| r.as_str() == Some(LOST))
        );
        !text(w, "session").is_empty()
            && !text(w, "task_id").is_empty()
            && !crate::result::judged(w, &self.in_runs(p, host.forge))
            && n < restart_max
            && !lost_before
    }

    fn requeue(
        &self,
        p: &str,
        key: &str,
        hold: &str,
        reason: &str,
        now: f64,
        failures: Option<&Value>,
    ) -> io::Result<bool> {
        let w = self.record(p, key);
        let mut data = without(&w, &["finished"]);
        if let Some(n) = failures {
            data.set("failures", n.clone());
        }
        for (k, v) in [
            ("status", Value::str("queued")),
            ("hold", Value::str(hold)),
            ("reason", Value::str(reason)),
            ("prior_status", Value::str("interrupted")),
            ("pid", Value::Null),
            ("queued_at", Value::str(&iso(now))),
        ] {
            data.set(k, v);
        }
        let mine = |k: &'static str| (k, Want::Is(w.get(k).cloned().unwrap_or(Value::Null)));
        match fence::put(
            &self.store,
            &format!("{p}/workers/{key}.json"),
            data,
            &[mine("dispatch"), mine("attempt")],
        ) {
            Err(FenceError::Io(e)) => return Err(e),
            Err(FenceError::Refused(_)) => return Ok(false),
            Ok(_) => {}
        }
        let mut q = self.queue(p);
        if !q.iter().any(|e| e.key == key) {
            q.push(Entry {
                project: p.into(),
                key: key.into(),
                priority: self.card(p, key).as_ref().map_or(0, priority),
                queued_at: iso(now),
                kind: hold.into(),
                text: reason.into(),
                rank: None,
            });
            let all = dumps(&Value::Arr(q.iter().map(Entry::value).collect()), Some(1));
            self.store
                .write(&format!("{p}/queue.json"), all.as_bytes())?;
        }
        Ok(true)
    }
    pub(crate) fn dequeue(&self, p: &str, key: &str) -> io::Result<()> {
        let listed = |q: &[Entry]| q.iter().any(|e| e.key == key && e.project == p);
        if !listed(&self.queue(p)) {
            return Ok(());
        }
        let _run = self.store.lock(&format!("{p}/run"))?;
        let q = self.queue(p);
        if listed(&q) {
            let rest = q.iter().filter(|e| e.key != key).map(Entry::value);
            let all = dumps(&Value::Arr(rest.collect()), Some(1));
            self.store
                .write(&format!("{p}/queue.json"), all.as_bytes())?;
        }
        Ok(())
    }

    pub(crate) fn ended_early(&self, p: &str, w: &Value, host: &Host) -> bool {
        let runs = self.in_runs(p, host.forge);
        !text(w, "session").is_empty()
            && (!crate::result::judged(w, &runs) || crate::result::passed_unshipped(w, &runs))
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
        let project = self.project(p).unwrap_or_default();
        let no_env = |_: &str| None;
        let set = self
            .settings(
                p,
                &project,
                host.machine,
                host.load_max,
                &no_env,
                host.load.cpus(),
            )
            .unwrap_or_default();
        let cap = setting(&set, "workers.max") as i64;
        let mcap = setting(&set, "machine.workers.max") as i64;
        let limit = setting(&set, "machine.load.max");
        let load = host.load.load1();
        let week = setting(&set, "starts.perWeek") as i64;
        let mut started_week = if week > 0 {
            self.started_since(p, now - WEEK_SECONDS)?
        } else {
            Vec::new()
        };
        start_order(&mut q);
        // The usage limit is the account's, not one card's: once a card of p meets it, no card of p starts before
        // the reset, so a queue of siblings does not meet the same limit one after another.
        let stamp = iso(now);
        let limit_held = q
            .iter()
            .filter_map(|e| {
                let rec = self.record(p, &e.key);
                let until = text(&rec, "until").to_string();
                (text(&rec, "hold") == "limit" && text(&rec, "status") == "queued" && until > stamp)
                    .then(|| (until, e.key.clone()))
            })
            .max();
        // Only squad's own worker (`squad work`) runs the agent with this machine's login; another command signs in
        // its own way, so its cards are not held on the login.
        let builtin = self.pipeline(p).worker.get(1).map(String::as_str) == Some("work");
        let login: std::cell::OnceCell<Option<String>> = std::cell::OnceCell::new();
        let (mut keep, mut steps) = (Vec::new(), Vec::new());
        for mut e in q {
            let rec = self.record(p, &e.key);
            let status = text(&rec, "status");
            let card = self.card(p, &e.key);
            let gone = if !matches!(status, "" | "queued") && owner_run != Some(&e.key) {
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
            } else if let Some((until, by)) = limit_held.as_ref().filter(|_| status == "queued") {
                Some((
                    "limit",
                    format!("the usage limit {by} met holds {p} until {until}"),
                ))
            } else if status == "queued"
                && text(&rec, "hold") == "ask"
                && self.ask_state(text(&rec, "ask")).ok() == Some(AskState::Open)
            {
                Some((
                    "ask",
                    format!("waiting for the owner's answer to {}", text(&rec, "ask")),
                ))
            } else if let Some((x, y, k)) = hit {
                Some((
                    "touches",
                    format!("touches: {x} overlaps {y} of {k} in {repo}"),
                ))
            } else if let Some(n) =
                over_week(&started_week, &e.key, card.get("kind").unwrap_or(""), week)
            {
                Some((
                    "week",
                    format!("{n} of {week} card runs started in the last 7 days"),
                ))
            } else if busy >= cap {
                Some(("slots", format!("{cap} workers run")))
            } else if running.len() as i64 >= mcap {
                Some((
                    "machine",
                    format!("the machine runs {} of {mcap} workers", running.len()),
                ))
            } else if let Some(l) = load.filter(|l| *l >= limit) {
                Some((
                    "load",
                    format!("the 1-minute load average {l:.2} is not below {limit}"),
                ))
            } else if !builtin {
                None
            } else {
                login
                    .get_or_init(|| host.launch.signed_out())
                    .clone()
                    .map(|why| ("login", why))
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
                        if !started_week.contains(&e.key) {
                            started_week.push(e.key.clone());
                        }
                        steps.push(Step::Started(e.key));
                        continue;
                    }
                    Err(why) => ("start".to_string(), why),
                },
            };
            if kind == "waits_owner" && e.kind != "waits_owner" {
                self.emit(
                    p,
                    &e.key,
                    "state",
                    &why,
                    vec![("status", Value::str("waits_owner"))],
                    now,
                )?;
            }
            if (&kind, &why) != (&e.kind, &e.text) {
                e.kind = kind;
                e.text = why;
                self.hold(p, &e, &repo, &self.record(p, &e.key))?;
            }
            steps.push(Step::Waiting(e.clone()));
            keep.push(e);
        }
        if let Some(Some(why)) = login.get() {
            self.ask_login(p, why)?;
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

    /// One owner ask for a lost login, whichever project met it first: while one is open no other is written.
    fn ask_login(&self, p: &str, why: &str) -> io::Result<()> {
        let open = self
            .feed()?
            .iter()
            .filter(|l| text(l, "kind") == "login" && l.get("question").is_some())
            .any(|l| self.ask_state(text(l, "id")).ok() == Some(AskState::Open));
        if open {
            return Ok(());
        }
        self.ask(&crate::feed::Ask {
            project: p.into(),
            card: String::new(),
            session: String::new(),
            question: format!(
                "No worker can start: {why}. The queue starts again on its own once the login is back."
            ),
            options: Vec::new(),
            default: "every queued card waits; nothing starts until the login is back".into(),
            link: String::new(),
            kind: "login".into(),
            thread: String::new(),
            actor: "squad".into(),
        })
        .map(drop)
    }

    pub(crate) fn card(&self, p: &str, key: &str) -> Option<Card> {
        let b = self.store.read(&format!("{p}/cards/{key}.md")).ok()?;
        Card::parse(&String::from_utf8_lossy(&b))
    }

    pub(crate) fn record(&self, p: &str, key: &str) -> Value {
        fence::read(&self.store, &format!("{p}/workers/{key}.json"))
    }

    pub(crate) fn started_since(&self, p: &str, since: f64) -> io::Result<Vec<String>> {
        Ok(self
            .store
            .list(&format!("{p}/workers"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".json"))
            .filter(|k| {
                let rec = self.record(p, k);
                ["started", "reserved"]
                    .iter()
                    .map(|f| text(&rec, f))
                    .any(|at| !at.is_empty() && journal::iso_epoch(at) >= since)
            })
            .map(String::from)
            .collect())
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
            let w = match self.after_record(p, k) {
                Ok(w) => w,
                Err(why) => {
                    wait.get_or_insert(("after", why));
                    continue;
                }
            };
            let status = text(&w, "status");
            if DEAD_ENDS.contains(&status) {
                return Some(("waits_owner", format!("after {k} is {status}")));
            }
            wait.get_or_insert(("after", unmerged(k, status)));
        }
        wait
    }

    pub(crate) fn after_record(&self, p: &str, k: &str) -> Result<Value, String> {
        let Some((q, key)) = k.split_once('/') else {
            return Ok(self.record(p, k));
        };
        if !slug(q, 200) || !self.exists(&format!("{q}/SQUAD.md")) {
            return Err(format!("after {k}: no project {q}"));
        }
        let w = slug(key, 200).then(|| self.record(q, key));
        match w {
            Some(w) if w.truthy() || self.exists(&format!("{q}/cards/{key}.md")) => Ok(w),
            _ => Err(format!("after {k}: no card {key} in {q}")),
        }
    }

    pub fn merged(&self, p: &str, key: &str, host: &Host) -> bool {
        self.merged_in(p, key, host.forge)
    }

    pub(crate) fn merged_in(&self, p: &str, key: &str, forge: &dyn Forge) -> bool {
        let Ok(w) = self.after_record(p, key) else {
            return false;
        };
        if text(&w, "status") == "done" {
            return true;
        }
        let Some(url) = after_url(&w, &self.in_runs(k_project(p, key), forge)) else {
            return false;
        };
        (0..FORGE_TRIES)
            .find_map(|_| forge.mr_state(text(&w, "repo"), &url))
            .is_some_and(|s| s == "merged")
    }

    pub(crate) fn owner_blocked(&self, p: &str, key: &str, since: &str) -> bool {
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
        let cfg = match self.config(p) {
            Ok(c) => c,
            Err(e) => return Ok(Err(e.to_string())),
        };
        let worker = self.pipeline(p).worker;
        if worker.is_empty() {
            return Ok(Err(format!(
                    "no worker command; set spec.worker.command in {p}/squad.yaml, then run squad apply {p}"
                )));
        }
        let wf = format!("{p}/workers/{key}.json");
        let field = |k: &str| old.get(k).cloned().unwrap_or(Value::Null);
        let queued = text(old, "status") == "queued";
        let prior = field(if queued { "prior_status" } else { "status" });
        let prior_why = field(if queued { "prior_reason" } else { "reason" });
        let rf = format!("{p}/restarts.json");
        let mut restarts = fence::read(&self.store, &rf);
        let n = restarts.get(key).and_then(Value::as_f64).unwrap_or(0.0) as i64;
        let mut as_prior = old.clone();
        as_prior.set("status", prior.clone());
        let cut = prior.as_str() == Some("interrupted")
            || prior.as_str() == Some("failed") && self.ended_early(p, &as_prior, host);
        let again = cut && (n as f64) < cfg.limits.restart_max;
        let session = text(old, "session");
        let mut argv = worker;
        // ponytail: no check that the session's transcript exists before a resume.
        if again && !session.is_empty() {
            argv.extend(
                cfg.worker_resume
                    .iter()
                    .map(|a| a.replace("{session}", session)),
            );
        }
        self.store.take(&format!("{p}/leases/{key}.json"))?;
        let dispatch = format!(
            "{:012x}",
            RandomState::new().hash_one((p, key, now.to_bits())) & 0xffff_ffff_ffff
        );
        let attempt = old.get("attempt").and_then(Value::as_f64).unwrap_or(0.0) as i64 + 1;
        let spent =
            crate::result::failures(old, &self.in_runs(p, host.forge)) >= cfg.limits.max_failures;
        let mut data = without(
            old,
            &["hold", "reason", "finished", "sim", "sim_udid", "task_id"],
        );
        for (k, v) in [
            ("key", Value::str(key)),
            ("repo", Value::str(repo)),
            ("card", Value::str(&host.launch.card(p, key))),
            ("status", Value::str("running")),
            ("pid", Value::Null),
            ("reserved", Value::str(&iso(now))),
            ("dispatch", Value::str(&dispatch)),
            ("attempt", Value::int(attempt)),
            ("retry_of", field("dispatch")),
            ("prior_status", prior.clone()),
            ("prior_reason", prior_why.clone()),
        ] {
            data.set(k, v);
        }
        if !again && (spent || text(old, "status") == "needs_owner") {
            data.set("failures", Value::int(0));
        }
        let expect = [
            ("status", Want::Is(field("status"))),
            ("dispatch", Want::Is(field("dispatch"))),
            ("attempt", Want::Is(field("attempt"))),
        ];
        match fence::put(&self.store, &wf, data, &expect) {
            Err(FenceError::Refused(why)) => return Ok(Err(why)),
            Err(FenceError::Io(e)) => return Err(e),
            Ok(_) => {}
        }
        let mut why_list = restarts
            .get("_why")
            .cloned()
            .unwrap_or(Value::Obj(Vec::new()));
        if !again {
            restarts = without(&restarts, &[key]);
            if let Some(w) = restarts.get("_why") {
                restarts.set("_why", without(w, &[key]));
            }
            self.store
                .write(&rf, dumps(&restarts, Some(1)).as_bytes())?;
        }
        let model = fence::read(&self.store, &format!("{p}/model.json"));
        let mut env: Vec<(String, String)> = [
            ("SQUAD_PROJECT", p.to_string()),
            ("SQUAD_KEY", key.to_string()),
            ("SQUAD_DISPATCH", dispatch.clone()),
            ("SQUAD_ATTEMPT", attempt.to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        env.extend(self.lease_hook_env(p, key));
        for k in ["model", "effort", "runner"] {
            if let Some(v) = model
                .get(k)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
            {
                env.push((format!("SQUAD_{}", k.to_uppercase()), v.to_string()));
            }
        }
        let pid = match host.launch.start(p, key, &argv, &env) {
            Ok(pid) => pid,
            Err(why) => {
                let mut back = without(old, &["finished"]);
                back.set("status", Value::str("queued"));
                back.set("prior_status", prior);
                back.set("prior_reason", prior_why);
                let mine = [("dispatch", Want::Is(Value::str(&dispatch)))];
                return match fence::put(&self.store, &wf, back, &mine) {
                    Err(FenceError::Io(e)) => Err(e),
                    _ => Ok(Err(format!("the worker did not start: {why}"))),
                };
            }
        };
        if again {
            let mut reasons = match why_list.get(key) {
                Some(Value::Arr(a)) => a.clone(),
                _ => Vec::new(),
            };
            reasons.push(match text(old, "reason") {
                "" => Value::str("no reason kept"),
                r => Value::str(r),
            });
            why_list.set(key, Value::Arr(reasons));
            restarts.set(key, Value::int(n + 1));
            restarts.set("_why", why_list);
            self.store
                .write(&rf, dumps(&restarts, Some(1)).as_bytes())?;
        }
        let mut cur = self.record(p, key);
        if cur.get("pid").is_none_or(|v| *v == Value::Null) {
            cur.set("pid", Value::int(i64::from(pid)));
            let mine = [("dispatch", Want::Is(Value::str(&dispatch)))];
            if let Err(FenceError::Io(e)) = fence::put(&self.store, &wf, cur, &mine) {
                return Err(e);
            }
        }
        Ok(Ok(()))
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

    fn emit(
        &self,
        p: &str,
        key: &str,
        kind: &str,
        why: &str,
        extra: Vec<(&str, Value)>,
        now: f64,
    ) -> io::Result<()> {
        let f = format!("{p}/cards/{key}.events.jsonl");
        let _lock = self.store.lock(&f)?;
        let mut have = self.store.read(&f).unwrap_or_default();
        let n = String::from_utf8_lossy(&have)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count();
        let mut ev = Value::Obj(vec![
            ("n".into(), Value::int(n as i64 + 1)),
            ("ts".into(), Value::str(&iso(now))),
            ("thread".into(), Value::str(key)),
            ("actor".into(), Value::str("squad")),
            ("type".into(), Value::str(kind)),
            ("text".into(), Value::str(why)),
        ]);
        for (k, v) in extra {
            ev.set(k, v);
        }
        have.extend_from_slice(format!("{}\n", dumps(&ev, None)).as_bytes());
        self.store.write(&f, &have)
    }
}

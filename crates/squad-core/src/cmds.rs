use crate::config;
use crate::fence::{self, FenceError, Want, FINAL};
use crate::forge;
use crate::journal::{first_line, get_or_null, iso_epoch, jsonl, obj, or_empty};
use crate::json::{dumps, parse, py_float, py_str, Value};
use crate::queue::{
    after_url, names_itself, over_week, overlap, scope, text, unmerged, Host, MACHINE_CAP,
    WEEK_SECONDS,
};
use crate::status::{lead_repos, project_cap, queue_id};
use crate::wake::{self, Class, Gate};
use crate::{iso, slug, Clock, Engine, Store};
use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io;

pub const OUTCOMES: [&str; 5] = ["complete", "fail", "release", "block", "cancel"];
const CLOSABLE: [&str; 9] = [
    "queued",
    "running",
    "failed",
    "unmet",
    "verified",
    "stalled",
    "interrupted",
    "stopped",
    "waits_owner",
];
const FIX_CLOSED: [&str; 7] = [
    "done",
    "cancelled",
    "stopped",
    "failed",
    "unmet",
    "verified",
    "needs_owner",
];
const SUPERSEDED: [&str; 3] = ["failed", "unmet", "stopped"];
pub(crate) const MERGE_ENDS: [&str; 3] = ["failed", "unmet", "verified"];
pub const ASK: &str =
    "squad asks: your session showed no progress for 15 minutes. In at most 3 lines: what are you \
                       waiting for, and what would unblock you? Run no tool.";

pub trait Ops {
    fn actor(&self) -> String;
    fn agent(&self) -> bool;
    fn pid(&self) -> u32;
    fn alive(&self, pid: i64) -> bool;
    fn main_red(&self, repo: &str) -> Option<Value>;
    fn main_red_in(&self, repo: &str, _records: Option<&[String]>) -> Option<Value> {
        self.main_red(repo)
    }
    fn drift(
        &self,
        repo: &str,
        base: &str,
        touches: &[(String, String)],
    ) -> Result<Option<String>, String>;
    fn transcript(&self, session: &str) -> bool;
    fn watcher(&self, p: &str) -> Option<u32>;
    fn listening(&self, p: &str) -> bool;
    fn root_file(&self, rel: &str) -> Option<(Vec<u8>, f64)>;
    fn root_append(&self, rel: &str, row: &Value) -> io::Result<()>;
    fn main_health(&self, p: &str, repos: &[String]);
    fn progress(&self, w: &Value) -> u64;
    fn ask(&self, p: &str, key: &str, w: &Value, runner: &str) -> String;
    fn ship_held(&self, p: &str, runner: &str) -> Vec<String>;
    fn stop_session(&self, session: &str) -> Result<(), String>;
    fn shown(&self, state_path: &str) -> String;
    fn not_listening(&self, p: &str) -> String;
    fn outside_size(&self, _path: &str) -> Option<u64> {
        None
    }
    fn outside_bytes(&self, path: &str) -> io::Result<Vec<u8>> {
        Err(io::Error::new(io::ErrorKind::NotFound, path.to_string()))
    }
    fn hex4(&self) -> String {
        format!("{:04x}", self.pid() & 0xffff)
    }
    fn request_add(&self, _task: &str, _said: &str) -> io::Result<()> {
        Ok(())
    }
    fn secrets(&self, _body: &str) -> Vec<String> {
        Vec::new()
    }
    fn local_files(&self, _said: &str) -> Vec<String> {
        Vec::new()
    }
    fn head_ref(&self) -> String {
        String::new()
    }
    fn changed(&self, _worktree: &str) -> Option<bool> {
        None
    }
    fn wake(&self) -> crate::config::Wake {
        crate::config::Wake::default()
    }
    fn push(&self, _argv: &[String], _text: &str) -> Result<(), String> {
        Err("this host sends no push".into())
    }
    fn coordinator(&self, _p: &str, _argv: &[String], _prompt: &str) -> Result<i64, String> {
        Err("this host starts no coordinator".into())
    }
}

#[derive(Debug)]
pub struct Exit(pub String);

impl From<io::Error> for Exit {
    fn from(e: io::Error) -> Self {
        Exit(format!("squad: {e}"))
    }
}

fn pid_of(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Num(t) => t.parse::<f64>().ok().map(|f| f as i64),
        Value::Str(s) => s.trim().parse().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

fn attempt_of(w: &Value) -> [(&'static str, Want); 2] {
    let f = |k| Want::Is(w.get(k).cloned().unwrap_or(Value::Null));
    [("dispatch", f("dispatch")), ("attempt", f("attempt"))]
}

fn without(v: &Value, drop: &[&str]) -> Value {
    match v {
        Value::Obj(m) => Value::Obj(
            m.iter()
                .filter(|(k, _)| !drop.contains(&k.as_str()))
                .cloned()
                .collect(),
        ),
        _ => obj(),
    }
}

fn only(v: &Value, keep: &[&str]) -> Value {
    match v {
        Value::Obj(m) => Value::Obj(
            m.iter()
                .filter(|(k, _)| keep.contains(&k.as_str()))
                .cloned()
                .collect(),
        ),
        _ => obj(),
    }
}

fn minutes(secs: f64) -> String {
    crate::json::dumps(&crate::applied::number(secs / 60.0), None)
}

fn spent(w: &Value, max_failures: f64, forge: &dyn crate::queue::Forge) -> bool {
    let n = crate::result::failures(w, forge);
    n != 0.0 && n >= max_failures
}

fn number(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

fn null_or(s: &str) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        Value::str(s)
    }
}

fn truthy(v: &Value, k: &str) -> bool {
    v.get(k).is_some_and(Value::truthy)
}

fn items(v: &Value, k: &str) -> Vec<Value> {
    match v.get(k) {
        Some(Value::Arr(a)) => a.clone(),
        _ => Vec::new(),
    }
}

fn line_of<'a>(out: &'a [String], key: &str) -> Option<&'a String> {
    out.iter().find(|x| {
        ["started ", "waiting ", "refused "].iter().any(|v| {
            x.strip_prefix(v)
                .and_then(|r| r.strip_prefix(key))
                .is_some_and(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
        })
    })
}

fn after_keys(after: &str) -> Vec<&str> {
    after
        .split(|c: char| c.is_whitespace() || c == ',')
        .collect()
}

pub fn red_row(
    rows: &[Value],
    sha: Option<&str>,
    closed: impl Fn(&Value) -> bool,
) -> Option<Value> {
    let last = rows
        .last()
        .filter(|r| sha.is_none_or(|s| r.get("sha").and_then(Value::as_str) == Some(s)))?;
    if !truthy(last, "red") || closed(last) {
        return None;
    }
    Some(last.clone())
}

pub fn green_row(rows: &[Value], sha: Option<&str>) -> bool {
    rows.last()
        .filter(|r| sha.is_none_or(|s| r.get("sha").and_then(Value::as_str) == Some(s)))
        .is_some_and(|r| r.get("red") == Some(&Value::Bool(false)))
}

pub fn upto_sha<'a>(rows: &'a [Value], sha: Option<&str>) -> &'a [Value] {
    let Some(sha) = sha else { return rows };
    let at = rows
        .iter()
        .rposition(|r| r.get("sha").and_then(Value::as_str) == Some(sha));
    at.map_or(&rows[..0], |i| &rows[..=i])
}

pub fn unjudged(rows: &[Value], sha: Option<&str>) -> Option<Value> {
    let sha = sha?;
    (!rows.is_empty() && upto_sha(rows, Some(sha)).is_empty()).then(|| {
        Value::Obj(vec![
            ("sha".into(), Value::str(sha)),
            ("unjudged".into(), Value::Bool(true)),
        ])
    })
}

pub fn judging_sha<'a>(
    rows: &'a [Value],
    sha: Option<&'a str>,
    records: &[String],
    changed: impl FnOnce(&str, &str) -> Option<Vec<String>>,
) -> Option<&'a str> {
    let (Some(b), Some(last)) = (sha, rows.last()) else {
        return sha;
    };
    let Some(a) = last.get("sha").and_then(Value::as_str) else {
        return sha;
    };
    if records.is_empty() || !upto_sha(rows, sha).is_empty() {
        return sha;
    }
    match changed(a, b) {
        Some(paths) if !paths.is_empty() && paths.iter().all(|p| record_path(p, records)) => {
            Some(a)
        }
        _ => sha,
    }
}

pub fn record_path(path: &str, globs: &[String]) -> bool {
    fn glob(g: &[u8], p: &[u8]) -> bool {
        match g {
            [] => p.is_empty(),
            [b'*', b'*', rest @ ..] => (0..=p.len()).any(|i| glob(rest, &p[i..])),
            [b'*', rest @ ..] => (0..=p.len())
                .take_while(|&i| i == 0 || p[i - 1] != b'/')
                .any(|i| glob(rest, &p[i..])),
            [b'?', rest @ ..] => matches!(p, [c, tail @ ..] if *c != b'/' && glob(rest, tail)),
            [c, rest @ ..] => matches!(p, [d, tail @ ..] if c == d && glob(rest, tail)),
        }
    }
    globs.iter().any(|g| glob(g.as_bytes(), path.as_bytes()))
}

pub fn fix_closed(status: &str) -> bool {
    FIX_CLOSED.contains(&status)
}

impl<S: Store, C: Clock> Engine<S, C> {
    fn save(&self, path: &str, data: &Value) -> io::Result<()> {
        self.store.write(path, dumps(data, Some(1)).as_bytes())
    }

    fn put(&self, p: &str, key: &str, data: Value, expect: &[(&str, Want)]) -> io::Result<bool> {
        match fence::put(
            &self.store,
            &format!("{p}/workers/{key}.json"),
            data,
            expect,
        ) {
            Ok(_) => Ok(true),
            Err(FenceError::Io(e)) => Err(e),
            Err(FenceError::Refused(why)) => {
                eprintln!("squad: {p}/{key}: transition refused: {why}");
                Ok(false)
            }
        }
    }

    fn open_batch(&self, p: &str) -> io::Result<Option<Value>> {
        Ok(self
            .batches(p)?
            .into_iter()
            .rev()
            .find(|b| !truthy(b, "finished")))
    }

    fn new_batch(&self, p: &str) -> io::Result<Value> {
        let top = self
            .batches(p)?
            .iter()
            .filter_map(|b| b.get("id").and_then(Value::as_f64))
            .fold(0.0, f64::max) as i64;
        Ok(Value::Obj(vec![
            ("id".into(), Value::int(top + 1)),
            ("started".into(), Value::str(&iso(self.clock.now()))),
            ("keys".into(), Value::Arr(Vec::new())),
            ("finished".into(), Value::Null),
            ("report".into(), Value::Null),
        ]))
    }

    fn save_batch(&self, p: &str, b: &Value) -> io::Result<()> {
        let id = py_str(b.get("id").unwrap_or(&Value::Null));
        self.save(&format!("{p}/batches/{id}.json"), b)
    }

    fn join_batch(b: &mut Value, keys: &[String]) {
        let mut have = match b.get("keys") {
            Some(Value::Arr(a)) => a.clone(),
            _ => Vec::new(),
        };
        for k in keys {
            if !have.iter().any(|x| x.as_str() == Some(k)) {
                have.push(Value::str(k));
            }
        }
        b.set("keys", Value::Arr(have));
    }

    fn batch_keys(b: &Value) -> Vec<String> {
        match b.get("keys") {
            Some(Value::Arr(a)) => a.iter().map(py_str).collect(),
            _ => Vec::new(),
        }
    }

    fn end_batch(&self, p: &str, b: &mut Value) -> io::Result<Vec<String>> {
        let ws: Vec<Value> = Self::batch_keys(b)
            .iter()
            .map(|k| self.record(p, k))
            .collect();
        let busy = ws.iter().any(|w| {
            let s = text(w, "status");
            s == "running"
                || s == "queued" && !matches!(text(w, "hold"), "after" | "week")
                || s == "waits_owner" && truthy(w, "waits_main")
        });
        if truthy(b, "finished") || busy {
            return Ok(Vec::new());
        }
        let now = self.clock.now();
        b.set("finished", Value::str(&iso(now)));
        self.save_batch(p, b)?;
        let mut counts: Vec<(String, usize)> = Vec::new();
        for w in &ws {
            let s = py_str(w.get("status").unwrap_or(&Value::Null));
            match counts.iter_mut().find(|(have, _)| *have == s) {
                Some(slot) => slot.1 += 1,
                None => counts.push((s, 1)),
            }
        }
        counts.sort();
        let parts: Vec<String> = counts.iter().map(|(s, n)| format!("{n} {s}")).collect();
        let summary = format!("{} cards: {}", ws.len(), parts.join(", "));
        let id = py_str(b.get("id").unwrap_or(&Value::Null));
        let (mut lines, mut push) = (Vec::new(), Vec::new());
        for w in &ws {
            let key = text(w, "key");
            let label = crate::result::label_of(w, &self.events(p, key)).unwrap_or_default();
            match wake::class(w, &label) {
                (Class::Owner, why) => push.push(Value::Obj(vec![
                    ("key".into(), Value::str(&wake::push_key(p, w, &label))),
                    (
                        "text".into(),
                        Value::str(&wake::push_text(p, key, Class::Owner, &why)),
                    ),
                ])),
                (Class::Lead, why) => lines.push(wake::wake_line(w, &label, &why)),
                (Class::Routine, _) => {}
            }
        }
        let unrun = self.unrun(p);
        let all = self.workers(p)?;
        let statuses: Vec<&str> = all.iter().map(|w| text(w, "status")).collect();
        if wake::next_card(&statuses, &unrun) {
            lines.push(format!(
                "- cards/: status none, outcome_label none, run none, reason: no card is queued or \
                 running and these cards have no worker record: {}",
                unrun.join(", ")
            ));
        }
        let file = format!("{}-batch-{id}.md", self.clock.stamp(now));
        if !lines.is_empty() {
            let note = wake::wake_text(p, &id, &summary, &lines, &file);
            self.store
                .write(&format!("{p}/inbox/{file}"), note.as_bytes())?;
        }
        if !lines.is_empty() || !push.is_empty() {
            self.locked(&format!("{p}/wake.json"), |s| {
                if !lines.is_empty() {
                    let mut files = items(s, "files");
                    files.push(Value::Obj(vec![
                        ("file".into(), Value::str(&file)),
                        ("starts".into(), Value::Arr(Vec::new())),
                        ("written".into(), Value::Num(py_float(now))),
                    ]));
                    s.set("files", Value::Arr(files));
                }
                let mut have = items(s, "push");
                have.extend(push);
                s.set("push", Value::Arr(have));
                Ok(())
            })?;
        }
        Ok(vec![if lines.is_empty() {
            format!("batch {id} finished; nothing waits on the lead")
        } else {
            format!("batch {id} finished; the lead has a wake in inbox/")
        }])
    }

    fn unrun(&self, p: &str) -> Vec<String> {
        let mut keys: Vec<String> = self
            .store
            .list(&format!("{p}/cards"))
            .unwrap_or_default()
            .iter()
            .filter_map(|f| f.strip_suffix(".md"))
            .filter(|k| slug(k, 81) && !self.exists(&format!("{p}/workers/{k}.json")))
            .map(String::from)
            .collect();
        keys.sort();
        keys
    }

    fn consumed(&self, p: &str) -> Vec<String> {
        self.text_of(&format!("{p}/inbox/.consumed"))
            .split_whitespace()
            .map(String::from)
            .collect()
    }

    pub fn consume(&self, p: &str, file: &str) -> io::Result<String> {
        let named = !file.is_empty() && !file.contains('/') && !file.starts_with('.');
        if !named || !self.exists(&format!("{p}/inbox/{file}")) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no inbox/{file}; usage: squad inbox {p} --consume <file>"),
            ));
        }
        if !self.consumed(p).iter().any(|f| f == file) {
            let line = format!("{file}\n");
            self.store
                .append(&format!("{p}/inbox/.consumed"), &mut |_| {
                    line.clone().into_bytes()
                })?;
        }
        Ok(format!("consumed {file}"))
    }

    fn wake_waits(&self, p: &str) -> bool {
        let s = fence::read(&self.store, &format!("{p}/wake.json"));
        let consumed = self.consumed(p);
        items(&s, "files")
            .iter()
            .any(|f| !truthy(f, "gave_up") && !consumed.iter().any(|c| c == text(f, "file")))
    }

    fn progress_pushes(&self, p: &str) -> Vec<(String, String)> {
        let now = self.clock.now();
        let mut out = Vec::new();
        for w in self.workers(p).unwrap_or_default() {
            let finished = iso_epoch(text(&w, "finished"));
            if finished <= 0.0 || now - finished > wake::PROGRESS_SEC {
                continue;
            }
            let key = text(&w, "key");
            let label = crate::result::label_of(&w, &self.events(p, key)).unwrap_or_default();
            let what = match wake::class(&w, &label) {
                (Class::Lead, why) => format!("{}: {why}", text(&w, "status")),
                (Class::Routine, _) if text(&w, "status") == "done" => {
                    format!("done {}", text(&w, "mr_url"))
                }
                _ => continue,
            };
            out.push((
                wake::push_key(p, &w, &label),
                wake::progress_text(p, key, &what),
            ));
        }
        out
    }

    fn wake_pass(&self, p: &str, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let wf = format!("{p}/wake.json");
        let cfg = ops.wake();
        let mut out = Vec::new();
        let mut push: Vec<(String, String)> = Vec::new();
        if self.exists(&wf) {
            let now = self.clock.now();
            let consumed = self.consumed(p);
            self.locked(&wf, |s| {
                let mut give = Vec::new();
                let mut files = items(s, "files");
                files.retain(|f| !consumed.iter().any(|c| c == text(f, "file")));
                let (mut due, mut named) = (Vec::new(), Vec::new());
                for f in files.iter_mut().filter(|f| !truthy(f, "gave_up")) {
                    let file = text(f, "file").to_string();
                    let starts = items(f, "starts");
                    let last = starts.last().and_then(Value::as_f64);
                    let waited = last.is_some_and(|t| now - t >= wake::RETRY_SEC);
                    let written = f.get("written").and_then(Value::as_f64).unwrap_or(now);
                    let said = match starts.len() {
                        0 if now - written >= 2.0 * wake::RETRY_SEC => {
                            format!("{p}: coordinator did not start for {file} in 30 minutes; squad needs-you")
                        }
                        n if n > 1 && waited => {
                            format!("{p}: coordinator did not consume {file} twice; squad needs-you")
                        }
                        0 | 1 => {
                            if starts.is_empty() || waited {
                                due.push(file.clone());
                            }
                            named.push(file);
                            continue;
                        }
                        _ => {
                            named.push(file);
                            continue;
                        }
                    };
                    f.set("gave_up", Value::Bool(true));
                    give.push(Value::Obj(vec![
                        ("key".into(), Value::str(&format!("{p}/coordinator/{file}"))),
                        ("text".into(), Value::Str(said)),
                    ]));
                }
                let mut pending = items(s, "push");
                pending.extend(give);
                for x in &pending {
                    push.push((text(x, "key").into(), text(x, "text").into()));
                }
                s.set("push", Value::Arr(pending));
                if !due.is_empty() {
                    match self.start_coordinator(p, &named, &cfg, ops) {
                        Ok(line) => {
                            for f in files.iter_mut().filter(|f| due.iter().any(|d| d == text(f, "file"))) {
                                let mut starts = items(f, "starts");
                                starts.push(Value::Num(py_float(now)));
                                f.set("starts", Value::Arr(starts));
                            }
                            out.push(line);
                        }
                        Err(line) => out.push(line),
                    }
                }
                s.set("files", Value::Arr(files));
                Ok(())
            })?;
        }
        push.extend(self.progress_pushes(p));
        let settled = self.notify(&push, &cfg, ops, &mut out)?;
        if !settled.is_empty() {
            self.locked(&wf, |s| {
                let mut left = items(s, "push");
                left.retain(|x| !settled.iter().any(|k| k == text(x, "key")));
                s.set("push", Value::Arr(left));
                Ok(())
            })?;
        }
        Ok(out)
    }

    pub fn reap_stale_coordinator_lock(&self, ops: &dyn Ops) -> io::Result<bool> {
        let lf = "coordinator.lock";
        if self.store.read(lf).is_err() {
            return Ok(false);
        }
        let _guard = self.store.lock(lf)?;
        let holder = fence::read(&self.store, lf);
        if !holder.truthy() {
            return Ok(false);
        }
        let alive = pid_of(holder.get("pid")).is_some_and(|n| ops.alive(n));
        if alive {
            return Ok(false);
        }
        let _ = self.store.take(lf)?;
        Ok(true)
    }

    fn start_coordinator(
        &self,
        p: &str,
        files: &[String],
        cfg: &crate::config::Wake,
        ops: &dyn Ops,
    ) -> Result<String, String> {
        let lf = "coordinator.lock";
        let _guard = self
            .store
            .lock(lf)
            .map_err(|e| format!("coordinator: {e}"))?;
        let holder = fence::read(&self.store, lf);
        if let Some(pid) = pid_of(holder.get("pid")).filter(|n| ops.alive(*n)) {
            return Err(format!(
                "coordinator: one runs for {} (pid {pid}); {p} waits for the next pass",
                text(&holder, "project")
            ));
        }
        if holder.truthy() {
            let _ = self.store.take(lf);
        }
        let pid = ops
            .coordinator(p, &cfg.coordinator, &wake::prompt(p, files))
            .map_err(|e| format!("coordinator: {p}: no start: {e}"))?;
        let row = Value::Obj(vec![
            ("pid".into(), Value::int(pid)),
            ("project".into(), Value::str(p)),
            ("started".into(), Value::str(&iso(self.clock.now()))),
            (
                "files".into(),
                Value::Arr(files.iter().map(|f| Value::str(f)).collect()),
            ),
        ]);
        self.save(lf, &row)
            .map_err(|e| format!("coordinator: {e}"))?;
        Ok(format!(
            "coordinator started for {p} (pid {pid}): {}",
            files.join(", ")
        ))
    }

    fn notify(
        &self,
        push: &[(String, String)],
        cfg: &crate::config::Wake,
        ops: &dyn Ops,
        out: &mut Vec<String>,
    ) -> io::Result<Vec<String>> {
        if cfg.notify.is_empty() {
            if !push.is_empty() {
                eprintln!(
                    "squad: {} owner push(es) wait: machine.yaml sets no spec.notify.command",
                    push.len()
                );
            }
            return Ok(Vec::new());
        }
        let nf = "notify.jsonl";
        let _guard = self.store.lock(nf)?;
        let mut rows = crate::journal::jsonl_lines(&self.store.read(nf).unwrap_or_default());
        let now = self.clock.now();
        let mut settled = Vec::new();
        let add = |rows: &mut Vec<Value>, kind: &str, key: &str, said: &str| {
            let row = Value::Obj(vec![
                ("ts".into(), Value::str(&iso(now))),
                ("kind".into(), Value::str(kind)),
                ("key".into(), Value::str(key)),
                ("text".into(), Value::str(said)),
            ]);
            let line = format!("{}\n", dumps(&row, None));
            rows.push(row);
            self.store.append(nf, &mut |_| line.clone().into_bytes())
        };
        for (key, said) in push {
            match wake::gate(&rows, key, now, cfg.max_per_hour) {
                Gate::Seen => settled.push(key.clone()),
                Gate::Hold => {
                    add(&mut rows, "held", key, said)?;
                    settled.push(key.clone());
                }
                Gate::Send => match ops.push(&cfg.notify, said) {
                    Ok(()) => {
                        add(&mut rows, "push", key, said)?;
                        settled.push(key.clone());
                        out.push(format!("pushed: {said}"));
                    }
                    Err(e) => eprintln!("squad: push: {e}"),
                },
            }
        }
        if let Some(n) = wake::more(&rows, now, cfg.max_per_hour) {
            let said = format!("{n} more wait: squad needs-you");
            match ops.push(&cfg.notify, &said) {
                Ok(()) => {
                    add(&mut rows, "more", "", &said)?;
                    out.push(format!("pushed: {said}"));
                }
                Err(e) => eprintln!("squad: push: {e}"),
            }
        }
        Ok(settled)
    }

    pub fn run(
        &self,
        p: &str,
        keys: &[String],
        host: &Host,
        ops: &dyn Ops,
    ) -> io::Result<Vec<String>> {
        if !self.project_initialized(p) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("project {p} is not initialized (no {p}/SQUAD.md or {p}/squad.yaml)"),
            ));
        }
        let run = self.store.lock(&format!("{p}/run"))?;
        let mut out = self.start_cards(p, keys, host, ops)?;
        for k in keys {
            if let Some(line) = line_of(&out, k).cloned() {
                if self.carded(p, k) {
                    self.journal_event(p, k, "run", &ops.actor(), Value::Str(line), vec![])?;
                }
            }
        }
        let all = out.join("\n");
        let joined: Vec<String> = keys
            .iter()
            .filter(|k| {
                matches!(text(&self.record(p, k), "status"), "running" | "queued")
                    || all.contains(&format!("refused {k}: bin/drain did not start"))
            })
            .cloned()
            .collect();
        let mut open = false;
        if !joined.is_empty() {
            let mut b = match self.open_batch(p)? {
                Some(b) => b,
                None => self.new_batch(p)?,
            };
            Self::join_batch(&mut b, &joined);
            self.save_batch(p, &b)?;
            out.extend(self.end_batch(p, &mut b)?);
            open = !truthy(&b, "finished");
        }
        drop(run);
        if open {
            if let Some(w) = ops.watcher(p) {
                out.push(format!("watcher {w}"));
            }
        }
        Ok(out)
    }

    pub(crate) fn holder(&self, p: &str, key: &str, ops: &dyn Ops) -> io::Result<Option<Value>> {
        let f = format!("{p}/locks/{key}");
        if !self.exists(&f) {
            return Ok(None);
        }
        let h = fence::read(&self.store, &f);
        if truthy(&h, "pid") && !pid_of(h.get("pid")).is_some_and(|n| ops.alive(n)) {
            self.store.take(&f)?;
            return Ok(None);
        }
        Ok(Some(h))
    }

    fn running_records(&self) -> io::Result<Vec<(String, Value)>> {
        let mut out = Vec::new();
        for q in self.store.list("")? {
            for f in self.store.list(&format!("{q}/workers"))? {
                if let Some(k) = f.strip_suffix(".json") {
                    let w = self.record(&q, k);
                    if text(&w, "status") == "running" {
                        out.push((q.clone(), w));
                    }
                }
            }
        }
        Ok(out)
    }

    fn start_cards(
        &self,
        p: &str,
        keys: &[String],
        host: &Host,
        ops: &dyn Ops,
    ) -> io::Result<Vec<String>> {
        let _slots = self.store.lock("slots")?;
        let lim = self.config_or_default(p).limits;
        let records = match self.applied(p) {
            Ok(Some((text, _))) => config::records(self.yaml, &text).unwrap_or(Some(Vec::new())),
            _ => None,
        };
        let mut allowed = lead_repos(&self.text_of(&format!("{p}/SQUAD.md")));
        if self.pipeline(p).is_builtin() {
            allowed.extend(self.config_or_default(p).repos);
        }
        let cap = project_cap(self, p);
        let mcap = host
            .machine
            .workers_max
            .map_or(MACHINE_CAP.0, |(n, _)| n.into());
        let mut busy = self
            .workers(p)?
            .iter()
            .filter(|w| text(w, "status") == "running")
            .count() as i64;
        type Claim = (String, String, String, Vec<(String, String)>);
        let mut claimed: Vec<Claim> = self
            .running_records()?
            .into_iter()
            .map(|(q, w)| {
                let k = text(&w, "key").to_string();
                let touches = self
                    .card(&q, &k)
                    .and_then(|c| c.get("touches").map(String::from));
                (
                    q,
                    text(&w, "repo").to_string(),
                    k,
                    scope(&touches.unwrap_or_default()),
                )
            })
            .collect();
        let week = lim.starts_per_week as i64;
        let mut started_week = if week > 0 {
            self.started_since(p, self.clock.now() - WEEK_SECONDS)?
        } else {
            Vec::new()
        };
        let mut out = Vec::new();
        for key in keys {
            let rel = ops.shown(&format!("{p}/cards/{key}.md"));
            let card_text = slug(key, 200)
                .then(|| self.store.read(&format!("{p}/cards/{key}.md")).ok())
                .flatten()
                .map(|b| String::from_utf8_lossy(&b).into_owned());
            let repo = card_text.as_deref().and_then(|t| {
                t.split('\n').find_map(|l| {
                    let v = l.strip_prefix("repo:")?.trim_start_matches([' ', '\t']);
                    let word: String = v.chars().take_while(|c| !c.is_whitespace()).collect();
                    (!word.is_empty()).then_some(word)
                })
            });
            let meta = self.card(p, key);
            let m = |k: &str| {
                meta.as_ref()
                    .and_then(|c| c.get(k))
                    .unwrap_or("")
                    .to_string()
            };
            let mut restarts = fence::read(&self.store, &format!("{p}/restarts.json"));
            let old = self.record(p, key);
            let status = text(&old, "status").to_string();
            let unstarted =
                status == "failed" && text(&old, "reason").starts_with("bin/drain did not start");
            let field = |k: &str| old.get(k).cloned().unwrap_or(Value::Null);
            let from_queue = status == "queued" || unstarted;
            let prior = field(if from_queue { "prior_status" } else { "status" });
            let prior_why = field(if from_queue { "prior_reason" } else { "reason" });
            let mut as_prior = old.clone();
            as_prior.set("status", prior.clone());
            let cut = prior.as_str() == Some("interrupted")
                || prior.as_str() == Some("failed") && self.ended_early(p, &as_prior, host);
            let n = restarts.get(key).and_then(Value::as_f64).unwrap_or(0.0) as i64;
            let reasons = match restarts.get("_why").and_then(|w| w.get(key)) {
                Some(Value::Arr(a)) => a.clone(),
                _ => Vec::new(),
            };
            let restart_max = lim.restart_max as i64;
            let (again, over) = (cut && n < restart_max, cut && n >= restart_max);
            let mine = scope(&m("touches"));
            let hit = claimed.iter().find_map(|(q, r, k, s)| {
                (Some(r) == repo.as_ref() && (q.as_str(), k.as_str()) != (p, key.as_str()))
                    .then(|| {
                        overlap(&mine, s).map(|(x, y)| (k.clone(), x.to_string(), y.to_string()))
                    })
                    .flatten()
            });
            let (after, base) = (m("after"), m("base"));
            let refuse =
                |out: &mut Vec<String>, why: String| out.push(format!("refused {key}: {why}"));
            let Some(repo) = repo else {
                refuse(&mut out, format!("no {rel} with a repo: line"));
                continue;
            };
            if !allowed.contains(&repo) {
                let names = if allowed.is_empty() {
                    "none".to_string()
                } else {
                    allowed.join(", ")
                };
                refuse(
                    &mut out,
                    format!("{repo} is not in SQUAD.md repos: ({names})"),
                );
                continue;
            }
            if m("title").is_empty() {
                let why = format!(
                    "no title: line in {rel}; add one sentence in the owner's language that says what the card does"
                );
                refuse(&mut out, why);
                continue;
            }
            if text(&self.record(p, key), "status") == "running" {
                refuse(&mut out, format!("a worker runs it; bin/squad status {p}"));
                continue;
            }
            if let Some(h) = self.holder(p, key, ops)? {
                let who = if truthy(&h, "rework") {
                    "a rework round holds"
                } else {
                    "a worker still holds"
                };
                refuse(
                    &mut out,
                    format!("{who} its lock (locks/{key}); run it again once the round ends"),
                );
                continue;
            }
            if FINAL.contains(&status.as_str()) {
                refuse(
                    &mut out,
                    format!("it is {status}, a final state; a new card asks for more work"),
                );
                continue;
            }
            let now = self.clock.now();
            if over && ops.agent() {
                let why = crate::result::cap_reason(&old, &self.in_runs(p, host.forge), n + 1);
                let was: Vec<String> = reasons
                    .iter()
                    .chain(old.get("reason"))
                    .filter(|r| r.truthy())
                    .map(py_str)
                    .collect();
                let mut data = old.clone();
                data.set("status", Value::str("needs_owner"));
                data.set("hold", Value::Null);
                data.set("finished", Value::str(&iso(now)));
                data.set(
                    "reason",
                    Value::Str(format!("{why} (was: {})", was.join("; "))),
                );
                self.put(p, key, data, &attempt_of(&old))?;
                refuse(
                    &mut out,
                    format!("{why}, whose bin/squad run {p} {key} starts it again"),
                );
                continue;
            }
            if (status == "needs_owner"
                || spent(&old, lim.max_failures, &self.in_runs(p, host.forge)) && !again)
                && ops.agent()
            {
                if status != "needs_owner" {
                    let was = py_str(old.get("reason").unwrap_or(&Value::Null));
                    let mut data = old.clone();
                    data.set("status", Value::str("needs_owner"));
                    data.set("hold", Value::Null);
                    data.set("finished", Value::str(&iso(now)));
                    let why =
                        format!("3 failed attempts in a row; it goes to the owner (was: {was})");
                    data.set("reason", Value::Str(why));
                    self.put(p, key, data, &attempt_of(&old))?;
                }
                let why = format!(
                    "3 failed attempts in a row; it goes to the owner, whose bin/squad run {p} {key} starts it again"
                );
                refuse(&mut out, why);
                continue;
            }
            if after_keys(&after).iter().any(|k| names_itself(p, key, k)) {
                refuse(&mut out, "its after: names the card itself".into());
                continue;
            }
            let waits: Vec<&str> = after_keys(&after)
                .into_iter()
                .filter(|k| !k.is_empty() && !self.merged(p, k, host))
                .collect();
            let red = if !waits.is_empty() || key.starts_with(&format!("fix-main-{repo}-")) {
                None
            } else {
                ops.main_red_in(&repo, records.as_deref())
            };
            let drift = if waits.is_empty() && red.is_none() && hit.is_none() && !base.is_empty() {
                Some(ops.drift(&repo, &base, &mine))
            } else {
                None
            };
            let until = text(&old, "until").to_string();
            let held: Option<(&str, String)> = if let Some(k) = waits.first() {
                let why = self
                    .after_record(p, k)
                    .map_or_else(|why| why, |w| unmerged(k, text(&w, "status")));
                Some(("after", format!("{why}; run it again once it merges")))
            } else if let Some(why) = red
                .as_ref()
                .and_then(|r| r.get("unknown"))
                .and_then(Value::as_str)
            {
                Some((
                    "main",
                    format!("main unknown: {why}; it starts once origin/main fetches and has a green row"),
                ))
            } else if let Some(red) = red {
                let sha7: String = py_str(red.get("sha").unwrap_or(&Value::Null))
                    .chars()
                    .take(7)
                    .collect();
                if truthy(&red, "unjudged") {
                    Some((
                        "main",
                        format!("main {sha7} not judged yet; it starts after a green row for it"),
                    ))
                } else {
                    let fix = match red.get("card").filter(|c| c.truthy()) {
                        Some(c) => py_str(c),
                        None => format!("fix-main-{repo}-{sha7}"),
                    };
                    Some(("main", format!("main red at {sha7}; {fix} first")))
                }
            } else if let Some((k, x, y)) = hit {
                let why = format!("touches: {x} overlaps {y} of {k} in {repo}; run it again when {k} leaves running");
                Some(("touches", why))
            } else if let Some(Err(why)) = drift {
                refuse(&mut out, why);
                continue;
            } else if let Some(Ok(Some(why))) = drift {
                Some(("drift", why))
            } else if text(&old, "hold") == "limit" && status == "queued" && iso_epoch(&until) > now
            {
                Some((
                    "limit",
                    format!("the usage limit holds it until {until}; the watcher starts it then"),
                ))
            } else if let Some(n) = over_week(&started_week, key, &m("kind"), week) {
                Some((
                    "week",
                    format!("{n} of {week} card runs started in the last 7 days; the watcher starts it when the week allows"),
                ))
            } else if busy >= cap {
                Some((
                    "slots",
                    format!("{cap} workers run; run it again when one finishes"),
                ))
            } else if claimed.len() as i64 >= mcap {
                let why = format!(
                    "the machine runs {} of {mcap} workers; run it again when one finishes",
                    claimed.len()
                );
                Some(("machine", why))
            } else {
                None
            };
            let card_path = host.launch.card(p, key);
            if let Some((hold, why)) = held {
                out.push(format!("waiting {key}: {why}"));
                let mut keep = if again {
                    old.clone()
                } else {
                    only(&old, &["dispatch", "attempt", "failures", "retry_of"])
                };
                if !again
                    && (spent(&old, lim.max_failures, &self.in_runs(p, host.forge))
                        || status == "needs_owner")
                {
                    keep.set("failures", Value::int(0));
                }
                let mut data = without(&keep, &["finished"]);
                for (k, v) in [
                    ("key", Value::str(key)),
                    ("repo", Value::str(&repo)),
                    ("card", Value::str(&card_path)),
                    ("status", Value::str("queued")),
                    ("prior_status", prior.clone()),
                    ("prior_reason", prior_why.clone()),
                    ("hold", Value::str(hold)),
                    ("reason", Value::str(&why)),
                ] {
                    data.set(k, v);
                }
                if hold == "limit" {
                    data.set("until", field("until"));
                }
                data.set(
                    "title",
                    null_or(&first_line(card_text.as_deref().unwrap_or(""), 100)),
                );
                let queued_at = if status == "queued" {
                    field("queued_at")
                } else {
                    Value::str(&iso(now))
                };
                data.set("queued_at", queued_at);
                self.put(p, key, data, &[])?;
                continue;
            }
            let session = text(&old, "session").to_string();
            let resume = again && !session.is_empty() && ops.transcript(&session);
            self.store.take(&format!("{p}/leases/{key}.json"))?;
            let old = self.record(p, key);
            let dispatch = format!(
                "{:012x}",
                RandomState::new().hash_one((p, key, now.to_bits(), ops.pid())) & 0xffff_ffff_ffff
            );
            let attempt = old.get("attempt").and_then(Value::as_f64).unwrap_or(0.0) as i64 + 1;
            let mut data = without(
                &old,
                &["hold", "reason", "finished", "sim", "sim_udid", "task_id"],
            );
            for (k, v) in [
                ("key", Value::str(key)),
                ("repo", Value::str(&repo)),
                ("card", Value::str(&card_path)),
                ("status", Value::str("running")),
                ("pid", Value::Null),
                ("reserved", Value::str(&iso(now))),
                ("dispatch", Value::str(&dispatch)),
                ("attempt", Value::int(attempt)),
                (
                    "retry_of",
                    old.get("dispatch").cloned().unwrap_or(Value::Null),
                ),
                ("prior_status", prior.clone()),
                ("prior_reason", prior_why.clone()),
            ] {
                data.set(k, v);
            }
            if !again
                && (spent(&old, lim.max_failures, &self.in_runs(p, host.forge))
                    || text(&old, "status") == "needs_owner")
            {
                data.set("failures", Value::int(0));
            }
            if !self.put(p, key, data, &attempt_of(&old))? {
                refuse(
                    &mut out,
                    format!("its record moved on since it was read (bin/squad status {p})"),
                );
                continue;
            }
            if !again {
                restarts = without(&restarts, &[key]);
                if let Some(w) = restarts.get("_why").cloned() {
                    restarts.set("_why", without(&w, &[key]));
                }
                self.save(&format!("{p}/restarts.json"), &restarts)?;
            }
            // ponytail: no simulator clone per worker; an iOS worker uses the shared simulator.
            let cfg = self.config_or_default(p);
            let mut argv = self.pipeline(p).worker;
            if resume {
                argv.extend(
                    cfg.worker_resume
                        .iter()
                        .map(|a| a.replace("{session}", &session)),
                );
            }
            let mut env = vec![
                ("SQUAD_PROJECT".to_string(), p.to_string()),
                ("SQUAD_DISPATCH".to_string(), dispatch.clone()),
                ("SQUAD_ATTEMPT".to_string(), attempt.to_string()),
            ];
            env.extend(self.lease_hook_env(p, key));
            let model = fence::read(&self.store, &format!("{p}/model.json"));
            for k in ["model", "effort", "runner"] {
                if let Some(v) = model
                    .get(k)
                    .and_then(Value::as_str)
                    .filter(|v| !v.is_empty())
                {
                    env.push((format!("SQUAD_{}", k.to_uppercase()), v.to_string()));
                }
            }
            let mine_only = [("dispatch", Want::Is(Value::str(&dispatch)))];
            let started = if argv.is_empty() {
                Err(format!(
                    "no worker command; set spec.worker.command in {p}/squad.yaml, then run squad apply {p}"
                ))
            } else {
                host.launch.start(p, key, &argv, &env)
            };
            let pid = match started {
                Ok(pid) => pid,
                Err(e) => {
                    let mut back = self.record(p, key);
                    back.set("status", Value::str("failed"));
                    back.set(
                        "reason",
                        Value::Str(format!("bin/drain did not start: {e}")),
                    );
                    back.set("finished", Value::str(&iso(now)));
                    self.put(p, key, back, &mine_only)?;
                    refuse(&mut out, format!("bin/drain did not start ({e})"));
                    continue;
                }
            };
            if again {
                let mut why = restarts
                    .get("_why")
                    .cloned()
                    .filter(|w| matches!(w, Value::Obj(_)))
                    .unwrap_or_else(obj);
                let mut list = reasons.clone();
                list.push(match text(&old, "reason") {
                    "" => Value::str("no reason kept"),
                    r => Value::str(r),
                });
                why.set(key, Value::Arr(list));
                restarts.set(key, Value::int(n + 1));
                restarts.set("_why", why);
                self.save(&format!("{p}/restarts.json"), &restarts)?;
            }
            let mut cur = self.record(p, key);
            if cur.get("pid").is_none_or(|v| *v == Value::Null) {
                cur.set("pid", Value::int(i64::from(pid)));
                self.put(p, key, cur, &mine_only)?;
            }
            busy += 1;
            if !started_week.contains(key) {
                started_week.push(key.clone());
            }
            claimed.push((p.to_string(), repo.clone(), key.clone(), mine));
            let cont = if resume {
                format!(", continuing session {session}")
            } else {
                String::new()
            };
            out.push(format!("started {key} ({repo}){cont}"));
        }
        Ok(out)
    }

    pub fn stop_workers(&self, p: &str, host: &Host) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for w in self.workers(p)? {
            if ["running", "queued"].contains(&text(&w, "status")) {
                self.stop_attempt(p, &w, "stopped", "the owner stopped squad", host)?;
                out.push(format!("stopped {}", text(&w, "key")));
            }
        }
        Ok(out)
    }

    fn stop_attempt(
        &self,
        p: &str,
        w: &Value,
        status: &str,
        reason: &str,
        host: &Host,
    ) -> io::Result<bool> {
        let key = text(w, "key").to_string();
        if text(w, "status") == "running" {
            let mut cur = self.record(p, &key);
            cur.set("status", Value::str("stopping"));
            let [d, a] = attempt_of(w);
            if !self.put(
                p,
                &key,
                cur,
                &[d, a, ("status", Want::Is(Value::str("running")))],
            )? {
                return Ok(false);
            }
        }
        if let Some(pid) = pid_of(w.get("pid")) {
            host.launch.kill(pid);
        }
        let lock = format!("{p}/locks/{key}");
        let held = fence::read(&self.store, &lock)
            .get("dispatch")
            .cloned()
            .unwrap_or(Value::Null);
        if held == Value::Null || Some(&held) == w.get("dispatch") {
            self.store.take(&lock)?;
        }
        let mut end = w.clone();
        if let Value::Obj(m) = self.record(p, &key) {
            for (k, v) in m {
                end.set(&k, v);
            }
        }
        end.set("status", Value::str(status));
        end.set("reason", Value::str(reason));
        end.set("finished", Value::str(&iso(self.clock.now())));
        self.put(p, &key, end, &attempt_of(w))
    }

    // ponytail: the fence has no `failed -> done` move, so this locks and compares itself; move it into the fence.
    fn close_done(
        &self,
        p: &str,
        key: &str,
        w: &Value,
        prior: Value,
        why: &str,
    ) -> io::Result<bool> {
        let path = format!("{p}/workers/{key}.json");
        let _lock = self.store.lock(&path)?;
        let mut cur = fence::read(&self.store, &path);
        if !cur.truthy() {
            cur = w.clone();
        }
        let null = Value::Null;
        let moved = ["status", "dispatch", "attempt"]
            .into_iter()
            .find(|k| !cur.get(k).unwrap_or(&null).py_eq(w.get(k).unwrap_or(&null)));
        if let Some(k) = moved {
            eprintln!("squad: {p}/{key}: not completed: the record's {k} changed meanwhile");
            return Ok(false);
        }
        for (k, v) in [
            ("status", Value::str("done")),
            ("hold", Value::Null),
            ("prior_reason", prior),
            ("reason", Value::str(why)),
            ("finished", Value::str(&iso(self.clock.now()))),
            ("failures", Value::int(0)),
        ] {
            cur.set(k, v);
        }
        self.save(&path, &cur)?;
        Ok(true)
    }

    fn back_to_queue(
        &self,
        p: &str,
        w: &Value,
        hold: &str,
        reason: &str,
        ops: &dyn Ops,
    ) -> io::Result<()> {
        let key = text(w, "key").to_string();
        let mut data = without(w, &["finished"]);
        for (k, v) in [
            ("status", Value::str("queued")),
            ("hold", Value::str(hold)),
            ("reason", Value::str(reason)),
            ("prior_status", Value::str("interrupted")),
            ("pid", Value::Null),
            ("queued_at", Value::str(&iso(self.clock.now()))),
        ] {
            data.set(k, v);
        }
        if !self.put(p, &key, data, &attempt_of(w))? {
            return Ok(());
        }
        self.rejoin(p, &key, ops)
    }

    fn rejoin(&self, p: &str, key: &str, ops: &dyn Ops) -> io::Result<()> {
        {
            let _run = self.store.lock(&format!("{p}/run"))?;
            let mut b = match self.open_batch(p)? {
                Some(b) => b,
                None => self.new_batch(p)?,
            };
            Self::join_batch(&mut b, &[key.to_string()]);
            self.save_batch(p, &b)?;
        }
        ops.watcher(p);
        Ok(())
    }

    pub fn reopen(&self, p: &str, key: &str, reason: &str, ops: &dyn Ops) -> Result<Value, Exit> {
        let reason = reason.trim();
        if !slug(p, 61) || !slug(key, 81) || reason.is_empty() {
            return Err(Exit(
                "usage: squad reopen <project> <key> --reason <why>".into(),
            ));
        }
        if !self.store.is_dir(p) {
            return Err(Exit(format!("squad: {p}: no such project")));
        }
        let w = self.record(p, key);
        if !w.truthy() {
            return Err(Exit(format!("squad: card {key} of {p} has no worker")));
        }
        if let Some(card) = self.card(p, key) {
            let res = card
                .get("resolution")
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if matches!(res.as_str(), "wontfix" | "rejected") {
                return Err(Exit(format!(
                    "squad: card {key} has resolution: {res} and cannot be reopened"
                )));
            }
        }
        let status = text(&w, "status");
        if status == "cancelled" {
            return Err(Exit(format!(
                "squad: card {key} is cancelled and cannot be reopened"
            )));
        }
        if status == "stopped" {
            let why = text(&w, "reason").to_ascii_lowercase();
            if why.contains("reject") || why.contains("wontfix") {
                return Err(Exit(format!(
                    "squad: card {key} was rejected by the owner and cannot be reopened"
                )));
            }
        }
        if status != "done" {
            return Err(Exit(format!(
                "squad: card {key} has status {status}; only done cards can be reopened"
            )));
        }
        let now_iso = iso(self.clock.now());
        let mut data = without(
            &w,
            &["finished", "mr_url", "hold", "until", "review_rounds"],
        );
        for (k, v) in [
            ("status", Value::str("queued")),
            ("prior_status", Value::str("done")),
            ("reason", Value::str(reason)),
            ("queued_at", Value::str(&now_iso)),
            ("pid", Value::Null),
        ] {
            data.set(k, v);
        }
        let updated = match fence::reopen(&self.store, &format!("{p}/workers/{key}.json"), data) {
            Ok(v) => v,
            Err(FenceError::Refused(why)) => {
                return Err(Exit(format!("squad: {p}/{key}: reopen refused: {why}")))
            }
            Err(FenceError::Io(e)) => return Err(Exit(format!("squad: {p}/{key}: reopen: {e}"))),
        };
        let who = ops.actor();
        let reopens = updated.get("reopens").cloned().unwrap_or(Value::int(1));
        self.journal_event(
            p,
            key,
            "reopened",
            &who,
            Value::str(reason),
            vec![("prior_status", Value::str("done")), ("reopens", reopens)],
        )?;
        let mut q = self.queue(p);
        let qf = format!("{p}/queue.json");
        let missing = self.store.read(&qf).is_err();
        let added = if !q.iter().any(|e| e.key == key) {
            let prio = self
                .card(p, key)
                .and_then(|c| c.get("priority").and_then(|s| s.parse::<i64>().ok()))
                .unwrap_or(0);
            q.push(crate::queue::Entry {
                project: p.into(),
                key: key.into(),
                priority: prio,
                queued_at: now_iso,
                kind: "reopened".into(),
                text: reason.into(),
                rank: None,
            });
            true
        } else {
            false
        };
        if added || missing {
            let entries: Vec<Value> = q.iter().map(crate::queue::Entry::value).collect();
            self.save(&qf, &Value::Arr(entries))?;
        }
        self.rejoin(p, key, ops)?;
        Ok(updated)
    }

    pub fn gc(&self, days: u64, apply: bool) -> io::Result<Value> {
        let cutoff = self.clock.now() - (days as f64) * 86_400.0;
        let mut total_archived: i64 = 0;
        let mut total_locks: i64 = 0;
        let mut projects_out = Vec::new();
        for p in self.store.list("")? {
            if p.starts_with('.') || !self.store.is_dir(&p) {
                continue;
            }
            let wdir = format!("{p}/workers");
            let files = self.store.list(&wdir).unwrap_or_default();
            let mut archived_keys: Vec<String> = Vec::new();
            let mut removed_locks: i64 = 0;
            for f in &files {
                let Some(key) = f.strip_suffix(".json") else {
                    continue;
                };
                let path = format!("{wdir}/{f}");
                let w = fence::read(&self.store, &path);
                let st = text(&w, "status");
                if !matches!(st, "done" | "cancelled" | "failed") {
                    continue;
                }
                let ts_str = ["finished", "updated", "started"]
                    .into_iter()
                    .map(|k| text(&w, k))
                    .find(|s| !s.is_empty())
                    .unwrap_or("");
                let ts = iso_epoch(ts_str);
                if ts <= 0.0 || ts >= cutoff {
                    continue;
                }
                archived_keys.push(key.to_string());
                if apply {
                    if let Ok(raw) = self.store.read(&path) {
                        self.store.write(&format!("{wdir}/.archive/{f}"), &raw)?;
                        let _ = self.store.take(&path)?;
                    }
                }
            }
            for f in &files {
                let Some(base) = f.strip_suffix(".lock") else {
                    continue;
                };
                let lock_path = format!("{wdir}/{f}");
                let bytes = match self.store.read(&lock_path) {
                    Ok(b) => b,
                    Err(_) => continue,
                };
                if !bytes.is_empty() {
                    continue;
                }
                let target_key = base.strip_suffix(".json").unwrap_or(base);
                let target_missing = !files.iter().any(|x| x == base)
                    || archived_keys.iter().any(|k| k == target_key);
                if target_missing {
                    removed_locks += 1;
                    if apply {
                        let _ = self.store.take(&lock_path)?;
                    }
                }
            }
            if apply && !archived_keys.is_empty() {
                let sf = format!("{p}/state.json");
                let mut state = fence::read(&self.store, &sf);
                if let Some(Value::Arr(rows)) = state.get("workers").cloned() {
                    let kept: Vec<Value> = rows
                        .into_iter()
                        .filter(|r| !archived_keys.iter().any(|k| k == text(r, "key")))
                        .collect();
                    state.set("workers", Value::Arr(kept));
                    self.store
                        .write(&sf, crate::json::dumps(&state, Some(1)).as_bytes())?;
                }
            }
            total_archived += archived_keys.len() as i64;
            total_locks += removed_locks;
            if !archived_keys.is_empty() || removed_locks > 0 {
                projects_out.push(Value::Obj(vec![
                    ("project".into(), Value::str(&p)),
                    ("archived".into(), Value::int(archived_keys.len() as i64)),
                    ("locks_removed".into(), Value::int(removed_locks)),
                ]));
            }
        }
        Ok(Value::Obj(vec![
            ("days".into(), Value::int(days as i64)),
            ("apply".into(), Value::Bool(apply)),
            ("archived".into(), Value::int(total_archived)),
            ("locks_removed".into(), Value::int(total_locks)),
            ("projects".into(), Value::Arr(projects_out)),
        ]))
    }

    pub fn end(
        &self,
        p: &str,
        key: &str,
        what: &str,
        reason: &str,
        host: &Host,
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        let who = ops.actor();
        let boss = [
            "owner".to_string(),
            format!("lead-{p}"),
            format!("coordinator-{p}"),
        ];
        if !OUTCOMES.contains(&what) {
            return Err(Exit(format!(
                "squad: the outcome is one of {}",
                OUTCOMES.join(", ")
            )));
        }
        if matches!(what, "fail" | "block") && reason.trim().is_empty() {
            return Err(Exit(format!("squad: {what} needs its reason")));
        }
        if what == "cancel" && !boss.contains(&who) {
            return Err(Exit(format!(
                "squad: card {key} is cancelled by the lead of {p} or the owner, not {who}"
            )));
        }
        let worker = who == format!("worker-{key}");
        if !boss.contains(&who) && !worker {
            return Err(Exit(format!(
                "squad: card {key} is ended by worker-{key}, the lead of {p} or the owner, not {who}"
            )));
        }
        let mut w = if slug(key, 81) {
            self.record(p, key)
        } else {
            obj()
        };
        if !w.truthy() && matches!(what, "cancel" | "complete") && boss.contains(&who) {
            if let Some(card) = slug(key, 81).then(|| self.card(p, key)).flatten() {
                let repo = card.get("repo").map_or(Value::Null, Value::str);
                w = Value::Obj(vec![("key".into(), Value::str(key)), ("repo".into(), repo)]);
            }
        }
        if !w.truthy() {
            return Err(Exit(format!("squad: card {key} of {p} has no worker")));
        }
        let status = text(&w, "status").to_string();
        let close = what == "complete" && boss.contains(&who);
        if (what == "cancel" || close) && FINAL.contains(&status.as_str()) {
            return Err(Exit(format!("squad: card {key} is {status} already")));
        }
        if (what == "cancel" || close) && !queue_id(p, &w).is_empty() && truthy(&w, "mr_url") {
            let instead = if close {
                "merge it, or reject it (/reject <why>), instead of completing the card"
            } else {
                "reject it (/reject <why>), which closes it, instead of cancelling the card"
            };
            return Err(Exit(format!(
                "squad: {key}'s merge request {} waits on the owner: {instead}",
                py_str(w.get("mr_url").unwrap_or(&Value::Null))
            )));
        }
        let mentions = if what == "block" {
            Value::Arr(vec![Value::str("owner")])
        } else {
            Value::Null
        };
        let data = vec![("outcome", Value::str(what)), ("mentions", mentions)];
        let n = self.journal_event(p, key, "outcome", &who, null_or(reason), data)?;
        let mut message = format!("{key}: {what}");
        if status == "running" && !worker && matches!(what, "fail" | "release") {
            let why = if reason.is_empty() {
                format!("released by {who}")
            } else {
                reason.to_string()
            };
            let to = if what == "fail" {
                "failed"
            } else {
                "interrupted"
            };
            let stopped = self.stop_attempt(p, &w, to, &why, host)?;
            let failed = self.record(p, key);
            if stopped && to == "failed" && failed.get("task_id").is_some() {
                let unjudged = without(&failed, &["task_id"]);
                self.put(p, key, unjudged, &attempt_of(&failed))?;
            }
            message += "; its worker was stopped";
            if what == "release" {
                let tail = if reason.is_empty() {
                    String::new()
                } else {
                    format!(": {reason}")
                };
                self.back_to_queue(
                    p,
                    &self.record(p, key),
                    "release",
                    &format!("released by {who}{tail}"),
                    ops,
                )?;
                message += "; the card is back in the queue";
            }
        } else if what == "cancel" {
            let why = if reason.is_empty() {
                format!("cancelled by {who}")
            } else {
                reason.to_string()
            };
            if status == "running" {
                self.stop_attempt(p, &w, "cancelled", &why, host)?;
                message += "; its worker was stopped";
            } else {
                let mut data = w.clone();
                data.set("status", Value::str("cancelled"));
                data.set("hold", Value::Null);
                data.set("reason", Value::Str(why));
                data.set("finished", Value::str(&iso(self.clock.now())));
                self.put(p, key, data, &attempt_of(&w))?;
            }
            message += "; the card is cancelled and stays out of the queue";
        } else if close && (status.is_empty() || CLOSABLE.contains(&status.as_str())) {
            let why = if reason.is_empty() {
                format!("completed by {who}")
            } else {
                reason.to_string()
            };
            let prior = w.get("reason").cloned().unwrap_or(Value::Null);
            let mut was = w.clone();
            let mut stopped = true;
            if status == "running" {
                stopped = self.stop_attempt(p, &w, "stopped", &why, host)?;
                if stopped {
                    message += "; its worker was stopped";
                }
                was.set("status", Value::str("stopped"));
            }
            if stopped && self.close_done(p, key, &was, prior, &why)? {
                message += "; the card is done and the cards after it can start";
            }
        } else if what == "block" && status == "queued" {
            let mut data = w.clone();
            data.set("status", Value::str("needs_owner"));
            data.set("hold", Value::Null);
            data.set("reason", Value::str(reason));
            data.set("finished", Value::str(&iso(self.clock.now())));
            self.put(p, key, data, &attempt_of(&w))?;
            message += "; the card waits for the owner and stays out of the queue";
        } else if worker {
            message += "; end your session now: ";
            message += match what {
                "complete" => "squad takes the result from your run",
                "fail" => "the card goes to the owner",
                "release" => "squad puts the card back in the queue",
                _ => "the owner answers in the card's thread",
            };
        }
        if what != "release" && text(&self.record(p, key), "status") != "queued" {
            self.dequeue(p, key)?;
        }
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("card".into(), Value::str(key)),
            ("outcome".into(), Value::str(what)),
            ("event".into(), Value::int(n)),
            ("message".into(), Value::Str(message)),
        ]))
    }

    pub fn inbox_files(&self, p: &str) -> io::Result<Vec<(String, bool)>> {
        let seen = self.text_of(&format!("{p}/inbox/.read"));
        let seen: Vec<&str> = seen.split_whitespace().collect();
        Ok(self
            .store
            .list(&format!("{p}/inbox"))?
            .into_iter()
            .filter(|f| f.ends_with(".md"))
            .map(|f| {
                let read = seen.contains(&f.as_str());
                (f, read)
            })
            .collect())
    }

    pub fn unread(&self, p: &str) -> io::Result<Vec<String>> {
        Ok(self
            .inbox_files(p)?
            .into_iter()
            .filter(|(_, read)| !read)
            .map(|(f, _)| f)
            .collect())
    }

    pub fn inbox(&self, p: &str) -> io::Result<String> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        if args.first().is_some_and(|a| a == "inbox") {
            if let Some(i) = args.iter().position(|a| a == "--consume") {
                // ponytail: the CLI passes inbox only the project, so --consume comes from the process args.
                return self.consume(p, args.get(i + 1).map_or("", String::as_str));
            }
        }
        let new = self.unread(p)?;
        if new.is_empty() {
            return Ok("inbox: nothing new".into());
        }
        let names: String = new.iter().map(|f| format!("{f}\n")).collect();
        self.store.append(&format!("{p}/inbox/.read"), &mut |_| {
            names.clone().into_bytes()
        })?;
        Ok(new
            .iter()
            .map(|f| {
                format!(
                    "## {f}\n\n{}",
                    self.text_of(&format!("{p}/inbox/{f}")).trim()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    pub fn tell(&self, p: &str, said: &str, ops: &dyn Ops) -> Result<Value, Exit> {
        let said = said.trim();
        if said.is_empty() {
            return Err(Exit("usage: bin/squad tell <project> <text>".into()));
        }
        if !self.exists(&format!("{p}/SQUAD.md")) {
            return Err(Exit(format!(
                "squad: no project {p}: start it with /squad {p} or bin/squad start {p}"
            )));
        }
        if lead_repos(&self.text_of(&format!("{p}/SQUAD.md"))).is_empty() {
            // ponytail: a free channel (no repos:) cannot open a thread here; this refuses it.
            return Err(Exit(format!(
                "squad: {p} is a free channel with no lead to read inbox/; post in it with bin/squad post {p} - <text>"
            )));
        }
        let on = ops.listening(p);
        let now = self.clock.now();
        let name = format!("{}-{}.md", self.clock.stamp(now), ops.pid());
        self.store
            .write(&format!("{p}/inbox/{name}"), format!("{said}\n").as_bytes())?;
        let rel = ops.shown(&format!("{p}/inbox/{name}"));
        if let Some(thread) = self.lead_file(p) {
            let who = ops.actor();
            self.reopen_if_resolved(p, &thread, &who)?;
            self.event(
                p,
                &thread,
                "message",
                &who,
                Value::str(said),
                vec![("tell", Value::str(&name))],
            )?;
        }
        // ponytail: an agent's tell never counts as the owner's words; the owner's turn in its transcript is not read.
        if !ops.agent() {
            let row = Value::Obj(vec![
                ("ts".into(), Value::str(&iso(now))),
                ("session_id".into(), Value::Str(format!("squad-tell-{p}"))),
                ("source".into(), Value::str("squad-tell")),
                ("inbox".into(), Value::str(&rel)),
                ("prompt".into(), Value::str(said)),
            ]);
            ops.root_append(&format!("runs/.turns/squad-tell-{p}.jsonl"), &row)?;
        }
        // ponytail: a sleeping lead is not woken here; the task waits in inbox/ for its next start.
        let message = if on {
            "the lead got it".to_string()
        } else {
            ops.not_listening(p)
        };
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("inbox".into(), Value::str(&rel)),
            ("listening".into(), Value::Bool(on)),
            ("message".into(), Value::Str(message)),
        ]))
    }

    pub fn once(
        &self,
        cmd: &str,
        rid: Option<&str>,
        args: &[String],
        apply: impl FnOnce() -> Result<Value, Exit>,
    ) -> Result<Value, Exit> {
        let Some(rid) = rid else {
            return apply();
        };
        let ok = |c: char| c.is_ascii_alphanumeric() || "._-".contains(c);
        let lead = rid.starts_with(|c: char| c.is_ascii_alphanumeric());
        if rid.len() > 128 || !lead || !rid.chars().all(ok) {
            return Err(Exit(
                "squad: --request-id is 1 to 128 of A-Z a-z 0-9 . _ -, starting with a letter or digit".into(),
            ));
        }
        let f = format!("requests/{cmd}-{rid}.json");
        let _lock = self.store.lock(&f)?;
        let done = fence::read(&self.store, &f);
        if done.truthy() {
            let had: Vec<String> = match done.get("args") {
                Some(Value::Arr(a)) => a.iter().map(py_str).collect(),
                _ => Vec::new(),
            };
            if had != args {
                return Err(Exit(format!(
                    "squad: request id {rid} was used for other arguments: {}",
                    had.join(" ")
                )));
            }
            return Ok(done.get("answer").cloned().unwrap_or(Value::Null));
        }
        let answer = apply()?;
        let row = Value::Obj(vec![
            (
                "args".into(),
                Value::Arr(args.iter().map(|a| Value::str(a)).collect()),
            ),
            ("answer".into(), answer.clone()),
        ]);
        self.store.write(&f, dumps(&row, None).as_bytes())?;
        Ok(answer)
    }

    pub fn idle(&self, p: &str) -> io::Result<bool> {
        let (sid, kind) = self.lead_ref(p);
        if sid.is_empty() || kind != "background" || !self.unread(p)?.is_empty() {
            return Ok(false);
        }
        let open = self.batches(p)?.iter().any(|b| !truthy(b, "finished"));
        let busy = self
            .workers(p)?
            .iter()
            .any(|w| matches!(text(w, "status"), "running" | "queued"));
        let c = fence::read(&self.store, &format!("{p}/coordinator.json"));
        let coordinating =
            truthy(&c, "session") && c.get("ended").is_none_or(|e| *e == Value::Null);
        let scheduled = truthy(
            &fence::read(&self.store, &format!("{p}/schedules.json")),
            "items",
        );
        Ok(!open && !busy && !coordinating && !scheduled)
    }

    pub fn report(&self, p: &str, topic: &str) -> io::Result<(String, String)> {
        let ws = self.workers(p)?;
        let today = iso(self.clock.now())[..10].to_string();
        let f = |w: &Value, k: &str| py_str(&get_or_null(w, k));
        let mut need = Vec::new();
        for w in ws.iter().filter(|w| !truthy(w, "waits_main")) {
            match text(w, "status") {
                "waits_owner" => {
                    let risk = match w.get("risk").filter(|r| r.truthy()) {
                        Some(r) => py_str(r),
                        None => "risk не оценён".into(),
                    };
                    need.push(format!(
                        "- {}: draft MR ждёт ревью ({risk}): {}",
                        f(w, "key"),
                        f(w, "mr_url")
                    ));
                }
                s @ ("stalled" | "failed" | "unmet" | "verified") => {
                    need.push(format!("- {}: {s}: {}", f(w, "key"), f(w, "reason")))
                }
                _ => {}
            }
        }
        let rows = |pick: &dyn Fn(&Value) -> Option<String>| -> Vec<String> {
            ws.iter()
                .filter_map(|w| pick(w).map(|x| format!("- {}: {x}", f(w, "key"))))
                .collect()
        };
        let mut status = rows(&|w| {
            (text(w, "status") == "done").then(|| format!("смёржено, {}", f(w, "mr_url")))
        });
        status.extend(rows(&|w| {
            truthy(w, "waits_main").then(|| format!("ждёт зелёного main ({})", f(w, "waits_main")))
        }));
        status.extend(rows(&|w| {
            (text(w, "status") == "running").then(|| format!("работает с {}", f(w, "started")))
        }));
        let or = |v: Vec<String>, none: &str| {
            if v.is_empty() {
                vec![none.to_string()]
            } else {
                v
            }
        };
        let mut lines = vec![
            format!("# squad {p}, {today}: {topic}"),
            String::new(),
            "## Needs you".into(),
        ];
        lines.extend(or(need, "Nothing needed."));
        lines.extend([String::new(), "## Status".into()]);
        lines.extend(or(status, "No workers."));
        let body = lines.join("\n") + "\n";
        let file = format!("{p}/reports/{today}.md");
        self.store.write(&file, body.as_bytes())?;
        Ok((body, file))
    }

    pub fn batch_report(
        &self,
        p: &str,
        bid: &str,
        decided: &[String],
        step: &dyn Fn(&str) -> Value,
        ops: &dyn Ops,
    ) -> Result<(String, String), Exit> {
        let digits = !bid.is_empty() && bid.chars().all(|c| c.is_ascii_digit());
        let mut b = if digits {
            fence::read(&self.store, &format!("{p}/batches/{bid}.json"))
        } else {
            Value::Null
        };
        if !b.truthy() {
            return Err(Exit(format!(
                "squad: no batch {bid} in {p}; bin/squad status {p} --json names it"
            )));
        }
        let keys: Vec<String> = match b.get("keys") {
            Some(Value::Arr(a)) => a.iter().map(py_str).collect(),
            _ => Vec::new(),
        };
        let ws: Vec<Value> = keys
            .iter()
            .map(|k| fence::read(&self.store, &format!("{p}/workers/{k}.json")))
            .filter(Value::truthy)
            .collect();
        let f = |w: &Value, k: &str| py_str(&get_or_null(w, k));
        let (mut need, mut rest) = (Vec::new(), Vec::new());
        for w in &ws {
            let (k, s, st) = (f(w, "key"), f(w, "status"), step(&f(w, "key")));
            let at = if st.truthy() {
                format!(
                    " at {} (step {} of {})",
                    f(&st, "name"),
                    f(&st, "n"),
                    f(&st, "of")
                )
            } else {
                String::new()
            };
            match s.as_str() {
                "waits_owner" if truthy(w, "waits_main") => rest.push(format!(
                    "{k}: passed; waits for green main ({}), then ships",
                    f(w, "waits_main")
                )),
                "waits_owner" => {
                    let risk = match w.get("risk").filter(|r| r.truthy()) {
                        Some(r) => py_str(r),
                        None => "risk not rated".into(),
                    };
                    need.push(format!(
                        "{k}: draft MR waits for review ({risk}): {}{}",
                        f(w, "mr_url"),
                        self.proof_line(w, ops)
                    ));
                }
                "stalled" | "failed" | "unmet" | "verified" => {
                    need.push(format!("{k}: {s}{at}: {}", f(w, "reason")))
                }
                "queued" => need.push(format!("{k}: waits: {}", f(w, "reason"))),
                "done" => rest.push(format!("{k}: merged, {}", f(w, "mr_url"))),
                _ => rest.push(format!("{k}: {s}{at}")),
            }
        }
        let mut counts: Vec<(String, usize)> = Vec::new();
        for w in &ws {
            let s = f(w, "status");
            match counts.iter_mut().find(|(x, _)| *x == s) {
                Some(c) => c.1 += 1,
                None => counts.push((s, 1)),
            }
        }
        counts.sort();
        let line = format!(
            "{} cards: {}",
            ws.len(),
            counts
                .iter()
                .map(|(s, n)| format!("{n} {s}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let listed = |v: &[String], none: &str| -> Vec<String> {
            if v.is_empty() {
                vec![none.to_string()]
            } else {
                v.iter().map(|x| format!("- {x}")).collect()
            }
        };
        let mut lines = vec![
            format!("# squad {p}, batch {bid}: {line}"),
            String::new(),
            "## Needs you".into(),
        ];
        lines.extend(listed(&need, "Nothing needed."));
        lines.extend([String::new(), "## Status".into()]);
        lines.extend(listed(&rest, "Nothing else."));
        lines.extend([String::new(), "## Decided for you".into()]);
        lines.extend(listed(decided, "Nothing."));
        let body = lines.join("\n") + "\n";
        let now = iso(self.clock.now());
        let file = format!("{p}/reports/{}-batch-{bid}.md", &now[..10]);
        self.store.write(&file, body.as_bytes())?;
        let strs = |v: &[String]| Value::Arr(v.iter().map(|x| Value::str(x)).collect());
        b.set(
            "report",
            Value::Obj(vec![
                ("at".into(), Value::str(&now)),
                ("path".into(), Value::Str(ops.shown(&file))),
                ("needs_you".into(), strs(&need)),
                ("status".into(), strs(&rest)),
                ("decided".into(), strs(decided)),
                ("summary".into(), Value::Str(line)),
            ]),
        );
        let saved = format!("{p}/batches/{}.json", f(&b, "id"));
        self.store.write(&saved, dumps(&b, Some(1)).as_bytes())?;
        Ok((body, file))
    }

    fn proof_line(&self, w: &Value, ops: &dyn Ops) -> String {
        let run = format!("runs/{}", py_str(&get_or_null(w, "task_id")));
        let json = |f: &str| {
            ops.root_file(&format!("{run}/{f}"))
                .and_then(|(b, _)| parse(&String::from_utf8_lossy(&b)).ok())
                .unwrap_or(Value::Null)
        };
        let overall = json("verdict.json")
            .get("overall")
            .filter(|o| o.truthy())
            .map(py_str);
        let steps = or_empty(w.get("proof")).get("steps").cloned();
        let counts: Vec<f64> = match steps {
            Some(Value::Arr(ss)) => ss
                .iter()
                .filter_map(|s| s.get("tests").filter(|t| crate::journal::is_int(t)))
                .filter_map(Value::as_f64)
                .collect(),
            _ => Vec::new(),
        };
        let screens = match or_empty(json("SHIPPED.json").get("ui")).get("screens") {
            Some(Value::Obj(m)) => m.len(),
            _ => 0,
        };
        let mut parts = vec![
            overall.unwrap_or_else(|| "no verdict".into()),
            if counts.is_empty() {
                "no test count".into()
            } else {
                format!("{} tests run", counts.iter().sum::<f64>() as i64)
            },
        ];
        if screens > 0 {
            parts.push(format!("{screens} screen(s) shot"));
        }
        format!("; proof: {}", parts.join(", "))
    }

    pub fn mark_unread(
        &self,
        p: &str,
        t: &str,
        upto: Option<&str>,
        who: &str,
    ) -> Result<Value, Exit> {
        if !self.exists(&format!("{p}/SQUAD.md")) {
            return Err(Exit(format!(
                "squad: no project {p}: start it with /squad {p}, bin/squad start {p} or bin/squad channel {p}"
            )));
        }
        let known = slug(t, 81)
            && (self.exists(&self.journal(p, t)) || self.exists(&format!("{p}/cards/{t}.md")));
        if !known {
            return Err(Exit(format!("squad: no thread {t} in #{p}")));
        }
        let t = self.thread(p, t);
        let Some(upto) = upto else {
            return Err(Exit(
                "usage: bin/squad unread <project> <thread> <message n>".into(),
            ));
        };
        let n = self.events(p, &t).len();
        let at = upto
            .parse::<usize>()
            .ok()
            .filter(|u| upto.chars().all(|c| c.is_ascii_digit()) && (1..=n).contains(u));
        let Some(at) = at else {
            return Err(Exit(format!(
                "squad: thread {t} has no message {upto} (1 to {n})"
            )));
        };
        let mut now = 0;
        self.locked(&format!("{p}/reads.json"), |r| {
            let mut mine = or_empty(r.get(who));
            now = crate::journal::int_of(mine.get(&t)).min(at as i64 - 1);
            mine.set(&t, Value::int(now));
            r.set(who, mine);
            Ok(())
        })?;
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("thread".into(), Value::str(&t)),
            ("read".into(), Value::int(now)),
        ]))
    }

    pub fn open_thread(
        &self,
        p: &str,
        said: &str,
        who: &str,
        suffix: &str,
    ) -> io::Result<(String, i64)> {
        let stamp = self.clock.stamp(self.clock.now()).replace('T', "-");
        let t = format!("t-{stamp}-{suffix}");
        let n = self.journal_event(p, &t, "message", who, Value::str(said), Vec::new())?;
        Ok((t, n))
    }

    fn lease_end(&self, p: &str, w: &Value) -> String {
        let lease = fence::read(&self.store, &format!("{p}/leases/{}.json", text(w, "key")));
        let since = match text(w, "started") {
            "" => text(w, "reserved"),
            s => s,
        };
        if truthy(&lease, "until") && iso_epoch(text(&lease, "at")) >= iso_epoch(since) {
            text(&lease, "until").to_string()
        } else {
            String::new()
        }
    }

    fn leases_due(&self, p: &str, now: f64, host: &Host, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let lim = self.config_or_default(p).limits;
        let mut out = Vec::new();
        for w in self.workers(p)? {
            let until = if text(&w, "status") == "running" {
                self.lease_end(p, &w)
            } else {
                String::new()
            };
            if until.is_empty() || iso_epoch(&until) > now {
                continue;
            }
            let key = text(&w, "key").to_string();
            let lf = format!("{p}/leases/{key}.json");
            let lease = fence::read(&self.store, &lf);
            let step = match text(&lease, "step") {
                "" => text(&lease, "at").to_string(),
                s => s.to_string(),
            };
            let fresh = now - iso_epoch(&step) < lim.heartbeat_max_seconds;
            if fresh && host.launch.working(&w, iso_epoch(text(&lease, "at"))) {
                if fence::read(&self.store, &lf).get("at") == lease.get("at") {
                    let renewed = Value::Obj(vec![
                        ("until".into(), Value::str(&iso(now + lim.lease_seconds))),
                        ("at".into(), Value::str(&iso(now))),
                        ("by".into(), Value::str("heartbeat")),
                        ("step".into(), Value::Str(step)),
                    ]);
                    self.save(&lf, &renewed)?;
                }
                continue;
            }
            let why = format!("lease lost: no step since its lease ran out at {until}");
            self.stop_attempt(p, &w, "interrupted", &why, host)?;
            self.back_to_queue(
                p,
                &self.record(p, &key),
                "lease",
                &format!("{why}; back in the queue"),
                ops,
            )?;
            self.store.take(&lf)?;
            let lost = Value::Str(format!("{why}; the card is back in the queue"));
            self.journal_event(p, &key, "lease_lost", "squad", lost, vec![])?;
            let release = vec![("outcome", Value::str("release"))];
            self.journal_event(p, &key, "outcome", "squad", Value::Str(why), release)?;
            out.push(format!("{key}: lease lost, back in the queue"));
        }
        Ok(out)
    }

    fn outcome_of(&self, p: &str, w: &Value) -> String {
        let since = iso_epoch(match text(w, "started") {
            "" => text(w, "reserved"),
            s => s,
        });
        let key = text(w, "key");
        let last = if slug(key, 81) {
            self.events(p, key)
                .into_iter()
                .rfind(|e| text(e, "type") == "outcome" && iso_epoch(text(e, "ts")) >= since)
        } else {
            None
        };
        match last {
            Some(e) => py_str(e.get("outcome").unwrap_or(&Value::Null)),
            None => match text(w, "status") {
                "done" | "waits_owner" => "complete",
                "failed" | "unmet" | "verified" | "stalled" => "fail",
                "cancelled" => "cancel",
                _ => "",
            }
            .to_string(),
        }
    }

    fn released(&self, p: &str, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for w in self.workers(p)? {
            if crate::result::ENDS.contains(&text(&w, "status"))
                && self.outcome_of(p, &w) == "release"
            {
                let was = py_str(w.get("reason").unwrap_or(&Value::Null));
                let why = format!("released by its worker; back in the queue (was: {was})");
                self.back_to_queue(p, &w, "release", &why, ops)?;
                out.push(format!("{}: released, back in the queue", text(&w, "key")));
            }
        }
        Ok(out)
    }

    fn rework_rounds(&self, p: &str, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let mut out = Vec::new();
        for w in self.workers(p)? {
            let mut r = or_empty(w.get("rework"));
            if !truthy(&r, "started")
                || truthy(&r, "ended")
                || pid_of(r.get("pid")).is_some_and(|n| ops.alive(n))
            {
                continue;
            }
            let task = py_str(r.get("task_id").unwrap_or(&Value::Null));
            let got = match ops.root_file(&format!("runs/{task}/verdict.json")) {
                Some((b, at)) if at >= iso_epoch(text(&r, "started")) => {
                    match parse(&String::from_utf8_lossy(&b)) {
                        Ok(v @ Value::Obj(_)) => v,
                        _ => obj(),
                    }
                }
                _ => obj(),
            };
            let why = match got.get("criteria") {
                Some(Value::Arr(cs)) => cs.iter().find(|c| text(c, "status") == "UNMET").map(|c| {
                    let because = match text(c, "why") {
                        "" => "unmet",
                        s => s,
                    };
                    format!(
                        "{}: {because}",
                        py_str(c.get("name").unwrap_or(&Value::Null))
                    )
                }),
                _ => None,
            };
            let verdict = match got.get("overall").filter(|v| v.truthy()) {
                Some(v) => py_str(v),
                None => "none".into(),
            };
            let why: String = why.unwrap_or_default().chars().take(300).collect();
            r.set("ended", Value::str(&iso(self.clock.now())));
            r.set("verdict", Value::str(&verdict));
            r.set("why", null_or(&why));
            let key = text(&w, "key").to_string();
            let mut data = w.clone();
            data.set("rework", r.clone());
            self.put(p, &key, data, &attempt_of(&w))?;
            let said = if verdict == "none" {
                "rework round ended with no new verdict: the code did not change".to_string()
            } else {
                let tail = if why.is_empty() {
                    String::new()
                } else {
                    format!(": {why}")
                };
                let wait = if crate::schema::overall_lets_it_ship(&verdict) {
                    ""
                } else {
                    "; the merge request still lacks it, so it waits without Approve"
                };
                format!("rework round {verdict}{tail}{wait}")
            };
            if self.carded(p, &key) {
                let log = text(&r, "log").to_string();
                let words = ops
                    .root_file(&log)
                    .filter(|_| !log.is_empty())
                    .map(|(b, _)| {
                        String::from_utf8_lossy(&b)
                            .trim()
                            .chars()
                            .take(4000)
                            .collect::<String>()
                    })
                    .unwrap_or_default();
                if !words.is_empty() {
                    self.journal_event(
                        p,
                        &key,
                        "message",
                        &format!("worker-{key}"),
                        Value::Str(words),
                        vec![],
                    )?;
                }
                let data = vec![
                    ("status", w.get("status").cloned().unwrap_or(Value::Null)),
                    ("rework", Value::str(&verdict)),
                ];
                self.journal_event(p, &key, "state", "squad", Value::Str(said.clone()), data)?;
            }
            out.push(format!("{key}: {said}"));
        }
        Ok(out)
    }

    fn answered(&self, p: &str, w: &Value, ops: &dyn Ops) -> io::Result<()> {
        let k = text(w, "key").to_string();
        if !self.carded(p, &k) {
            return Ok(());
        }
        let Some((b, at)) = ops.root_file(&ops.shown(&format!("{p}/logs/{k}-ask.log"))) else {
            return Ok(());
        };
        let said = String::from_utf8_lossy(&b).trim().to_string();
        if said.is_empty() {
            return Ok(());
        }
        let mut fresh = false;
        self.locked(&format!("{p}/journal-sync.json"), |seen| {
            let at = Value::Num(py_float(at));
            if seen.get(&format!("{k}:ask")) != Some(&at) {
                seen.set(&format!("{k}:ask"), at);
                fresh = true;
            }
            Ok(())
        })?;
        if fresh {
            let said: String = said.chars().take(2000).collect();
            self.journal_event(
                p,
                &k,
                "message",
                &format!("worker-{k}"),
                Value::Str(said),
                vec![],
            )?;
        }
        Ok(())
    }

    fn advance(&self, p: &str, host: &Host, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let _run = self.store.lock(&format!("{p}/run"))?;
        let fix: Vec<String> = self
            .store
            .list(&format!("{p}/cards"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".md"))
            .filter(|k| k.starts_with("fix-main-"))
            .filter(|k| matches!(text(&self.record(p, k), "status"), "" | "queued"))
            .map(String::from)
            .collect();
        let mut b = match self.open_batch(p)? {
            Some(b) => b,
            None if !fix.is_empty() => self.new_batch(p)?,
            None => return Ok(Vec::new()),
        };
        Self::join_batch(&mut b, &fix);
        if !fix.is_empty() {
            self.save_batch(p, &b)?;
        }
        let mut queued = fix.clone();
        for k in Self::batch_keys(&b) {
            let w = self.record(p, &k);
            if !fix.contains(&k) && text(&w, "status") == "queued" && text(&w, "hold") != "after" {
                queued.push(k);
            }
        }
        let mut out: Vec<String> = if queued.is_empty() {
            Vec::new()
        } else {
            self.start_cards(p, &queued, host, ops)?
                .into_iter()
                .filter(|x| x.starts_with("started"))
                .collect()
        };
        out.extend(self.end_batch(p, &mut b)?);
        Ok(out)
    }

    pub fn schedules_due(&self, p: &str, now: f64, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let f = format!("{p}/schedules.json");
        if !self.exists(&f) {
            return Ok(Vec::new());
        }
        let mut fire = Vec::new();
        self.locked(&f, |s| {
            let mut keep = Vec::new();
            if let Some(Value::Arr(items)) = s.get("items") {
                for e in items {
                    let next = iso_epoch(text(e, "next"));
                    if next > now {
                        keep.push(e.clone());
                        continue;
                    }
                    fire.push(e.clone());
                    if let Some(every) = e
                        .get("every")
                        .filter(|v| v.truthy())
                        .and_then(Value::as_f64)
                    {
                        let mut nxt = next;
                        while nxt <= now && every > 0.0 {
                            nxt += every;
                        }
                        let mut e = e.clone();
                        e.set("next", Value::str(&iso(nxt)));
                        keep.push(e);
                    }
                }
            }
            s.set("items", Value::Arr(keep));
            Ok(())
        })?;
        let mut out = Vec::new();
        for e in fire {
            let id = py_str(e.get("id").unwrap_or(&Value::Null));
            let mut t = text(&e, "thread").to_string();
            if t.is_empty() || !self.exists(&self.journal(p, &t)) {
                let salt = RandomState::new().hash_one((p, &id)) & 0xffff;
                t = format!(
                    "t-{}-{salt:04x}",
                    self.clock.stamp(now).replacen('T', "-", 1)
                );
            }
            let remind = truthy(&e, "remind");
            let said = if remind {
                format!("reminder: {}", text(&e, "text"))
            } else {
                text(&e, "text").to_string()
            };
            let who = if remind { "squad" } else { text(&e, "actor") };
            let mut named: Vec<String> = remind
                .then(|| text(&e, "actor").to_string())
                .into_iter()
                .collect();
            for m in Self::mention_names(&said) {
                let m = if m == "you" { "owner".to_string() } else { m };
                if !named.contains(&m) {
                    named.push(m);
                }
            }
            let mentions = Value::Arr(named.iter().map(|m| Value::str(m)).collect());
            let schedule = if remind { Value::str(&id) } else { Value::Null };
            let data = vec![("mentions", mentions), ("schedule", schedule)];
            let n = self.journal_event(p, &t, "message", who, Value::Str(said.clone()), data)?;
            // ponytail: a worker, a free channel's thread session and the one-off coordinator are not woken.
            let mut to: Vec<String> = named
                .into_iter()
                .filter(|m| m != who && m != "owner")
                .collect();
            if who == "owner" && to.is_empty() {
                to.push(self.schedule_partner(p));
            }
            for m in &to {
                let Some(q) = m.strip_prefix("lead-").or(m.strip_prefix("coordinator-")) else {
                    continue;
                };
                let repos = lead_repos(&self.text_of(&format!("{q}/SQUAD.md")));
                if repos.is_empty() {
                    continue;
                }
                let inbox = format!(
                    "{q}/inbox/{}-{p}-{t}-{n}-{}.md",
                    self.clock.stamp(now),
                    ops.hex4()
                );
                let body = format!(
                    "squad: {who} in #{p}, thread {t}, message {n}:\n\n{}\n\n\
                     Answer in the thread: bin/squad post {p} {t} \"<reply>\"\n",
                    said.trim()
                );
                self.store.write(&inbox, body.as_bytes())?;
            }
            out.push(format!("schedule {id}: sent"));
        }
        Ok(out)
    }

    fn schedule_partner(&self, p: &str) -> String {
        let repos = lead_repos(&self.text_of(&format!("{p}/SQUAD.md")));
        match (repos.is_empty(), self.lead_ref(p).0.is_empty()) {
            (true, _) => String::new(),
            (false, true) => format!("coordinator-{p}"),
            (false, false) => format!("lead-{p}"),
        }
    }

    fn coordinator_done(&self, p: &str, ops: &dyn Ops) -> io::Result<Vec<String>> {
        let cf = format!("{p}/coordinator.json");
        let c = fence::read(&self.store, &cf);
        if !truthy(&c, "session") || truthy(&c, "ended") {
            return Ok(Vec::new());
        }
        let since = iso_epoch(text(&c, "started"));
        let mine: Vec<Value> = self
            .batches(p)?
            .into_iter()
            .filter(|b| iso_epoch(text(b, "started")) >= since)
            .collect();
        if mine.is_empty() || !mine.iter().all(|b| truthy(b, "finished")) {
            return Ok(Vec::new());
        }
        let mut decided: HashMap<String, Value> = HashMap::new();
        for d in jsonl(&self.store.read("decisions.jsonl").unwrap_or_default()) {
            decided.insert(py_str(d.get("id").unwrap_or(&Value::Null)), d);
        }
        for k in mine.iter().flat_map(Self::batch_keys) {
            let w = self.record(p, &k);
            let qid = queue_id(p, &w);
            let st = text(&w, "status");
            if matches!(st, "queued" | "running") {
                return Ok(Vec::new());
            }
            let verb = decided.get(&qid).map(|d| text(d, "verb")).unwrap_or("");
            if !matches!(st, "done" | "stopped")
                && !qid.is_empty()
                && !matches!(verb, "approve" | "reject")
            {
                return Ok(Vec::new());
            }
        }
        let session = text(&c, "session").to_string();
        let stopped = ops.stop_session(&session);
        let mut ended = c.clone();
        ended.set("ended", Value::str(&iso(self.clock.now())));
        self.save(&cf, &ended)?;
        if !text(&c, "thread").is_empty() {
            let said = Value::str("every card has a decision; the one-off coordinator ended");
            self.journal_event(
                p,
                text(&c, "thread"),
                "ended",
                &format!("coordinator-{p}"),
                said,
                vec![],
            )?;
        }
        let tail = match stopped {
            Ok(()) => String::new(),
            Err(e) => format!(" ({e})"),
        };
        Ok(vec![format!("coordinator {session} ended{tail}")])
    }

    fn forge_end(
        &self,
        p: &str,
        w: &mut Value,
        state: &str,
        now: f64,
        host: &Host,
    ) -> io::Result<Option<String>> {
        let k = text(w, "key").to_string();
        if state == "closed" {
            self.stop_attempt(
                p,
                w,
                "stopped",
                "rejected by the owner: closed in the forge",
                host,
            )?;
            return Ok(Some(format!(
                "{k}: closed in the forge, rejected by the owner"
            )));
        }
        let was = w.clone();
        let why = "approved by the owner: merged in the forge";
        w.set("status", Value::str("done"));
        w.set("reason", Value::str(why));
        w.set("finished", Value::str(&iso(now)));
        let ended = if text(&was, "status") == "waits_owner" {
            self.put(p, &k, w.clone(), &attempt_of(&was))?
        } else {
            let prior = was.get("reason").cloned().unwrap_or(Value::Null);
            self.close_done(p, &k, &was, prior, why)?
        };
        if !ended {
            return Ok(None);
        }
        let id = queue_id(p, w);
        let last = jsonl(&self.store.read("decisions.jsonl").unwrap_or_default())
            .into_iter()
            .rfind(|d| d.get("id").and_then(Value::as_str) == Some(&id));
        if !last.is_some_and(|d| text(&d, "verb") == "approve" && text(&d, "status") == "applied") {
            let row = Value::Obj(vec![
                ("ts".into(), Value::str(&iso(now))),
                ("id".into(), Value::str(&id)),
                ("verb".into(), Value::str("approve")),
                ("feedback".into(), Value::str("")),
                ("kind".into(), Value::str("merge")),
                ("project".into(), Value::str(p)),
                ("status".into(), Value::str("applied")),
                (
                    "message".into(),
                    Value::str("merged by the owner in the forge"),
                ),
            ]);
            let line = format!("{}\n", dumps(&row, None));
            self.store
                .append("decisions.jsonl", &mut |_| line.clone().into_bytes())?;
        }
        Ok(Some(format!(
            "{k}: merged in the forge, approved by the owner"
        )))
    }

    fn supersede(
        &self,
        p: &str,
        merged: &Value,
        forge: &dyn crate::queue::Forge,
    ) -> io::Result<Vec<String>> {
        let key = text(merged, "key");
        let Some((base, n)) = key
            .rsplit_once('-')
            .and_then(|(b, n)| Some((b, number(n)?)))
        else {
            return Ok(Vec::new());
        };
        let replaced = |k: &str| {
            k == base
                || k.strip_prefix(base)
                    .and_then(|r| r.strip_prefix('-'))
                    .and_then(number)
                    .is_some_and(|m| m < n)
        };
        let why = format!("superseded: {key}, {}", text(merged, "mr_url"));
        let workers = self.store.list(&format!("{p}/workers"))?;
        let cards = self.store.list(&format!("{p}/cards"))?;
        let mut keys: Vec<&str> = workers
            .iter()
            .filter_map(|f| f.strip_suffix(".json"))
            .chain(cards.iter().filter_map(|f| f.strip_suffix(".md")))
            .filter(|k| slug(k, 81) && replaced(k))
            .collect();
        keys.sort_unstable();
        keys.dedup();
        let mut out = Vec::new();
        for k in keys {
            let w = self.record(p, k);
            let waiting = !w.truthy() && self.carded(p, k);
            if !waiting && !SUPERSEDED.contains(&text(&w, "status")) {
                continue;
            }
            let open = after_url(&w, &self.in_runs(p, forge)).is_some_and(|u| {
                !matches!(
                    forge.mr_state(text(&w, "repo"), &u).as_deref(),
                    Some("merged" | "closed")
                )
            });
            if open {
                continue;
            }
            let mut data = if waiting {
                let repo = self
                    .card(p, k)
                    .and_then(|c| c.get("repo").map(Value::str))
                    .unwrap_or(Value::Null);
                Value::Obj(vec![("key".into(), Value::str(k)), ("repo".into(), repo)])
            } else {
                w.clone()
            };
            data.set("status", Value::str("cancelled"));
            data.set("hold", Value::Null);
            data.set("reason", Value::str(&why));
            data.set("finished", Value::str(&iso(self.clock.now())));
            if self.put(p, k, data, &attempt_of(&w))? {
                let said = Value::str(&why);
                let ended = vec![("outcome", Value::str("cancel"))];
                self.journal_event(p, k, "outcome", "squad", said, ended)?;
                out.push(format!("{k}: cancelled, {why}"));
            }
        }
        Ok(out)
    }

    pub(crate) fn answer_dead(
        &self,
        p: &str,
        key: &str,
        verb: &str,
        ops: &dyn Ops,
    ) -> Result<String, Exit> {
        let who = ops.actor();
        let w = self.record(p, key);
        let status = text(&w, "status").to_string();
        if !matches!(status.as_str(), "" | "queued") {
            return Err(Exit(format!(
                "squad: card {key} is {status} now; the question no longer holds"
            )));
        }
        let mut data = if w.truthy() {
            w.clone()
        } else {
            let repo = self
                .card(p, key)
                .and_then(|c| c.get("repo").map(Value::str))
                .unwrap_or(Value::Null);
            Value::Obj(vec![("key".into(), Value::str(key)), ("repo".into(), repo)])
        };
        if verb == "restart" {
            self.back_to_queue(p, &data, "owner", &format!("restarted by {who}"), ops)?;
            return Ok(format!("{key}: back in the queue"));
        }
        let why = format!("cancelled by {who}");
        data.set("status", Value::str("cancelled"));
        data.set("hold", Value::Null);
        data.set("reason", Value::str(&why));
        data.set("finished", Value::str(&iso(self.clock.now())));
        if !self.put(p, key, data, &attempt_of(&w))? {
            return Err(Exit(format!("squad: card {key} changed meanwhile")));
        }
        let ended = vec![("outcome", Value::str("cancel"))];
        self.journal_event(p, key, "outcome", &who, Value::str(&why), ended)?;
        Ok(format!("{key}: cancelled"))
    }

    fn quiet(
        &self,
        p: &str,
        w: &Value,
        seen: &mut Value,
        now: f64,
        host: &Host,
        ops: &dyn Ops,
    ) -> io::Result<Option<String>> {
        let k = text(w, "key").to_string();
        let size = ops.progress(w) as i64;
        let s = or_empty(seen.get(&k));
        let stalls = s.get("stalls").and_then(Value::as_f64).unwrap_or(0.0) as i64;
        let at = s.get("at").and_then(Value::as_f64).unwrap_or(now);
        let entry = |stalls: i64| {
            Value::Obj(vec![
                ("size".into(), Value::int(size)),
                ("at".into(), Value::Num(py_float(now))),
                ("stalls".into(), Value::int(stalls)),
            ])
        };
        if host.launch.busy(w) {
            seen.set(&k, entry(0));
            return Ok(None);
        }
        if s.get("size").and_then(Value::as_f64) != Some(size as f64) {
            seen.set(&k, entry(stalls));
            return Ok(None);
        }
        let cfg = self.config_or_default(p);
        let (ask, stop) = (cfg.limits.quiet_ask_seconds, cfg.limits.quiet_stop_seconds);
        if now - at < if stalls == 0 { ask } else { stop - ask } {
            return Ok(None);
        }
        let stalls = stalls + 1;
        seen.set(&k, entry(stalls));
        if stalls == 1 {
            let runner = self.pipeline(p).worker;
            let log = ops.ask(p, &k, w, runner.first().map_or("", String::as_str));
            if self.carded(p, &k) {
                let to = vec![(
                    "mentions",
                    Value::Arr(vec![Value::Str(format!("worker-{k}"))]),
                )];
                self.journal_event(p, &k, "message", "watcher", Value::str(ASK), to)?;
            }
            return Ok(Some(format!(
                "{k}: quiet {} minutes, asked what blocks it ({log})",
                minutes(ask)
            )));
        }
        let log = ops.shown(&format!("{p}/logs/{k}-ask.log"));
        let why = format!(
            "no progress for {} minutes; its answer to what blocks it: {log}",
            minutes(stop)
        );
        self.stop_attempt(p, w, "stalled", &why, host)?;
        *seen = without(seen, &[&k]);
        Ok(Some(format!("{k}: stopped, stalled")))
    }

    pub fn watch_pass(
        &self,
        p: &str,
        host: &Host,
        ops: &dyn Ops,
        lead: Value,
    ) -> io::Result<Vec<String>> {
        let budget = forge::forge_budget(std::env::var("SQUAD_FORGE_BUDGET").ok());
        let (answers, mut out) = self.forge_pass(p, host.forge, budget)?;
        let host = forge::answered(host, &answers);
        out.extend(match self.tick(p, &host) {
            Ok(steps) => steps.iter().map(ToString::to_string).collect(),
            Err(e) => vec![format!("squad tick {p}: {e}")],
        });
        out.extend(self.watch_answered(p, &host, ops, lead)?);
        Ok(out)
    }

    pub fn watch(
        &self,
        p: &str,
        host: &Host,
        ops: &dyn Ops,
        lead: Value,
    ) -> io::Result<Vec<String>> {
        let budget = forge::forge_budget(std::env::var("SQUAD_FORGE_BUDGET").ok());
        let (answers, mut out) = self.forge_pass(p, host.forge, budget)?;
        out.extend(self.watch_answered(p, &forge::answered(host, &answers), ops, lead)?);
        Ok(out)
    }

    fn watch_answered(
        &self,
        p: &str,
        host: &Host,
        ops: &dyn Ops,
        lead: Value,
    ) -> io::Result<Vec<String>> {
        let now = self.clock.now();
        let _ = self.reap_stale_coordinator_lock(ops);
        let wf = format!("{p}/watch.json");
        let mut seen = fence::read(&self.store, &wf);
        self.slept(p, &mut seen, now)?;
        let mut out = self.leases_due(p, now, host, ops)?;
        out.extend(self.released(p, ops)?);
        out.extend(self.rework_rounds(p, ops)?);
        for mut w in self.workers(p)? {
            let k = text(&w, "key").to_string();
            self.answered(p, &w, ops)?;
            let waits = text(&w, "status") == "waits_owner";
            if (waits || MERGE_ENDS.contains(&text(&w, "status"))) && truthy(&w, "mr_url") {
                let state = host.forge.mr_state(text(&w, "repo"), text(&w, "mr_url"));
                if let Some(s @ ("merged" | "closed")) =
                    state.as_deref().filter(|s| waits || *s == "merged")
                {
                    if s == "merged" {
                        out.extend(self.supersede(p, &w, host.forge)?);
                    }
                    match self.forge_end(p, &mut w, s, now, host)? {
                        Some(line) => out.push(line),
                        None => continue,
                    }
                }
            }
            self.label(p, &w, host.forge, ops, false)?;
            if text(&w, "status") != "running" {
                seen = without(&seen, &[&k]);
                continue;
            }
            if !pid_of(w.get("pid")).is_some_and(|n| ops.alive(n)) {
                let max = self.config_or_default(p).limits.restart_max;
                if let Some(back) = self.lost_back(p, &k, &w, max, host)? {
                    if back {
                        self.rejoin(p, &k, ops)?;
                        out.push(format!("{k}: died, back in the queue"));
                    }
                    continue;
                }
                let why = crate::result::DIED;
                let (end, why) = crate::result::ended(&w, why, &self.in_runs(p, host.forge));
                if self.stop_attempt(p, &w, end, &why, host)? {
                    self.label(p, &self.record(p, &k), host.forge, ops, true)?;
                }
                out.push(format!("{k}: died"));
                continue;
            }
            out.extend(self.quiet(p, &w, &mut seen, now, host, ops)?);
        }
        let mono = self.clock.mono().unwrap_or(0.0);
        let pass = vec![
            ("wall".into(), Value::Num(py_float(now))),
            ("mono".into(), Value::Num(py_float(mono))),
        ];
        seen.set("_pass", Value::Obj(pass));
        out.extend(self.ask_dead(p, &mut seen, now, host.forge)?);
        self.save(&wf, &seen)?;
        let mut repos: Vec<String> = self
            .workers(p)?
            .iter()
            .filter(|w| {
                let live =
                    matches!(text(w, "status"), "running" | "queued") || truthy(w, "waits_main");
                !text(w, "repo").is_empty() && live
            })
            .map(|w| text(w, "repo").to_string())
            .collect();
        repos.sort();
        repos.dedup();
        if !repos.is_empty() {
            ops.main_health(p, &repos);
        }
        let runner = self.pipeline(p).worker;
        out.extend(ops.ship_held(p, runner.first().map_or("", String::as_str)));
        let review = self.config_or_default(p).review;
        if review.loop_on {
            out.extend(self.review_pass(p, host.forge, review.max_rounds.into())?);
        }
        out.extend(self.advance(p, host, ops)?);
        out.extend(self.schedules_due(p, now, ops)?);
        out.extend(self.wake_pass(p, ops)?);
        out.extend(self.coordinator_done(p, ops)?);
        self.status(p, host.forge, lead)?;
        Ok(out)
    }

    fn label(
        &self,
        p: &str,
        w: &Value,
        forge: &dyn crate::queue::Forge,
        ops: &dyn Ops,
        reaped: bool,
    ) -> io::Result<()> {
        let key = text(w, "key");
        if !crate::result::finished(w) || !slug(key, 81) {
            return Ok(());
        }
        let card = format!("{p}/cards/{key}");
        if !self.exists(&format!("{card}.md")) && !self.exists(&format!("{card}.events.jsonl")) {
            return Ok(());
        }
        let events = self.events(p, key);
        if crate::result::label_of(w, &events).is_some() {
            return Ok(());
        }
        let (label, why) =
            crate::result::outcome_label(w, &self.in_runs(p, forge), &events, ops, reaped);
        let data = vec![
            ("label", Value::str(label)),
            ("why", Value::str(&why)),
            ("task_id", get_or_null(w, "task_id")),
            ("dispatch", get_or_null(w, "dispatch")),
            ("attempt", get_or_null(w, "attempt")),
        ];
        self.journal_event(p, key, "outcome_label", "squad", Value::Null, data)?;
        Ok(())
    }

    fn slept(&self, p: &str, seen: &mut Value, now: f64) -> io::Result<()> {
        let last = seen.get("_pass").cloned().unwrap_or(Value::Null);
        *seen = without(seen, &["_pass"]);
        let num = |k| {
            last.get(k)
                .filter(|v| matches!(v, Value::Num(_)))
                .and_then(Value::as_f64)
        };
        let (Some(wall), Some(was), Some(mono)) = (num("wall"), num("mono"), self.clock.mono())
        else {
            return Ok(());
        };
        let gap = if mono >= was {
            (now - wall) - (mono - was)
        } else {
            0.0
        };
        if gap < self.config_or_default(p).limits.sleep_min_seconds {
            return Ok(());
        }
        for w in self.workers(p)? {
            let lf = format!("{p}/leases/{}.json", text(&w, "key"));
            let mut lease = fence::read(&self.store, &lf);
            if text(&w, "status") == "running" && truthy(&lease, "until") {
                lease.set(
                    "until",
                    Value::str(&iso(iso_epoch(text(&lease, "until")) + gap)),
                );
                self.save(&lf, &lease)?;
            }
        }
        if let Value::Obj(m) = seen {
            for (_, v) in m.iter_mut() {
                if let Some(at) = v
                    .get("at")
                    .filter(|a| matches!(a, Value::Num(_)))
                    .and_then(Value::as_f64)
                {
                    v.set("at", Value::Num(py_float(at + gap)));
                }
            }
        }
        Ok(())
    }

    pub fn watch_more(&self, p: &str) -> io::Result<bool> {
        let marker = !self.text_of(&format!("{p}/lead-session")).trim().is_empty();
        let busy = self.workers(p)?.iter().any(|w| {
            let s = text(w, "status");
            s == "running" || s == "waits_owner" && (truthy(w, "mr_url") || truthy(w, "waits_main"))
        });
        let c = fence::read(&self.store, &format!("{p}/coordinator.json"));
        let live = truthy(&c, "session") && !truthy(&c, "ended");
        let sched = truthy(
            &fence::read(&self.store, &format!("{p}/schedules.json")),
            "items",
        );
        let queued = self
            .queue(p)
            .iter()
            .any(|e| !["after", "waits_owner", "start"].contains(&e.kind.as_str()));
        let waking = self.wake_waits(p);
        Ok(marker || self.open_batch(p)?.is_some() || busy || live || sched || queued || waking)
    }

    fn local_offset(&self, t: f64) -> f64 {
        let st = self.clock.stamp(t);
        let at = |r: std::ops::Range<usize>| st.get(r).unwrap_or("00");
        let local = format!(
            "{}-{}-{}T{}:{}:{}Z",
            at(0..4),
            at(4..6),
            at(6..8),
            at(9..11),
            at(11..13),
            at(13..15)
        );
        crate::epoch(&local).map_or(0.0, |l| l - t.floor())
    }

    fn local_epoch(&self, date: &str, hh: i64, mm: i64) -> Option<f64> {
        let naive = crate::epoch(&format!("{date}T{hh:02}:{mm:02}:00Z"))?;
        let before = self.local_offset(naive - 86400.0);
        let after = self.local_offset(naive + 86400.0);
        let holds = |o: f64| self.local_offset(naive - o) == o;
        Some(
            naive
                - if !holds(before) && holds(after) {
                    after
                } else {
                    before
                },
        )
    }

    pub fn when(&self, spec: &str, now: f64) -> Option<f64> {
        let num = |s: &str, lo: usize, hi: usize| {
            (s.len() >= lo && s.len() <= hi && s.bytes().all(|b| b.is_ascii_digit()))
                .then(|| s.parse::<i64>().ok())
                .flatten()
        };
        let unit = |c: char| match c {
            'm' => Some(60.0),
            'h' => Some(3600.0),
            'd' => Some(86400.0),
            _ => None,
        };
        if let Some(u) = spec.chars().last().and_then(unit) {
            if let Some(n) = num(&spec[..spec.len() - 1], 1, 18) {
                return Some(now + n as f64 * u);
            }
        }
        let clock = |s: &str| {
            let (h, m) = s.split_once(':')?;
            let (h, m) = (num(h, 1, 2)?, num(m, 1, 2)?);
            (h < 24 && m < 60).then_some((h, m))
        };
        if let Some((h, m)) = clock(spec) {
            let today = &crate::iso(now + self.local_offset(now))[..10];
            let d = self.local_epoch(today, h, m)?;
            return Some(if d > now {
                d
            } else {
                self.local_epoch(&crate::iso(d + self.local_offset(d) + 86400.0)[..10], h, m)?
            });
        }
        let (day, hm) = match spec.split_once('T') {
            Some((d, t)) => (d, clock(t)?),
            None => (spec, (0, 0)),
        };
        let mut parts = day.split('-');
        let (y, mo, d) = (
            num(parts.next()?, 4, 4)?,
            num(parts.next()?, 1, 2)?,
            num(parts.next()?, 1, 2)?,
        );
        if parts.next().is_some() || !(1..=12).contains(&mo) || d < 1 {
            return None;
        }
        let date = format!("{y:04}-{mo:02}-{d:02}");
        let t = self.local_epoch(&date, hm.0, hm.1)?;
        (crate::iso(t + self.local_offset(t))[..10] == date).then_some(t)
    }

    fn mention_names(said: &str) -> Vec<String> {
        // ponytail: a copy of board.rs's mention scan and member check, private to board.rs; ceiling: one shared pub(crate) check.
        let cs: Vec<char> = said.chars().collect();
        let name_char = |c: &&char| c.is_ascii_lowercase() || c.is_ascii_digit() || **c == '-';
        let (mut out, mut i) = (Vec::new(), 0);
        while i < cs.len() {
            let free = i == 0 || !(cs[i - 1].is_alphanumeric() || "_.@/".contains(cs[i - 1]));
            let first = cs
                .get(i + 1)
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
            if cs[i] != '@' || !free || !first {
                i += 1;
                continue;
            }
            let name: String = cs[i + 1..].iter().take(81).take_while(name_char).collect();
            i += 1 + name.chars().count();
            out.push(name);
        }
        out
    }

    fn unknown_member(&self, p: &str, said: &str) -> Option<String> {
        Self::mention_names(said).into_iter().find(|name| {
            let (kind, rest) = name.split_once('-').unwrap_or((name, ""));
            let known = matches!(name.as_str(), "you" | "owner" | "reviewer" | "ci")
                || matches!(kind, "lead" | "coordinator")
                    && slug(rest, 81)
                    && self.exists(&format!("{rest}/SQUAD.md"))
                || kind == "worker"
                    && slug(rest, 81)
                    && self.exists(&format!("{p}/cards/{rest}.md"));
            !known
        })
    }

    fn project_named(&self, p: &str) -> Result<(), Exit> {
        if self.exists(&format!("{p}/SQUAD.md")) {
            return Ok(());
        }
        Err(Exit(format!(
            "squad: no project {p}: start it with /squad {p}, bin/squad start {p} or bin/squad channel {p}"
        )))
    }

    pub fn snooze(&self, p: &str, t: &str, until: &str, ops: &dyn Ops) -> Result<Value, Exit> {
        self.project_named(p)?;
        if ops.actor() != "owner" {
            return Err(Exit(
                "squad: snooze is the owner's: it shapes their inbox".into(),
            ));
        }
        let known = slug(t, 81)
            && (self.exists(&self.journal(p, t)) || self.exists(&format!("{p}/cards/{t}.md")));
        if !known {
            return Err(Exit(format!("squad: no thread {t} in #{p}")));
        }
        let t = self.thread(p, t);
        let Some(at) = self.when(until, self.clock.now()) else {
            return Err(Exit(
                "squad: snooze until <n>m|h|d, HH:MM or YYYY-MM-DD[THH:MM]".into(),
            ));
        };
        self.locked(&format!("{p}/board.json"), |b| {
            let mut snoozed = or_empty(b.get("snoozed"));
            snoozed.set(&t, Value::str(&iso(at)));
            b.set("snoozed", snoozed);
            Ok(())
        })?;
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("thread".into(), Value::Str(t)),
            ("snoozed".into(), Value::str(&iso(at))),
        ]))
    }

    pub fn schedule(
        &self,
        p: &str,
        action: &str,
        args: &[String],
        ops: &dyn Ops,
    ) -> Result<Value, Exit> {
        self.project_named(p)?;
        let f = format!("{p}/schedules.json");
        match (action, args.first()) {
            ("list", _) => Ok(fence::read(&self.store, &f)
                .get("items")
                .cloned()
                .unwrap_or(Value::Arr(Vec::new()))),
            ("rm", Some(id)) => {
                self.locked(&f, |s| {
                    let mut items = match s.get("items") {
                        Some(Value::Arr(a)) => a.clone(),
                        _ => Vec::new(),
                    };
                    items.retain(|e| text(e, "id") != id);
                    s.set("items", Value::Arr(items));
                    Ok(())
                })?;
                Ok(Value::Obj(vec![
                    ("project".into(), Value::str(p)),
                    ("removed".into(), Value::str(id)),
                ]))
            }
            ("add", _) => self.schedule_add(p, args, ops),
            _ => Err(Exit(
                "usage: bin/squad schedule <project> add <when> <text> | list | rm <id>".into(),
            )),
        }
    }

    fn schedule_add(&self, p: &str, args: &[String], ops: &dyn Ops) -> Result<Value, Exit> {
        let mut words = Vec::new();
        let mut thread = String::new();
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--thread" {
                let Some(t) = it.next() else {
                    return Err(Exit("squad: --thread needs a value".into()));
                };
                thread = t.clone();
            } else {
                words.push(a.as_str());
            }
        }
        let spec = words.join(" ");
        let spec = spec.as_str();
        let who = ops.actor();
        let lead = matches!(who.split('-').next(), Some("lead" | "coordinator"));
        if lead && thread.is_empty() {
            return Err(crate::board::lead_thread(
                ops,
                "squad schedule <p> add <when> <text> --thread <thread> in the thread the task named.",
            ));
        }
        if !thread.is_empty() && !self.known_thread(p, &thread) {
            return Err(Exit(format!("squad: no thread {thread} in #{p}")));
        }
        let bad = || {
            Exit(
                "squad: a schedule is `every <n>m|h|d [HH:MM] <text>`, `in <n>m|h|d <text>` or \
                  `at <HH:MM|YYYY-MM-DD[THH:MM]> <text>`"
                    .into(),
            )
        };
        let spec = spec.trim();
        let now = self.clock.now();
        let w: Vec<&str> = spec.split_whitespace().collect();
        let amount = |s: &str| {
            let u = match s.chars().last()? {
                'm' => 60.0,
                'h' => 3600.0,
                'd' => 86400.0,
                _ => return None,
            };
            let n = &s[..s.len() - 1];
            (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                .then(|| n.parse::<f64>().ok().map(|n| n * u))?
        };
        let rest = |k: usize| {
            let mut s = spec;
            for word in &w[..k] {
                s = s.trim_start()[word.len()..].trim_start();
            }
            s.to_string()
        };
        let clock = |s: &str| {
            let (h, m) = s.split_once(':')?;
            (h.len() <= 2
                && !h.is_empty()
                && m.len() == 2
                && (h.to_owned() + m).bytes().all(|b| b.is_ascii_digit()))
            .then(|| {
                (
                    h.parse::<i64>().unwrap_or(99),
                    m.parse::<i64>().unwrap_or(99),
                )
            })
        };
        let (every, first, said) = match w.as_slice() {
            ["every", n, t, _, ..] if amount(n).is_some() && clock(t).is_some() => {
                let (h, m) = clock(t).unwrap_or((99, 99));
                let first = (h < 24 && m < 60)
                    .then(|| self.when(&format!("{h:02}:{m:02}"), now))
                    .flatten();
                (amount(n), first, rest(3))
            }
            ["every", n, _, ..] if amount(n).is_some() => {
                (amount(n), amount(n).map(|e| now + e), rest(2))
            }
            ["in", n, _, ..] if amount(n).is_some() => (None, amount(n).map(|e| now + e), rest(2)),
            ["at", t, _, ..] => (None, self.when(t, now), rest(2)),
            _ => return Err(bad()),
        };
        let Some(first) = first.filter(|_| every.is_none_or(|e| e >= 60.0)) else {
            return Err(bad());
        };
        if let Some(name) = self.unknown_member(p, &said) {
            return Err(Exit(format!(
                "squad: no member @{name} in #{p}: @you, @lead-<project>, @coordinator-<project>, \
                 @worker-<card>, @reviewer, @ci"
            )));
        }
        let entry = Value::Obj(vec![
            (
                "id".into(),
                Value::Str(format!("s-{}-{}", now as i64, ops.hex4())),
            ),
            ("spec".into(), Value::str(spec)),
            ("text".into(), Value::Str(said)),
            ("actor".into(), Value::Str(ops.actor())),
            (
                "every".into(),
                every.map_or(Value::Null, |e| Value::int(e as i64)),
            ),
            ("next".into(), Value::Str(iso(first))),
            (
                "thread".into(),
                if thread.is_empty() {
                    Value::Null
                } else {
                    Value::Str(thread)
                },
            ),
            ("remind".into(), Value::Bool(false)),
        ]);
        self.locked(&format!("{p}/schedules.json"), |s| {
            let mut items = match s.get("items") {
                Some(Value::Arr(a)) => a.clone(),
                _ => Vec::new(),
            };
            items.push(entry.clone());
            s.set("items", Value::Arr(items));
            Ok(())
        })?;
        ops.watcher(p);
        Ok(entry)
    }

    pub fn next_schedule(&self, p: &str) -> f64 {
        match fence::read(&self.store, &format!("{p}/schedules.json")).get("items") {
            Some(Value::Arr(a)) => a
                .iter()
                .map(|e| iso_epoch(text(e, "next")))
                .fold(f64::INFINITY, f64::min),
            _ => f64::INFINITY,
        }
    }
}

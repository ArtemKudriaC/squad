use crate::config::ChiefRule;
use crate::fence::{self, FenceError, Want};
use crate::journal::{get_or_null, jsonl_lines, obj};
use crate::json::{dumps, parse, Value};
use crate::model::Source;
use crate::ports::Notifier;
use crate::queue::{after, text, Forge};
use crate::{iso, slug, Clock, Engine, Store};
use std::io;

pub const LOG: &str = "chief.jsonl";
const STUCK: [&str; 3] = ["", "stopped", "needs_owner"];
const RETRYABLE: [&str; 2] = ["failed", "unmet"];

fn refuse<T>(why: String) -> io::Result<T> {
    Err(io::Error::new(io::ErrorKind::InvalidInput, why))
}

fn after_line(line: &str) -> bool {
    line.split_once(':')
        .is_some_and(|(k, _)| k.trim() == "after")
}

fn front_end(lines: &[&str]) -> usize {
    match lines.first() {
        Some(&"---") => (1..lines.len()).find(|&i| lines[i] == "---").unwrap_or(1),
        _ => 0,
    }
}

fn join(lines: &[String], had: &str) -> String {
    let mut s = lines.join("\n");
    if had.ends_with('\n') {
        s.push('\n');
    }
    s
}

fn queue_file<S: Store>(store: &S, qf: &str) -> Vec<Value> {
    match store.read(qf).map(|b| parse(&String::from_utf8_lossy(&b))) {
        Ok(Ok(Value::Arr(a))) => a,
        _ => Vec::new(),
    }
}

fn shown(status: &str) -> &str {
    if status.is_empty() {
        "no record"
    } else {
        status
    }
}

struct Act {
    changed: String,
    undo: String,
    keep: Vec<(&'static str, Value)>,
}

impl<S: Store, C: Clock> Engine<S, C> {
    fn chief_log(&self) -> io::Result<Vec<Value>> {
        match self.store.read(LOG) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            r => Ok(jsonl_lines(&r?)),
        }
    }

    fn chief_append(&self, line: &Value) -> io::Result<()> {
        let row = dumps(line, None);
        self.store.append(LOG, &mut |had| {
            let torn = !had.is_empty() && !had.ends_with(b"\n");
            format!("{}{row}\n", if torn { "\n" } else { "" }).into_bytes()
        })
    }

    pub fn chief_act(
        &self,
        rules: &[ChiefRule],
        item: &Value,
        forge: &dyn Forge,
    ) -> io::Result<Option<String>> {
        let (p, k) = (text(item, "project"), text(item, "card"));
        if rules.is_empty() || !slug(p, 61) || !slug(k, 81) {
            return Ok(None);
        }
        let mine = |r: &&ChiefRule| r.project == p && (r.card.is_empty() || r.card == k);
        let ask_forge = rules
            .iter()
            .filter(mine)
            .any(|r| r.kind == "requeue-after-merged");
        let merged: Vec<String> = match self.card(p, k).filter(|_| ask_forge) {
            Some(c) => after(&c)
                .filter(|a| self.merged_in(p, a, forge))
                .map(String::from)
                .collect(),
            None => Vec::new(),
        };
        let _log = self.store.lock(LOG)?;
        let _run = self.store.lock(&format!("{p}/run"))?;
        let log = self.chief_log()?;
        for r in rules.iter().filter(mine) {
            let act = match r.kind.as_str() {
                "requeue-after-merged" => self.requeue_after_merged(p, k, r, &merged)?,
                "drop-after-cancelled" => self.drop_after_cancelled(p, k)?,
                "retry-flaky" => self.retry_flaky(p, k, r, &log)?,
                _ => None,
            };
            let Some(act) = act else { continue };
            let n = log
                .iter()
                .filter_map(|v| text(v, "id").strip_prefix('c')?.parse::<u64>().ok())
                .max()
                .unwrap_or(0);
            let id = format!("c{}", n + 1);
            let mut line = obj();
            for (key, v) in [
                ("id", id.as_str()),
                ("ts", &iso(self.clock.now())),
                ("rule", &r.id),
                ("kind", &r.kind),
                ("item", text(item, "id")),
                ("card", &format!("{p}/{k}")),
                ("changed", &act.changed),
                ("undo", &act.undo.replace("<id>", &id)),
            ] {
                line.set(key, Value::str(v));
            }
            for (key, v) in act.keep {
                line.set(key, v);
            }
            self.chief_append(&line)?;
            return Ok(Some(id));
        }
        Ok(None)
    }

    fn requeue_after_merged(
        &self,
        p: &str,
        k: &str,
        r: &ChiefRule,
        merged: &[String],
    ) -> io::Result<Option<Act>> {
        let Some(card) = self.card(p, k) else {
            return Ok(None);
        };
        let names: Vec<&str> = after(&card).collect();
        let stuck = STUCK.contains(&text(&self.record(p, k), "status"))
            && !self.queue(p).iter().any(|e| e.key == k)
            && !names.is_empty()
            && names.iter().all(|a| merged.iter().any(|m| m == a));
        if !stuck {
            return Ok(None);
        }
        let why = format!("chief rule {}: after {} merged", r.id, names.join(", "));
        self.chief_queue(p, k, &why)
    }

    fn retry_flaky(
        &self,
        p: &str,
        k: &str,
        r: &ChiefRule,
        log: &[Value],
    ) -> io::Result<Option<Act>> {
        let rec = self.record(p, k);
        let flaky = rec.get("flaky").cloned().unwrap_or_else(obj);
        let suite = text(&flaky, "suite");
        let card = format!("{p}/{k}");
        let undone = |id: &str| {
            log.iter()
                .any(|l| text(l, "id") == id && l.get("undone").is_some())
        };
        let retried = log.iter().any(|l| {
            text(l, "kind") == "retry-flaky"
                && text(l, "card") == card
                && text(l, "suite") == suite
                && !undone(text(l, "id"))
        });
        let fits = RETRYABLE.contains(&text(&rec, "status"))
            && !suite.is_empty()
            && text(&flaky, "branch") == "failed"
            && text(&flaky, "alone") == "passed";
        let queued = self.queue(p).iter().any(|e| e.key == k);
        if !fits || retried || queued {
            return Ok(None);
        }
        let why = format!(
            "chief rule {}: retry once, suite {suite} failed on the branch and passed alone",
            r.id
        );
        let act = self.chief_queue(p, k, &why)?;
        Ok(act.map(|mut a| {
            a.keep.push(("suite", Value::str(suite)));
            a
        }))
    }

    fn chief_queue(&self, p: &str, k: &str, why: &str) -> io::Result<Option<Act>> {
        let card = self.card(p, k);
        let filled = |key| {
            card.as_ref()
                .and_then(|c| c.get(key))
                .is_some_and(|v| !v.is_empty())
        };
        if !filled("repo") || !filled("title") {
            return Ok(None);
        }
        let wf = format!("{p}/workers/{k}.json");
        let now = iso(self.clock.now());
        let before = match self.store.read(&wf) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            r => Some(String::from_utf8_lossy(&r?).into_owned()),
        };
        let was = self.record(p, k);
        if before.is_some() && !was.truthy() {
            return Ok(None);
        }
        let status = text(&was, "status").to_string();
        if before.is_some() {
            let mut data = was.clone();
            if let Value::Obj(m) = &mut data {
                m.retain(|(key, _)| key != "finished");
            }
            for (key, v) in [
                ("status", Value::str("queued")),
                ("hold", Value::str("chief")),
                ("reason", Value::str(why)),
                ("prior_status", Value::str(&status)),
                ("prior_reason", Value::str(text(&was, "reason"))),
                ("pid", Value::Null),
                ("queued_at", Value::str(&now)),
            ] {
                data.set(key, v);
            }
            let mine = |key: &'static str| (key, Want::Is(get_or_null(&was, key)));
            let fence = [mine("status"), mine("dispatch"), mine("attempt")];
            match fence::put(&self.store, &wf, data, &fence) {
                Err(FenceError::Refused(_)) => return Ok(None),
                Err(FenceError::Io(e)) => return Err(e),
                Ok(_) => {}
            }
        } else {
            let qf = format!("{p}/queue.json");
            let mut q = queue_file(&self.store, &qf);
            q.push(Value::Obj(vec![
                ("project".into(), Value::str(p)),
                ("key".into(), Value::str(k)),
                ("priority".into(), Value::int(0)),
                ("queued_at".into(), Value::str(&now)),
                (
                    "blocker".into(),
                    Value::Obj(vec![
                        ("kind".into(), Value::str("chief")),
                        ("text".into(), Value::str(why)),
                    ]),
                ),
            ]));
            self.store
                .write(&qf, dumps(&Value::Arr(q), Some(1)).as_bytes())?;
        }
        let was = shown(&status);
        Ok(Some(Act {
            changed: format!("{k} queued again (was {was}); {why}"),
            undo: format!(
                "squad undo <id> takes {k} out of the queue and puts back its record ({was})"
            ),
            keep: vec![
                ("queued_at", Value::str(&now)),
                ("before", before.map_or(Value::Null, Value::Str)),
            ],
        }))
    }

    fn drop_after_cancelled(&self, p: &str, k: &str) -> io::Result<Option<Act>> {
        let Some(card) = self.card(p, k) else {
            return Ok(None);
        };
        let cancelled = |a: &str| {
            self.after_record(p, a)
                .is_ok_and(|w| text(&w, "status") == "cancelled")
        };
        let (gone, kept): (Vec<&str>, Vec<&str>) = after(&card).partition(|a| cancelled(a));
        if gone.is_empty() {
            return Ok(None);
        }
        let cf = format!("{p}/cards/{k}.md");
        let raw = String::from_utf8_lossy(&self.store.read(&cf)?).into_owned();
        let refs: Vec<&str> = raw.lines().collect();
        let mut lines: Vec<String> = refs.iter().map(|l| l.to_string()).collect();
        let Some(at) = (0..front_end(&refs)).rev().find(|&i| after_line(refs[i])) else {
            return Ok(None);
        };
        let old = lines[at].clone();
        let new = if kept.is_empty() {
            lines.remove(at);
            Value::Null
        } else {
            lines[at] = format!("after: {}", kept.join(", "));
            Value::str(&lines[at])
        };
        self.store.write(&cf, join(&lines, &raw).as_bytes())?;
        let gone = gone.join(", ");
        let changed = match &new {
            Value::Str(n) => format!("{k}: `{old}` became `{n}` ({gone} cancelled)"),
            _ => format!("{k}: dropped `{old}` ({gone} cancelled)"),
        };
        Ok(Some(Act {
            changed,
            undo: format!("squad undo <id> puts `{old}` back in {cf}"),
            keep: vec![
                ("line", Value::int(at as i64)),
                ("old", Value::Str(old)),
                ("new", new),
            ],
        }))
    }

    pub fn chief_undo(&self, id: &str) -> io::Result<String> {
        let _log = self.store.lock(LOG)?;
        let log = self.chief_log()?;
        let is = |l: &&Value, key: &str| text(l, "id") == id && l.get(key).is_some();
        let Some(act) = log.iter().find(|l| is(l, "rule")) else {
            return refuse(format!("no chief action {id}"));
        };
        if let Some(u) = log.iter().find(|l| is(l, "undone")) {
            return refuse(format!("{id} is already undone ({})", text(u, "ts")));
        }
        let Some((p, k)) = text(act, "card").split_once('/') else {
            return refuse(format!("{id} names no card"));
        };
        let _run = self.store.lock(&format!("{p}/run"))?;
        let done = match text(act, "kind") {
            "drop-after-cancelled" => self.undo_after(id, p, k, act)?,
            _ => self.undo_queue(id, p, k, act)?,
        };
        let mut line = obj();
        line.set("id", Value::str(id));
        line.set("ts", Value::str(&iso(self.clock.now())));
        line.set("undone", Value::str(&done));
        self.chief_append(&line)?;
        Ok(format!("undone {id}: {done}"))
    }

    fn undo_queue(&self, id: &str, p: &str, k: &str, act: &Value) -> io::Result<String> {
        let wf = format!("{p}/workers/{k}.json");
        let _rec = self.store.lock(&wf)?;
        let rec = self.record(p, k);
        let at = text(act, "queued_at");
        let qf = format!("{p}/queue.json");
        let mut q = queue_file(&self.store, &qf);
        let moved = || {
            let now = match text(&rec, "status") {
                "" => "out of the queue",
                s => s,
            };
            refuse(format!("{id}: {k} moved on ({now}); nothing to undo"))
        };
        match act.get("before") {
            Some(Value::Str(before)) => {
                if text(&rec, "status") != "queued" || text(&rec, "queued_at") != at {
                    return moved();
                }
                self.store.write(&wf, before.as_bytes())?;
            }
            _ => {
                let ours = q
                    .iter()
                    .any(|e| text(e, "key") == k && text(e, "queued_at") == at);
                if rec.truthy() || !ours {
                    return moved();
                }
            }
        }
        if q.iter().any(|e| text(e, "key") == k) {
            q.retain(|e| text(e, "key") != k);
            self.store
                .write(&qf, dumps(&Value::Arr(q), Some(1)).as_bytes())?;
        }
        Ok(format!("{k} is out of the queue, its record as before"))
    }

    fn undo_after(&self, id: &str, p: &str, k: &str, act: &Value) -> io::Result<String> {
        let cf = format!("{p}/cards/{k}.md");
        let raw = match self.store.read(&cf) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return refuse(format!("{id}: no {cf}; nothing to undo"))
            }
            Err(e) => return Err(e),
        };
        let refs: Vec<&str> = raw.lines().collect();
        let mut lines: Vec<String> = refs.iter().map(|l| l.to_string()).collect();
        let end = front_end(&refs);
        let Some(at) = act.get("line").and_then(Value::as_f64).map(|n| n as usize) else {
            return refuse(format!(
                "{id}: its log line has no line number; nothing to undo"
            ));
        };
        let old = text(act, "old").to_string();
        let new = act.get("new").and_then(Value::as_str);
        let ours = match new {
            Some(n) => at < end && lines[at] == n,
            None => end > 0 && at <= end && !refs[..end].iter().any(|l| after_line(l)),
        };
        if !ours {
            return refuse(format!(
                "{id}: the after: line of {cf} changed since; nothing to undo"
            ));
        }
        match new {
            Some(_) => lines[at] = old.clone(),
            None => lines.insert(at, old.clone()),
        }
        self.store.write(&cf, join(&lines, &raw).as_bytes())?;
        Ok(format!("`{old}` is back in {cf}"))
    }
}

pub const OWNER_LIST: &str = "chief-owner.txt";
pub const EVERY_MIN: u32 = 15;
pub const NOTHING: &str = "needs-you: nothing open";

pub struct Chief<'a> {
    pub rules: &'a [ChiefRule],
    pub forge: &'a dyn Fn(&str) -> Box<dyn Forge>,
    pub notify: &'a dyn Notifier,
    pub to: Source,
}

#[derive(Debug, Default, PartialEq)]
pub struct Pass {
    pub applied: Vec<String>,
    pub list: String,
    pub sent: bool,
    pub errors: Vec<String>,
}

pub fn owner_line(i: &Value) -> String {
    let card = match text(i, "card") {
        "" => String::new(),
        c => format!(" {c}"),
    };
    let rec = match text(i, "default") {
        "" => "no recommendation",
        d => d,
    };
    let (id, p, q) = (text(i, "id"), text(i, "project"), text(i, "question"));
    let (q, rec) = (one_line(q), one_line(rec));
    format!("{id} {p}{card}: {q} | lead recommends: {rec}")
}

pub fn one_line(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn chief_pass(&self, c: &Chief) -> io::Result<Pass> {
        let mut pass = Pass::default();
        let mut left = Vec::new();
        let groups = match self.needs_you()? {
            Value::Arr(g) => g,
            _ => Vec::new(),
        };
        let items = groups.iter().filter_map(|g| match g.get("items") {
            Some(Value::Arr(items)) => Some(items),
            _ => None,
        });
        for i in items.flatten() {
            let forge = (c.forge)(text(i, "project"));
            match self.chief_act(c.rules, i, &*forge) {
                Ok(Some(id)) => {
                    if let Err(e) = self.chief_close(i, &id) {
                        pass.errors.push(format!(
                            "{}: {id} applied, item not closed: {e}",
                            text(i, "id")
                        ));
                    }
                    pass.applied.push(id);
                }
                Ok(None) => left.push(owner_line(i)),
                Err(e) => {
                    pass.errors.push(format!("{}: {e}", text(i, "id")));
                    left.push(owner_line(i));
                }
            }
        }
        pass.list = match left.is_empty() {
            true => NOTHING.to_string(),
            false => left.join("\n"),
        };
        let last = match self.store.read(OWNER_LIST) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            r => Some(r?),
        };
        let fresh = match &last {
            Some(b) => b.as_slice() != pass.list.as_bytes(),
            None => !left.is_empty(),
        };
        if fresh {
            match c.notify.reply(&c.to, &pass.list) {
                Ok(()) => {
                    self.store.write(OWNER_LIST, pass.list.as_bytes())?;
                    pass.sent = true;
                }
                Err(e) => pass.errors.push(format!("owner list not sent: {e}")),
            }
        }
        Ok(pass)
    }

    fn chief_close(&self, i: &Value, id: &str) -> io::Result<()> {
        let _lock = self.store.lock(crate::feed::FEED)?;
        let since = text(i, "ts");
        let lines = self.feed()?;
        let last = lines
            .iter()
            .rev()
            .filter(|l| text(l, "ts").is_empty() || text(l, "ts") >= since)
            .find(|l| text(l, "id") == text(i, "id") && l.get("status").is_some());
        if last.is_some_and(|l| text(l, "status") != "open") {
            return Ok(());
        }
        let mut line = obj();
        for (k, s) in [
            ("id", text(i, "id")),
            ("ts", &iso(self.clock.now())),
            ("project", text(i, "project")),
            ("card", text(i, "card")),
            ("status", "resolved"),
            ("surface", "chief"),
            ("chief", id),
        ] {
            line.set(k, Value::str(s));
        }
        self.append_feed(&line)
    }

    pub fn chief_loop(
        &self,
        c: &Chief,
        every_min: u32,
        rounds: Option<u64>,
        out: &mut dyn FnMut(io::Result<Pass>),
    ) {
        let mut n = 0;
        loop {
            out(self.chief_pass(c));
            n += 1;
            if rounds.is_some_and(|r| n >= r) {
                return;
            }
            self.clock.sleep(f64::from(every_min) * 60.0);
        }
    }
}

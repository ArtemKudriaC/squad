use crate::fence;
use crate::json::{parse, Value};
use crate::queue::{start_order, text, Forge, DIGEST_WAIT_SEC, LEFT_THE_QUEUE};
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
const ACTIVE: [&str; 2] = ["running", "stopping"];
const OWNER: [&str; 2] = ["waits_owner", "needs_owner"];
const ON_OWNER: [&str; 3] = ["waits_owner", "stalled", "failed"];
const PYTHON_FIELDS: [&str; 8] = [
    "key", "repo", "status", "session", "task_id", "mr_url", "risk", "reason",
];
pub const EMPTY: &str = "no card runs, waits in the queue or waits for the owner";

fn or_null(s: &str) -> Value {
    if s.is_empty() {
        Value::Null
    } else {
        Value::str(s)
    }
}

pub fn waited(secs: i64) -> String {
    let m = secs / 60;
    if m < 60 {
        format!("{m}m")
    } else {
        format!("{}h{:02}m", m / 60, m % 60)
    }
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn status(&self, p: &str, forge: &dyn Forge) -> io::Result<Value> {
        let now = self.clock.now();
        let workers: Vec<(String, Value)> = self
            .store
            .list(&format!("{p}/workers"))?
            .iter()
            .filter_map(|f| f.strip_suffix(".json"))
            .map(|k| (k.to_string(), self.record(p, k)))
            .collect();
        let seen = fence::read(&self.store, &format!("{p}/watch.json"));
        let row = |key: &str, w: &Value, section: &str| {
            let mut r = Value::Obj(Vec::new());
            for k in PYTHON_FIELDS {
                r.set(k, w.get(k).cloned().unwrap_or(Value::Null));
            }
            r.set("key", Value::str(key));
            r.set("proof", w.get("proof").cloned().unwrap_or(Value::Null));
            let title = self.card(p, key);
            r.set(
                "title",
                or_null(title.as_ref().and_then(|c| c.get("title")).unwrap_or("")),
            );
            r.set("started", w.get("started").cloned().unwrap_or(Value::Null));
            let at = seen
                .get(key)
                .and_then(|s| s.get("at"))
                .and_then(Value::as_f64);
            r.set(
                "last_progress",
                at.map_or(Value::Null, |t| Value::str(&iso(t))),
            );
            r.set("step", self.step(w, forge));
            for k in ["finished", "queued_at"] {
                r.set(k, w.get(k).cloned().unwrap_or(Value::Null));
            }
            r.set("lease_until", self.lease_until(p, key, w));
            r.set("queue_id", or_null(&queue_id(p, key, w)));
            r.set("batch", Value::Null);
            r.set("thread", Value::str(&self.thread(p, key)));
            r.set("outcome", or_null(&self.outcome(p, key, w)));
            r.set("section", Value::str(section));
            for k in ["position", "blocker", "waited_sec", "waited"] {
                r.set(k, Value::Null);
            }
            r.set("over_2h", Value::Bool(false));
            r
        };
        let of = |key: &str| {
            workers
                .iter()
                .find(|(k, _)| k == key)
                .map_or(Value::Obj(Vec::new()), |(_, w)| w.clone())
        };
        let mut running: Vec<&(String, Value)> = workers
            .iter()
            .filter(|(_, w)| ACTIVE.contains(&text(w, "status")))
            .collect();
        running.sort_by(|a, b| text(&a.1, "started").cmp(text(&b.1, "started")));
        let mut rows: Vec<Value> = running.iter().map(|(k, w)| row(k, w, "running")).collect();

        let mut q = self.queue(p);
        q.retain(|e| {
            !LEFT_THE_QUEUE.contains(&text(&of(&e.key), "status"))
                && self.card(p, &e.key).is_some()
                && !self.owner_blocked(p, &e.key, &e.queued_at)
        });
        start_order(&mut q);
        let mut listed = Vec::new();
        q.retain(|e| {
            let first = !listed.contains(&e.key);
            listed.push(e.key.clone());
            first
        });
        for (i, e) in q.iter().enumerate() {
            let mut r = row(&e.key, &of(&e.key), "queued");
            if text(&r, "status").is_empty() {
                r.set("status", Value::str("queued"));
            }
            r.set("step", Value::Null);
            r.set("queued_at", Value::str(&e.queued_at));
            r.set("reason", or_null(&e.text));
            r.set("position", Value::int(i as i64 + 1));
            r.set(
                "blocker",
                Value::Obj(vec![
                    ("kind".into(), Value::str(&e.kind)),
                    ("text".into(), Value::str(&e.text)),
                ]),
            );
            if let Some(t) = epoch(&e.queued_at) {
                let secs = (now - t).max(0.0) as i64;
                r.set("waited_sec", Value::int(secs));
                r.set("waited", Value::str(&waited(secs)));
                r.set("over_2h", Value::Bool(secs as f64 >= DIGEST_WAIT_SEC));
            }
            rows.push(r);
        }

        let mut owner: Vec<&(String, Value)> = workers
            .iter()
            .filter(|(_, w)| OWNER.contains(&text(w, "status")))
            .collect();
        owner.sort_by(|a, b| text(&a.1, "finished").cmp(text(&b.1, "finished")));
        rows.extend(owner.iter().map(|(k, w)| row(k, w, "owner")));

        let queued: Vec<&str> = q.iter().map(|e| e.key.as_str()).collect();
        rows.extend(
            workers
                .iter()
                .filter(|(k, w)| {
                    let s = text(w, "status");
                    !ACTIVE.contains(&s) && !OWNER.contains(&s) && !queued.contains(&k.as_str())
                })
                .map(|(k, w)| row(k, w, "other")),
        );

        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("updated".into(), Value::str(&iso(now))),
            ("workers".into(), Value::Arr(rows)),
            (
                "waiting_on_owner".into(),
                Value::int(waiting_on_owner(&workers)),
            ),
        ]))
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

    fn thread(&self, p: &str, key: &str) -> String {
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
        let since = epoch(since).unwrap_or(0.0);
        let journal = self
            .store
            .read(&format!("{p}/cards/{key}.events.jsonl"))
            .unwrap_or_default();
        let last = String::from_utf8_lossy(&journal)
            .lines()
            .filter_map(|l| parse(l).ok())
            .rfind(|e| {
                text(e, "type") == "outcome" && epoch(text(e, "ts")).unwrap_or(0.0) >= since
            });
        match last {
            Some(e) if slug(key, 81) => text(&e, "outcome").to_string(),
            _ => match text(w, "status") {
                "done" | "waits_owner" => "complete",
                "failed" | "stalled" => "fail",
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

fn queue_id(p: &str, key: &str, w: &Value) -> String {
    let status = text(w, "status");
    let mr = text(w, "mr_url");
    // ponytail: the merge request number is the URL's last digits; Python asks the Forge adapter's mr-ref.
    let number: String = mr
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
        .unwrap_or("")
        .to_string();
    if status == "waits_owner" && !mr.is_empty() {
        format!("{}:mr-{number}", text(w, "repo"))
    } else if status == "stalled" || status == "failed" && text(w, "task_id").is_empty() {
        format!("{p}:worker-{key}")
    } else {
        String::new()
    }
}

fn waiting_on_owner(workers: &[(String, Value)]) -> i64 {
    let mut latest: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    for (key, w) in workers {
        let card = match text(w, "thread") {
            "" => key.as_str(),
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

fn lineage(key: &str) -> &str {
    match key.rfind("-r") {
        Some(i) if i + 2 < key.len() && key[i + 2..].bytes().all(|c| c.is_ascii_digit()) => {
            &key[..i]
        }
        _ => key,
    }
}

pub fn status_text(v: &Value) -> String {
    let s = |r: &Value, k: &str| text(r, k).to_string();
    let rows = match v.get("workers") {
        Some(Value::Arr(a)) => a.as_slice(),
        _ => &[],
    };
    if rows.is_empty() {
        return format!("{}: {EMPTY}\n", s(v, "project"));
    }
    let none = |t: String| if t.is_empty() { "none".to_string() } else { t };
    let mut out = String::new();
    for r in rows {
        let line = match text(r, "section") {
            "running" => {
                let step = r.get("step").filter(|st| **st != Value::Null).map_or(
                    "none".to_string(),
                    |st| {
                        format!(
                            "{} {}/{}",
                            s(st, "name"),
                            st.get("n").and_then(Value::as_f64).unwrap_or(0.0) as i64,
                            st.get("of").and_then(Value::as_f64).unwrap_or(0.0) as i64
                        )
                    },
                );
                format!(
                    "{}: {}, step {step}, started {}, last progress {}",
                    s(r, "status"),
                    s(r, "key"),
                    none(s(r, "started")),
                    none(s(r, "last_progress"))
                )
            }
            "queued" => {
                let b = r.get("blocker").cloned().unwrap_or(Value::Null);
                let why = match text(&b, "text") {
                    "" => "waits for the next tick",
                    t => t,
                };
                format!(
                    "queued {}: {}, waited {}{}, {}: {why}",
                    r.get("position").and_then(Value::as_f64).unwrap_or(0.0) as i64,
                    s(r, "key"),
                    match s(r, "waited") {
                        w if w.is_empty() => "unknown".to_string(),
                        w => w,
                    },
                    if r.get("over_2h") == Some(&Value::Bool(true)) {
                        ", over 2 hours"
                    } else {
                        ""
                    },
                    s(&b, "kind"),
                )
            }
            _ => {
                let mut l = format!("{}: {}", s(r, "status"), s(r, "key"));
                for t in [s(r, "reason"), s(r, "mr_url")] {
                    if !t.is_empty() {
                        l.push_str(", ");
                        l.push_str(&t);
                    }
                }
                l
            }
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

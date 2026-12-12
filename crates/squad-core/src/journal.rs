use crate::fence;
use crate::json::{dumps, parse, Value};
use crate::queue::text;
use crate::{epoch, iso, slug, Clock, Engine, Store};
use std::io;

const MR_PATH: &str = "/-/merge_requests/";
pub const THREAD_DIRS: [&str; 2] = ["cards", "threads"];

pub fn obj() -> Value {
    Value::Obj(Vec::new())
}

pub fn get_or_null(v: &Value, k: &str) -> Value {
    v.get(k).cloned().unwrap_or(Value::Null)
}

pub fn or_empty(v: Option<&Value>) -> Value {
    match v {
        Some(v @ Value::Obj(_)) => v.clone(),
        _ => obj(),
    }
}

pub fn is_int(v: &Value) -> bool {
    matches!(v, Value::Num(t) if t.bytes().all(|c| c.is_ascii_digit() || c == b'-'))
}

pub fn int_of(v: Option<&Value>) -> i64 {
    match v {
        Some(v) if is_int(v) => v.as_f64().unwrap_or(0.0) as i64,
        _ => 0,
    }
}

pub fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn iso_epoch(s: &str) -> f64 {
    let head = chars(s, 19);
    epoch(&format!("{head}Z")).unwrap_or(0.0)
}

pub fn jsonl(bytes: &[u8]) -> Vec<Value> {
    let text = String::from_utf8_lossy(bytes);
    let rows: Result<Vec<Value>, String> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(parse)
        .collect();
    rows.unwrap_or_default()
}

pub fn count_lines(bytes: &[u8]) -> usize {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count()
}

pub fn jsonl_lines(bytes: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(bytes)
        .lines()
        .filter_map(|l| parse(l).ok())
        .filter(|v| matches!(v, Value::Obj(_)))
        .collect()
}

pub fn first_line(text: &str, n: usize) -> String {
    for line in text.lines() {
        let heading = line.starts_with('#');
        let line = line.trim().trim_start_matches('#').trim();
        if !line.is_empty() && line != "---" && (heading || !chars(line, 20).contains(':')) {
            return chars(line, n);
        }
    }
    String::new()
}

pub fn apfs_order(name: &str) -> u64 {
    let mut crc: u32 = 0xffff_ffff;
    for c in name.to_lowercase().chars() {
        for b in (c as u32).to_le_bytes() {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = (crc >> 1) ^ if crc & 1 == 1 { 0x82F6_3B78 } else { 0 };
            }
        }
    }
    (u64::from(crc & 0x3f_ffff) << 10) | (name.len() as u64 + 1)
}

pub fn resolved(evs: &[Value]) -> bool {
    evs.iter()
        .rev()
        .find(|e| matches!(text(e, "type"), "resolve" | "reopen"))
        .is_some_and(|e| text(e, "type") == "resolve")
}

pub fn brief(e: &Value) -> Value {
    let mut b = obj();
    for k in ["n", "ts", "actor", "type"] {
        b.set(k, get_or_null(e, k));
    }
    b.set("text", Value::str(&chars(text(e, "text"), 200)));
    b
}

pub fn mr_links(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = s[i..].find("http").map(|a| i + a) {
        let rest = &s[at..];
        let after = ["https://", "http://"]
            .iter()
            .find(|p| rest.starts_with(*p))
            .map(|p| p.len());
        let Some(scheme) = after else {
            i = at + 4;
            continue;
        };
        let word_end = rest[scheme..]
            .find(char::is_whitespace)
            .map_or(rest.len(), |e| scheme + e);
        let word = &rest[..word_end];
        let mut from = scheme + 1;
        let mut found = None;
        while let Some(m) = word
            .get(from..)
            .and_then(|w| w.find(MR_PATH))
            .map(|m| from + m)
        {
            let digits = word[m + MR_PATH.len()..]
                .bytes()
                .take_while(u8::is_ascii_digit)
                .count();
            if digits > 0 {
                found = Some(m + MR_PATH.len() + digits);
                break;
            }
            from = m + 1;
        }
        match found {
            Some(end) => {
                out.push(word[..end].to_string());
                i = at + end;
            }
            None => i = at + 4,
        }
    }
    out
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn exists(&self, path: &str) -> bool {
        self.store.read(path).is_ok()
    }

    pub fn text_of(&self, path: &str) -> String {
        String::from_utf8_lossy(&self.store.read(path).unwrap_or_default()).into_owned()
    }

    pub fn workers(&self, p: &str) -> io::Result<Vec<Value>> {
        Ok(self
            .store
            .list(&format!("{p}/workers"))?
            .iter()
            .filter(|f| f.ends_with(".json"))
            .map(|f| fence::read(&self.store, &format!("{p}/workers/{f}")))
            .filter(Value::truthy)
            .collect())
    }

    pub fn locked(
        &self,
        path: &str,
        change: impl FnOnce(&mut Value) -> io::Result<()>,
    ) -> io::Result<()> {
        let _lock = self.store.lock(path)?;
        let mut data = fence::read(&self.store, path);
        change(&mut data)?;
        let now = dumps(&data, Some(1));
        // A file that already holds these bytes is not rewritten: each write ends in a full disk flush, and
        // `squad status` calls this once per worker.
        if self.store.read(path).is_ok_and(|b| b == now.as_bytes()) {
            return Ok(());
        }
        self.store.write(path, now.as_bytes())
    }

    pub fn carded(&self, p: &str, k: &str) -> bool {
        slug(k, 81) && self.exists(&format!("{p}/cards/{k}.md"))
    }

    pub(crate) fn lead_file(&self, p: &str) -> Option<String> {
        let raw = self.store.read(&format!("{p}/lead-thread")).ok()?;
        let id = String::from_utf8_lossy(&raw).trim().to_string();
        let b = id.as_bytes();
        let plain = !b.is_empty()
            && b.len() <= 81
            && b[0].is_ascii_alphanumeric()
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-');
        plain.then_some(id)
    }

    fn adoptable(&self, p: &str) -> Option<String> {
        let mut rows: Vec<(String, String)> = self
            .thread_rows(p)
            .ok()?
            .iter()
            .filter(|r| !r.get("card").is_some_and(Value::truthy))
            .filter(|r| !r.get("resolved").is_some_and(Value::truthy))
            .map(|r| (text(r, "created").to_string(), text(r, "id").to_string()))
            .collect();
        rows.sort();
        rows.into_iter().next().map(|(_, id)| id)
    }

    pub fn lead_thread_peek(&self, p: &str) -> Option<String> {
        self.lead_file(p).or_else(|| self.adoptable(p))
    }

    pub fn lead_thread(&self, p: &str) -> io::Result<(String, bool)> {
        if let Some(id) = self.lead_file(p) {
            return Ok((id, false));
        }
        let _lock = self.store.lock(&format!("{p}/lead-thread"))?;
        if let Some(id) = self.lead_file(p) {
            return Ok((id, false));
        }
        let id = self.adoptable(p).unwrap_or_else(|| "lead".to_string());
        self.store
            .write(&format!("{p}/lead-thread"), format!("{id}\n").as_bytes())?;
        Ok((id, true))
    }

    pub fn known_thread(&self, p: &str, t: &str) -> bool {
        if self.lead_file(p).as_deref() == Some(t) {
            return true;
        }
        if slug(t, 81) {
            return self.exists(&self.journal(p, t)) || self.exists(&format!("{p}/cards/{t}.md"));
        }
        let b = t.as_bytes();
        let plain = !b.is_empty()
            && b.len() <= 81
            && b[0].is_ascii_alphanumeric()
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-');
        plain
            && self
                .store
                .list(&format!("{p}/threads"))
                .is_ok_and(|names| names.iter().any(|n| *n == format!("{t}.events.jsonl")))
    }

    pub fn reopen_if_resolved(&self, p: &str, t: &str, who: &str) -> io::Result<()> {
        if resolved(&self.events(p, t)) {
            self.event(p, t, "reopen", who, Value::Null, Vec::new())?;
        }
        Ok(())
    }

    pub fn journal(&self, p: &str, t: &str) -> String {
        let t = self.thread(p, t);
        let card = format!("{p}/cards/{t}");
        if self.exists(&format!("{card}.md")) || self.exists(&format!("{card}.events.jsonl")) {
            format!("{card}.events.jsonl")
        } else {
            format!("{p}/threads/{t}.events.jsonl")
        }
    }

    pub fn events(&self, p: &str, t: &str) -> Vec<Value> {
        jsonl(&self.store.read(&self.journal(p, t)).unwrap_or_default())
    }

    pub fn threads(&self, p: &str) -> io::Result<Vec<(String, String)>> {
        self.threads_with(p, true)
    }

    fn threads_with(&self, p: &str, fold: bool) -> io::Result<Vec<(String, String)>> {
        let mut out: Vec<(String, String)> = Vec::new();
        for d in THREAD_DIRS {
            let mut names = self.store.list(&format!("{p}/{d}"))?;
            names.sort_by_key(|n| apfs_order(n));
            for name in names {
                let Some(t) = name.strip_suffix(".events.jsonl") else {
                    continue;
                };
                let f = format!("{p}/{d}/{name}");
                if fold && d == "cards" && self.thread(p, t) != t {
                    self.fold(p, t, &f)?;
                } else if let Some(slot) = out.iter_mut().find(|(have, _)| have == t) {
                    slot.1 = f;
                } else {
                    out.push((t.to_string(), f));
                }
            }
        }
        Ok(out)
    }

    fn fold(&self, p: &str, t: &str, f: &str) -> io::Result<()> {
        let root = self.thread(p, t);
        let readable = |b: &Vec<u8>| !jsonl(b).is_empty() || count_lines(b) == 0;
        let Some(mine) = self.store.read(f).ok().filter(readable) else {
            return Ok(());
        };
        self.store.append(&self.journal(p, t), &mut |have| {
            let have_n = count_lines(have);
            let mut done: Vec<(String, Value)> = Vec::new();
            for e in jsonl_lines(have) {
                if let Some(Value::Arr(from)) = e.get("folded_from") {
                    let key = dumps(&Value::Arr(from.clone()), None);
                    done.push((key, get_or_null(&e, "n")));
                }
            }
            let folded_key = |n: &Value| dumps(&Value::Arr(vec![Value::str(t), n.clone()]), None);
            let mut moved: Vec<(String, Value)> = Vec::new();
            for (k, m) in &done {
                if let Ok(Value::Arr(from)) = parse(k) {
                    if from.first().and_then(Value::as_str) == Some(t) {
                        let n = from.get(1).cloned().unwrap_or(Value::Null);
                        moved.push((dumps(&n, None), m.clone()));
                    }
                }
            }
            let mut rows: Vec<Value> = Vec::new();
            for e in jsonl(&mine) {
                let n = get_or_null(&e, "n");
                if done.iter().any(|(k, _)| *k == folded_key(&n)) {
                    continue;
                }
                let at = Value::int((have_n + rows.len() + 1) as i64);
                let key = dumps(&n, None);
                match moved.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = at.clone(),
                    None => moved.push((key, at.clone())),
                }
                let mut row = e.clone();
                row.set("n", at);
                row.set("thread", Value::str(&root));
                row.set("folded_from", Value::Arr(vec![Value::str(t), n]));
                rows.push(row);
            }
            let mut out = String::new();
            for mut e in rows {
                if let Some(target) = e.get("target").filter(|v| is_int(v)) {
                    let key = dumps(target, None);
                    if let Some((_, m)) = moved.iter().find(|(k, _)| *k == key) {
                        e.set("target", m.clone());
                    }
                }
                out.push_str(&dumps(&e, None));
                out.push('\n');
            }
            out.into_bytes()
        })?;
        self.store.take(f)?;
        Ok(())
    }

    pub fn journal_event(
        &self,
        p: &str,
        t: &str,
        kind: &str,
        who: &str,
        said: Value,
        data: Vec<(&str, Value)>,
    ) -> io::Result<i64> {
        Ok(int_of(self.event(p, t, kind, who, said, data)?.get("n")))
    }

    pub fn event(
        &self,
        p: &str,
        t: &str,
        kind: &str,
        who: &str,
        said: Value,
        data: Vec<(&str, Value)>,
    ) -> io::Result<Value> {
        let t = self.thread(p, t);
        let ts = iso(self.clock.now());
        let (mut n, mut made) = (0, Value::Null);
        self.store.append(&self.journal(p, &t), &mut |have| {
            n = count_lines(have) as i64 + 1;
            let mut ev = Value::Obj(vec![
                ("n".into(), Value::int(n)),
                ("ts".into(), Value::str(&ts)),
                ("thread".into(), Value::str(&t)),
                ("actor".into(), Value::str(who)),
                ("type".into(), Value::str(kind)),
            ]);
            if said != Value::Null {
                ev.set("text", said.clone());
            }
            for (k, v) in &data {
                let empty = match v {
                    Value::Null => true,
                    Value::Arr(a) => a.is_empty(),
                    Value::Obj(m) => m.is_empty(),
                    _ => false,
                };
                if !empty {
                    ev.set(k, v.clone());
                }
            }
            let line = format!("{}\n", dumps(&ev, None)).into_bytes();
            made = ev;
            line
        })?;
        if who != "squad" {
            self.locked(&format!("{p}/reads.json"), |r| {
                let mut mine = or_empty(r.get(who));
                let was = int_of(mine.get(&t));
                mine.set(&t, Value::int(n.max(was)));
                r.set(who, mine);
                Ok(())
            })?;
        }
        Ok(made)
    }

    pub fn card_from(&self, p: &str, key: &str) -> Option<String> {
        let from = self.card(p, key)?.get("from")?.to_string();
        from.split(' ')
            .next_back()
            .filter(|s| !s.is_empty())
            .map(String::from)
    }

    pub fn thread_rows(&self, p: &str) -> io::Result<Vec<Value>> {
        let reads = fence::read(&self.store, &format!("{p}/reads.json"));
        let owner = or_empty(reads.get("owner"));
        let mut out = Vec::new();
        for (t, f) in self.threads(p)? {
            let evs = jsonl(&self.store.read(&f).unwrap_or_default());
            let Some(last) = evs.last() else {
                continue;
            };
            let card = f.starts_with(&format!("{p}/cards/"));
            let first = evs
                .iter()
                .find(|e| text(e, "type") == "message")
                .unwrap_or(&evs[0]);
            let link = evs
                .iter()
                .find_map(|e| e.get("link").filter(|l| l.truthy()).cloned())
                .unwrap_or(Value::Null);
            let mut title = String::new();
            if card {
                let card_file = format!("{p}/cards/{t}.md");
                title = self
                    .card(p, &t)
                    .and_then(|c| c.get("title").map(String::from))
                    .unwrap_or_default();
                if title.is_empty() {
                    title = first_line(&self.text_of(&card_file), 100);
                }
            }
            if title.is_empty() {
                title = chars(text(first, "text").split('\n').next().unwrap_or(""), 100);
            }
            if title.is_empty() {
                title = t.clone();
            }
            let mut read_by = obj();
            if let Value::Obj(m) = &reads {
                for (a, c) in m {
                    if let Some(n) = c.get(&t).filter(|_| matches!(c, Value::Obj(_))) {
                        read_by.set(a, n.clone());
                    }
                }
            }
            let unread = (evs.len() as i64 - int_of(owner.get(&t))).max(0);
            let from = if card {
                self.card_from(p, &t)
                    .map_or(Value::Null, |s| Value::str(&s))
            } else {
                Value::Null
            };
            out.push(Value::Obj(vec![
                ("id".into(), Value::str(&t)),
                ("card".into(), Value::Bool(card)),
                ("from".into(), from),
                ("title".into(), Value::str(&title)),
                ("created".into(), get_or_null(&evs[0], "ts")),
                ("updated".into(), get_or_null(last, "ts")),
                ("events".into(), Value::int(evs.len() as i64)),
                ("unread".into(), Value::int(unread)),
                ("resolved".into(), Value::Bool(resolved(&evs))),
                ("link".into(), link),
                ("read_by".into(), read_by),
                ("last".into(), brief(last)),
            ]));
        }
        out.sort_by(|a, b| text(b, "updated").cmp(text(a, "updated")));
        out.truncate(200);
        Ok(out)
    }

    pub fn inbox_items(&self, p: &str) -> io::Result<Vec<Value>> {
        // ponytail: `ask` feeds needs-you only; the status inbox keeps its published shape.
        Ok(self
            .inbox_items_with(p, true)?
            .into_iter()
            .map(|i| match i {
                Value::Obj(kv) => Value::Obj(kv.into_iter().filter(|(k, _)| k != "ask").collect()),
                v => v,
            })
            .collect())
    }

    pub(crate) fn inbox_items_with(&self, p: &str, fold: bool) -> io::Result<Vec<Value>> {
        let now = self.clock.now();
        let reads = fence::read(&self.store, &format!("{p}/reads.json"));
        let board = fence::read(&self.store, &format!("{p}/board.json"));
        let mut decided: Vec<(String, Value)> = Vec::new();
        for d in jsonl(&self.store.read("decisions.jsonl").unwrap_or_default()) {
            let id = dumps(&get_or_null(&d, "id"), None);
            match decided.iter_mut().find(|(k, _)| *k == id) {
                Some(slot) => slot.1 = d,
                None => decided.push((id, d)),
            }
        }
        let merged: Vec<String> = self
            .workers(p)?
            .iter()
            .filter(|w| text(w, "status") == "done" && !text(w, "mr_url").is_empty())
            .map(|w| text(w, "mr_url").to_string())
            .collect();
        let snoozed = or_empty(board.get("snoozed"));
        let settled_at = or_empty(board.get("settled"));
        let owner = or_empty(reads.get("owner"));
        let mut out = Vec::new();
        for (t, f) in self.threads_with(p, fold)? {
            let evs = jsonl(&self.store.read(&f).unwrap_or_default());
            if evs.is_empty() || resolved(&evs) || iso_epoch(text(&snoozed, &t)) > now {
                continue;
            }
            let settled = (int_of(settled_at.get(&t)).max(0) as usize).min(evs.len());
            let read_to = (int_of(owner.get(&t)).max(settled as i64) as usize).min(evs.len());
            let new = &evs[read_to..];
            let ends: Vec<&Value> = evs[settled..]
                .iter()
                .filter(|e| text(e, "type") == "outcome")
                .collect();
            let mentions_owner = |e: &Value| match e.get("mentions") {
                Some(Value::Arr(a)) => a.iter().any(|m| m.as_str() == Some("owner")),
                _ => false,
            };
            // ponytail: a decision@1 settled by a later in-thread `decision` is no ask, as Engine::unanswered reads it.
            let settled_here = |e: &Value| {
                let id = e.get("data").map_or("", |d| text(d, "id"));
                text(e, "schema") == "decision@1"
                    && !id.is_empty()
                    && evs.iter().any(|d| {
                        text(d, "type") == "decision"
                            && text(d, "id") == id
                            && int_of(d.get("n")) > int_of(e.get("n"))
                    })
            };
            let asks: Vec<&Value> = new
                .iter()
                .filter(|e| {
                    mentions_owner(e)
                        && text(e, "actor") != "owner"
                        && !settled_here(e)
                        && !(text(e, "type") == "state"
                            && text(e, "text") == "approved by the owner: merged in the forge")
                })
                .collect();
            let unmerged = |e: &&Value| {
                let links = mr_links(text(e, "text"));
                links.is_empty() || links.iter().any(|l| !merged.contains(l))
            };
            let undecided = |e: &Value| {
                let id = e.get("data").map(|d| dumps(&get_or_null(d, "id"), None));
                let at = id
                    .and_then(|id| decided.iter().find(|(k, _)| *k == id))
                    .map_or(0.0, |(_, d)| iso_epoch(text(d, "ts")));
                text(e, "schema") == "decision@1"
                    && at < iso_epoch(text(e, "ts"))
                    && !settled_here(e)
            };
            let (why, ask) = if let Some(e) = ends.last().filter(|e| text(e, "outcome") == "block")
            {
                ("block", *e)
            } else if let Some(e) = asks.iter().rev().find(|e| unmerged(e)) {
                ("mention", *e)
            } else if let Some(e) = evs[settled..].iter().rev().find(|e| undecided(e)) {
                ("decision", e)
            } else {
                continue;
            };
            out.push(Value::Obj(vec![
                ("project".into(), Value::str(p)),
                ("thread".into(), Value::str(&t)),
                (
                    "card".into(),
                    Value::Bool(f.starts_with(&format!("{p}/cards/"))),
                ),
                ("why".into(), Value::str(why)),
                ("unread".into(), Value::int(new.len() as i64)),
                ("last".into(), brief(&evs[evs.len() - 1])),
                ("ask".into(), {
                    let mut b = brief(ask);
                    b.set("text", Value::str(text(ask, "text")));
                    b
                }),
            ]));
        }
        Ok(out)
    }
}

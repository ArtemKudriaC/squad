use crate::cmds::Exit;
use crate::journal::{jsonl_lines, obj};
use crate::json::{dumps, Value};
use crate::queue::{text, Step};
use crate::{iso, slug, Clock, Engine, Store};
use std::io;

pub const FEED: &str = "needs-you.jsonl";
pub const PERMISSION: &str = "permission";
pub const SURFACES: [&str; 3] = ["cli", "cockpit", "chief"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub project: String,
    pub card: String,
    pub session: String,
    pub question: String,
    pub options: Vec<String>,
    pub default: String,
    pub link: String,
    pub kind: String,
    pub thread: String,
    pub actor: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum AskState {
    Open,
    Answered(String),
    Closed(String),
    Missing,
}

fn item(id: String, ts: &str, p: &str, card: &str, question: String) -> Value {
    let mut v = obj();
    for (k, s) in [
        ("id", id.as_str()),
        ("ts", ts),
        ("project", p),
        ("card", card),
    ] {
        v.set(k, Value::str(s));
    }
    v.set("session", Value::str(""));
    v.set("question", Value::Str(question));
    v.set("options", Value::Arr(Vec::new()));
    for k in ["default", "link"] {
        v.set(k, Value::str(""));
    }
    v.set("status", Value::str("open"));
    v
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn ask(&self, a: &Ask) -> io::Result<Value> {
        if !slug(&a.project, 61) || !self.store.is_dir(&a.project) || a.question.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no project {} or an empty question", a.project),
            ));
        }
        if !a.thread.is_empty() && !self.known_thread(&a.project, &a.thread) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("no thread {} in #{}", a.thread, a.project),
            ));
        }
        let _lock = self.store.lock(FEED)?;
        let n = self
            .feed()?
            .iter()
            .filter_map(|v| text(v, "id").strip_prefix('q')?.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        let mut line = item(
            format!("q{}", n + 1),
            &iso(self.clock.now()),
            &a.project,
            &a.card,
            a.question.trim().to_string(),
        );
        line.set("session", Value::str(&a.session));
        let options = a.options.iter().map(|o| Value::str(o)).collect();
        line.set("options", Value::Arr(options));
        line.set("default", Value::str(&a.default));
        line.set("link", Value::str(&a.link));
        if !a.kind.is_empty() {
            line.set("kind", Value::str(&a.kind));
        }
        if !a.thread.is_empty() {
            line.set("thread", Value::str(&a.thread));
            let mut offer = obj();
            offer.set("id", Value::str(text(&line, "id")));
            offer.set("options", line.get("options").cloned().unwrap_or_else(obj));
            offer.set("default", Value::str(&a.default));
            self.reopen_if_resolved(&a.project, &a.thread, &a.actor)?;
            self.event(
                &a.project,
                &a.thread,
                "message",
                &a.actor,
                Value::Str(a.question.trim().to_string()),
                vec![
                    ("mentions", Value::Arr(vec![Value::str("owner")])),
                    ("ask", offer),
                ],
            )?;
        }
        self.append_feed(&line)?;
        Ok(line)
    }

    pub(crate) fn append_feed(&self, line: &Value) -> io::Result<()> {
        let row = dumps(line, None);
        self.store.append(FEED, &mut |had| {
            let torn = !had.is_empty() && !had.ends_with(b"\n");
            format!("{}{row}\n", if torn { "\n" } else { "" }).into_bytes()
        })
    }

    pub fn answer(&self, id: &str, words: &str, surface: &str) -> Result<Value, Exit> {
        self.answer_as(id, words, surface, false)
    }

    pub fn answer_as(
        &self,
        id: &str,
        words: &str,
        surface: &str,
        agent: bool,
    ) -> Result<Value, Exit> {
        let _lock = self.store.lock(FEED)?;
        let groups = match self.needs_you()? {
            Value::Arr(groups) => groups,
            _ => Vec::new(),
        };
        let open = groups
            .iter()
            .filter_map(|g| match g.get("items") {
                Some(Value::Arr(items)) => Some(items),
                _ => None,
            })
            .flatten()
            .find(|i| text(i, "id") == id);
        let Some(item) = open else {
            let lines = self.feed()?;
            let closed = lines
                .iter()
                .rev()
                .find(|l| text(l, "id") == id && l.get("status").is_some())
                .map(|l| text(l, "status"))
                .filter(|s| *s != "open");
            return Err(Exit(match closed {
                Some(s) => format!("squad: answer: {id} is already {s}"),
                None => format!("squad: answer: no feed item {id}"),
            }));
        };
        if agent && text(item, "kind") == PERMISSION {
            return Err(Exit(
                "squad: answer: only the owner answers a permission ask; an agent may not".into(),
            ));
        }
        let (p, card) = (text(item, "project"), text(item, "card"));
        let now = self.clock.now();
        let safe: String = id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let inbox = format!("{p}/inbox/{}-answer-{safe}.md", self.clock.stamp(now));
        self.store.write(&inbox, words.as_bytes())?;
        let thread = text(item, "thread");
        if !thread.is_empty() && self.known_thread(p, thread) {
            self.reopen_if_resolved(p, thread, "owner")?;
            self.event(
                p,
                thread,
                "message",
                "owner",
                Value::str(words),
                vec![("answers", Value::str(id))],
            )?;
        }
        let mut line = obj();
        for (k, s) in [
            ("id", id),
            ("ts", &iso(now)),
            ("project", p),
            ("card", card),
            ("status", "answered"),
            ("surface", surface),
            ("answer", words),
        ] {
            line.set(k, Value::str(s));
        }
        self.append_feed(&line)?;
        line.set("inbox", Value::Str(inbox));
        Ok(line)
    }

    pub fn ask_state(&self, id: &str) -> io::Result<AskState> {
        let lines = self.feed()?;
        if !lines
            .iter()
            .any(|l| text(l, "id") == id && l.get("question").is_some())
        {
            return Ok(AskState::Missing);
        }
        let closed = lines
            .iter()
            .rev()
            .find(|l| text(l, "id") == id && l.get("status").is_some());
        Ok(
            match closed.map(|l| (text(l, "status"), text(l, "answer"))) {
                None | Some(("open", _)) => AskState::Open,
                Some(("answered", said)) => AskState::Answered(said.to_string()),
                Some((other, _)) => AskState::Closed(other.to_string()),
            },
        )
    }

    pub(crate) fn feed(&self) -> io::Result<Vec<Value>> {
        match self.store.read(FEED) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            r => Ok(jsonl_lines(&r?)),
        }
    }

    fn card_terminal(&self, p: &str, card: &str) -> bool {
        if p.is_empty() || card.is_empty() {
            return false;
        }
        let w = crate::fence::read(&self.store, &format!("{p}/workers/{card}.json"));
        matches!(text(&w, "status"), "done" | "cancelled")
    }

    pub fn needs_you(&self) -> io::Result<Value> {
        let lines = self.feed()?;
        let mut items: Vec<Value> = Vec::new();
        for l in &lines {
            let id = text(l, "id");
            let new = !id.is_empty() && !items.iter().any(|i| text(i, "id") == id);
            if l.get("question").is_some() && new {
                items.push(l.clone());
            }
        }
        let status = |i: &Value| {
            let (id, since) = (text(i, "id"), text(i, "ts"));
            lines
                .iter()
                .rev()
                .filter(|l| text(l, "ts").is_empty() || text(l, "ts") >= since)
                .find(|l| text(l, "id") == id && l.get("status").is_some())
                .map_or("open", |l| text(l, "status"))
        };
        items.retain(|i| {
            status(i) == "open" && !self.card_terminal(text(i, "project"), text(i, "card"))
        });
        for p in self.store.list("")? {
            if !self.store.is_dir(&p) {
                continue;
            }
            for t in self.inbox_items_with(&p, false)? {
                let last = t
                    .get("ask")
                    .or_else(|| t.get("last"))
                    .cloned()
                    .unwrap_or_else(obj);
                let thread = text(&t, "thread");
                let card = if t.get("card").is_some_and(Value::truthy) {
                    thread
                } else {
                    ""
                };
                let q = format!("{}: {}", text(&t, "why"), text(&last, "text"));
                let id = format!("thread:{p}/{thread}");
                items.push(item(id, text(&last, "ts"), &p, card, q));
            }
            let asked = |key: &str, items: &[Value]| {
                items
                    .iter()
                    .any(|i| text(i, "project") == p && text(i, "card") == key)
            };
            for e in self.digest(&p) {
                if asked(&e.key, &items) {
                    continue;
                }
                let (id, at, key) = (
                    format!("queue:{p}/{}", e.key),
                    e.queued_at.clone(),
                    e.key.clone(),
                );
                items.push(item(id, &at, &p, &key, Step::Waiting(e).to_string()));
            }
        }
        items.retain(|i| {
            status(i) == "open" && !self.card_terminal(text(i, "project"), text(i, "card"))
        });
        items.sort_by(|a, b| text(a, "ts").cmp(text(b, "ts")));
        let mut groups: Vec<(String, Vec<Value>)> = Vec::new();
        for i in items {
            let p = text(&i, "project").to_string();
            match groups.iter_mut().find(|(have, _)| *have == p) {
                Some((_, g)) => g.push(i),
                None => groups.push((p, vec![i])),
            }
        }
        let groups = groups.into_iter().map(|(p, g)| {
            Value::Obj(vec![
                ("project".into(), Value::Str(p)),
                ("items".into(), Value::Arr(g)),
            ])
        });
        Ok(Value::Arr(groups.collect()))
    }
}

pub fn needs_you_text(groups: &Value) -> String {
    let Value::Arr(groups) = groups else {
        return String::new();
    };
    if groups.is_empty() {
        return "needs-you: nothing open".into();
    }
    let mut out = Vec::new();
    for g in groups {
        out.push(text(g, "project").to_string());
        let Some(Value::Arr(items)) = g.get("items") else {
            continue;
        };
        for i in items {
            let card = match text(i, "card") {
                "" => String::new(),
                c => format!(" {c}:"),
            };
            let (id, ts, q) = (text(i, "id"), text(i, "ts"), text(i, "question"));
            out.push(format!("  {id} {ts}{card} {q}"));
            if let Some(Value::Arr(o)) = i.get("options").filter(|o| o.truthy()) {
                let o: Vec<&str> = o.iter().filter_map(Value::as_str).collect();
                let d = match text(i, "default") {
                    "" => String::new(),
                    d => format!(" (default: {d})"),
                };
                out.push(format!("    options: {}{d}", o.join(" | ")));
            }
            if !text(i, "link").is_empty() {
                out.push(format!("    {}", text(i, "link")));
            }
        }
    }
    out.join("\n")
}

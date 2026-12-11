//! Writing and reading cards for an app: `squad card new | edit | archive | rm | list | show`.
//! A live card is `<p>/cards/<key>.md`; an archived one is `<p>/cards/archive/<key>.md`, which no card listing reads
//! (they all take `*.md` names of `cards/` itself).

use crate::card::{Card, EFFORTS};
use crate::fence;
use crate::json::Value;
use crate::{slug, Clock, Engine, Store};

type R<T> = Result<T, String>;

fn live(p: &str, key: &str) -> String {
    format!("{p}/cards/{key}.md")
}

fn shelf(p: &str, key: &str) -> String {
    format!("{p}/cards/archive/{key}.md")
}

fn io<T>(r: std::io::Result<T>) -> R<T> {
    r.map_err(|e| format!("card store: {e}"))
}

/// A key from a title: lower-case words joined by `-`, at most 60 characters.
pub fn key_from_title(title: &str) -> String {
    let mut key = String::new();
    for c in title.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_alphanumeric() {
            key.push(c);
        } else if !key.is_empty() && !key.ends_with('-') {
            key.push('-');
        }
    }
    key.truncate(60);
    key.trim_end_matches('-').to_string()
}

fn jira_key(k: &str) -> bool {
    let Some((project, n)) = k.rsplit_once('-') else {
        return false;
    };
    project.starts_with(|c: char| c.is_ascii_uppercase())
        && project
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        && !n.is_empty()
        && n.bytes().all(|b| b.is_ascii_digit())
}

fn check(k: &str, v: &str) -> R<()> {
    if v.contains(['\n', '\r']) {
        return Err(format!("{k}: one line only"));
    }
    let bad = |why: &str| Err(format!("{k}: {why}"));
    match k {
        "title" if v.trim().is_empty() => bad("a card needs a title"),
        "effort" if !v.is_empty() && !EFFORTS.contains(&v) => {
            bad(&format!("one of {}", EFFORTS.join(", ")))
        }
        "priority" if !v.is_empty() && v.parse::<i64>().is_err() => bad("a whole number"),
        "jira" if !v.is_empty() && !jira_key(v) => bad("an issue key such as ABC-123"),
        "after"
            if v.split(|c: char| c.is_whitespace() || c == ',')
                .any(|a| !a.is_empty() && !a.contains(':') && !slug(a, 81)) =>
        {
            bad("card keys separated by commas")
        }
        _ => Ok(()),
    }
}

fn object(p: &str, key: &str, archived: bool, text: &str) -> R<Value> {
    let card = Card::parse(text).ok_or(format!("{p}/{key}: no front matter block"))?;
    let path = if archived {
        shelf(p, key)
    } else {
        live(p, key)
    };
    Ok(Value::Obj(vec![
        ("project".into(), Value::str(p)),
        ("key".into(), Value::str(key)),
        ("path".into(), Value::str(&path)),
        ("archived".into(), Value::Bool(archived)),
        (
            "fields".into(),
            Value::Obj(
                card.meta
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::str(v)))
                    .collect(),
            ),
        ),
        ("body".into(), Value::str(&card.body)),
    ]))
}

/// Sets, replaces or (empty value) drops each front matter line in `text`; every other byte stays.
fn set_fields(text: &str, fields: &[(String, String)]) -> Option<String> {
    let rest = text.strip_prefix("---\n")?;
    let end = rest.find("\n---\n")?;
    let head = &rest[..end];
    let mut lines: Vec<Option<String>> = match head.is_empty() {
        true => Vec::new(),
        false => head.split('\n').map(|l| Some(l.to_string())).collect(),
    };
    for (k, v) in fields {
        let at: Vec<usize> = (0..lines.len())
            .filter(|&i| {
                lines[i]
                    .as_deref()
                    .and_then(|l| l.split_once(':'))
                    .is_some_and(|(have, _)| have.trim() == k)
            })
            .collect();
        let line = (!v.is_empty()).then(|| format!("{k}: {v}"));
        match at.split_last() {
            Some((&last, early)) => {
                for &i in early {
                    lines[i] = None;
                }
                lines[last] = line;
            }
            None => lines.extend(line.map(Some)),
        }
    }
    let mut out = String::from("---\n");
    for l in lines.into_iter().flatten() {
        out.push_str(&l);
        out.push('\n');
    }
    out.push_str(&rest[end + 1..]);
    Some(out)
}

impl<S: Store, C: Clock> Engine<S, C> {
    fn card_text(&self, path: &str) -> Option<String> {
        self.store
            .read(path)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn card_target(&self, p: &str, key: &str) -> R<()> {
        if !slug(p, 61) || !self.store.is_dir(p) {
            return Err(format!("no project {p}"));
        }
        if !slug(key, 81) {
            return Err(format!(
                "{key}: a card key is lower-case letters, digits and -, up to 81 characters"
            ));
        }
        Ok(())
    }

    fn card_not_running(&self, p: &str, key: &str) -> R<()> {
        let w = fence::read(&self.store, &format!("{p}/workers/{key}.json"));
        match w.get("status").and_then(Value::as_str) {
            Some(s @ ("running" | "stopping")) => Err(format!(
                "{p}/{key} has a worker that is {s}; stop it first (squad end {p} {key} ...)"
            )),
            _ => Ok(()),
        }
    }

    /// A new card; `key` falls back to the title's.
    pub fn card_new(
        &self,
        p: &str,
        key: Option<&str>,
        fields: &[(String, String)],
        body: &str,
    ) -> R<Value> {
        let title = fields
            .iter()
            .find(|(k, _)| k == "title")
            .map_or("", |f| &f.1);
        let key = key.map_or_else(|| key_from_title(title), String::from);
        self.card_target(p, &key).map_err(|e| {
            if key.is_empty() {
                "no key can come from this title; pass --key".into()
            } else {
                e
            }
        })?;
        for (k, v) in fields {
            check(k, v)?;
        }
        check("title", title)?;
        let _lock = io(self.store.lock(&format!("{p}/cards")))?;
        let taken = [
            live(p, &key),
            shelf(p, &key),
            format!("{p}/workers/{key}.json"),
        ];
        if let Some(t) = taken.iter().find(|t| self.store.read(t).is_ok()) {
            return Err(format!("{key} is taken: {t} exists"));
        }
        let mut text = String::from("---\n");
        for (k, v) in fields.iter().filter(|(_, v)| !v.is_empty()) {
            text.push_str(&format!("{k}: {v}\n"));
        }
        text.push_str("---\n");
        text.push_str(body);
        if !body.is_empty() && !body.ends_with('\n') {
            text.push('\n');
        }
        io(self.store.write(&live(p, &key), text.as_bytes()))?;
        object(p, &key, false, &text)
    }

    /// Changes only `fields` (an empty value drops the field) and, when given, the body.
    pub fn card_edit(
        &self,
        p: &str,
        key: &str,
        fields: &[(String, String)],
        body: Option<&str>,
    ) -> R<Value> {
        self.card_target(p, key)?;
        for (k, v) in fields {
            check(k, v)?;
        }
        if fields.is_empty() && body.is_none() {
            return Err("nothing to change: give a field or --body-file".into());
        }
        let _lock = io(self.store.lock(&format!("{p}/cards")))?;
        let path = live(p, key);
        let Some(text) = self.card_text(&path) else {
            let why = if self.store.read(&shelf(p, key)).is_ok() {
                " (it is archived)"
            } else {
                ""
            };
            return Err(format!("no {path}{why}"));
        };
        self.card_not_running(p, key)?;
        let mut out = set_fields(&text, fields).ok_or(format!("{path}: no front matter block"))?;
        if let Some(b) = body {
            let head = out.len() - Card::parse(&out).map_or(0, |c| c.body.len());
            out.truncate(head);
            out.push_str(b);
            if !b.is_empty() && !b.ends_with('\n') {
                out.push('\n');
            }
        }
        if Card::parse(&out).and_then(|c| c.get("title").map(str::is_empty)) != Some(false) {
            return Err("title: a card needs a title".into());
        }
        io(self.store.write(&path, out.as_bytes()))?;
        object(p, key, false, &out)
    }

    /// Moves a live card to the archive shelf; no queue or listing reads it there.
    pub fn card_archive(&self, p: &str, key: &str) -> R<Value> {
        self.card_target(p, key)?;
        let _lock = io(self.store.lock(&format!("{p}/cards")))?;
        let path = live(p, key);
        let Some(text) = self.card_text(&path) else {
            return Err(format!("no {path}"));
        };
        self.card_not_running(p, key)?;
        if self.store.read(&shelf(p, key)).is_ok() {
            return Err(format!("{} already exists", shelf(p, key)));
        }
        let shown = object(p, key, true, &text)?;
        io(self.store.write(&shelf(p, key), text.as_bytes()))?;
        io(self.store.take(&path))?;
        Ok(shown)
    }

    /// Deletes a card, live first, else archived.
    pub fn card_rm(&self, p: &str, key: &str) -> R<Value> {
        self.card_target(p, key)?;
        let _lock = io(self.store.lock(&format!("{p}/cards")))?;
        let archived = self.store.read(&live(p, key)).is_err();
        let path = if archived {
            shelf(p, key)
        } else {
            live(p, key)
        };
        if self.store.read(&path).is_err() {
            return Err(format!("no card {p}/{key}"));
        }
        self.card_not_running(p, key)?;
        io(self.store.take(&path))?;
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("key".into(), Value::str(key)),
            ("path".into(), Value::str(&path)),
            ("archived".into(), Value::Bool(archived)),
            ("removed".into(), Value::Bool(true)),
        ]))
    }

    /// One card, live before archived.
    pub fn card_show(&self, p: &str, key: &str) -> R<Value> {
        self.card_target(p, key)?;
        for archived in [false, true] {
            let path = if archived {
                shelf(p, key)
            } else {
                live(p, key)
            };
            if let Some(text) = self.card_text(&path) {
                return object(p, key, archived, &text);
            }
        }
        Err(format!("no card {p}/{key}"))
    }

    /// Cards by key: `live`, `archived` or both.
    pub fn card_list(&self, p: &str, live_too: bool, archived_too: bool) -> R<Value> {
        self.card_target(p, "x")?;
        let mut cards = Vec::new();
        for (on, archived) in [(live_too, false), (archived_too, true)] {
            if !on {
                continue;
            }
            let dir = match archived {
                true => format!("{p}/cards/archive"),
                false => format!("{p}/cards"),
            };
            for name in io(self.store.list(&dir))? {
                let Some(key) = name.strip_suffix(".md").filter(|k| slug(k, 81)) else {
                    continue;
                };
                let path = format!("{dir}/{name}");
                if let Some(v) = self
                    .card_text(&path)
                    .and_then(|t| object(p, key, archived, &t).ok())
                {
                    cards.push(v);
                }
            }
        }
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("cards".into(), Value::Arr(cards)),
        ]))
    }
}

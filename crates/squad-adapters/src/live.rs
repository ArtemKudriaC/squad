use crate::lead::transcript_path;
use crate::secrets::scrub;
use squad_core::json::{parse, Value};
use squad_core::{slug, Clock, Engine, Store};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const TAIL_BYTES: u64 = 512 * 1024;
const MAX_STEPS: usize = 50;
const MAX_TEXT: usize = 8000;

fn tail(path: &Path) -> Option<(String, bool)> {
    let mut f = File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let cut = len > TAIL_BYTES;
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))
        .ok()?;
    let mut raw = Vec::new();
    f.take(TAIL_BYTES).read_to_end(&mut raw).ok()?;
    let text = String::from_utf8_lossy(&raw).into_owned();
    let text = match cut {
        true => text
            .split_once('\n')
            .map_or(String::new(), |(_, r)| r.into()),
        false => text,
    };
    Some((text, cut))
}

fn blocks(entry: &Value) -> Vec<Value> {
    match entry.get("message").and_then(|m| m.get("content")) {
        Some(Value::Arr(a)) => a.clone(),
        Some(Value::Str(s)) => vec![Value::Obj(vec![
            ("type".into(), Value::str("text")),
            ("text".into(), Value::Str(s.clone())),
        ])],
        _ => Vec::new(),
    }
}

fn kind(v: &Value) -> &str {
    v.get("type").and_then(Value::as_str).unwrap_or("")
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).is_some_and(Value::truthy)
}

fn real_user(entry: &Value) -> bool {
    let b = blocks(entry);
    kind(entry) == "user"
        && !flag(entry, "isMeta")
        && b.iter().any(|x| kind(x) == "text")
        && b.iter().all(|x| kind(x) != "tool_result")
}

fn base(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn input<'a>(tool: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .find_map(|k| tool.get("input")?.get(k)?.as_str())
        .unwrap_or("")
}

fn step(tool: &Value) -> String {
    let name = tool.get("name").and_then(Value::as_str).unwrap_or("");
    match name {
        "Bash" => {
            let cmd = input(tool, &["command"]).trim();
            let words: Vec<&str> = cmd.split_whitespace().collect();
            let said = words
                .windows(2)
                .find(|w| base(w[0]) == "squad" && matches!(w[1], "post" | "ask"));
            match said {
                Some(w) if w[1] == "post" => "Posting the reply".into(),
                Some(_) => "Asking the owner".into(),
                None => {
                    let line = cmd.lines().next().unwrap_or("");
                    format!("Running {}", line.chars().take(80).collect::<String>())
                }
            }
        }
        "Read" => format!("Reading {}", base(input(tool, &["file_path", "path"]))),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => format!(
            "Editing {}",
            base(input(tool, &["file_path", "path", "notebook_path"]))
        ),
        "Grep" | "Glob" => format!("Searching {}", input(tool, &["pattern"])),
        "WebSearch" => "Searching the web".into(),
        "WebFetch" => {
            let url = input(tool, &["url"]);
            let host = url.split_once("://").map_or(url, |(_, r)| r);
            format!(
                "Opening {}",
                host.split(['/', '?', '#']).next().unwrap_or("")
            )
        }
        "Agent" | "Task" => "Asking a helper".into(),
        other => format!("Using {other}"),
    }
}

fn empty(p: &str) -> Value {
    Value::Obj(vec![
        ("project".into(), Value::str(p)),
        ("session".into(), Value::Null),
        ("turn".into(), Value::Null),
        ("started".into(), Value::Null),
        ("steps".into(), Value::Arr(Vec::new())),
        ("text".into(), Value::str("")),
        ("done".into(), Value::Bool(true)),
    ])
}

fn finished(entry: &Value) -> bool {
    kind(entry) == "assistant"
        && blocks(entry).iter().all(|x| kind(x) != "tool_use")
        && match entry.get("message").and_then(|m| m.get("stop_reason")) {
            Some(Value::Str(s)) => s != "tool_use",
            Some(_) => false,
            None => true,
        }
}

fn stamp(x: &Value) -> String {
    x.get("timestamp")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn lead<S: Store, C: Clock>(e: &Engine<S, C>, p: &str) -> Result<Value, String> {
    if !slug(p, 61) || !e.exists(&format!("{p}/SQUAD.md")) {
        return Err(format!(
            "squad: no project {p}: start it with /squad {p}, bin/squad start {p} or bin/squad channel {p}"
        ));
    }
    let sid = e.text_of(&format!("{p}/lead.id")).trim().to_string();
    let found = (!sid.is_empty())
        .then(|| transcript_path(&sid))
        .flatten()
        .and_then(|path| Some((tail(&path)?, path)));
    let Some(((raw, cut), path)) = found else {
        return Ok(empty(p));
    };
    let session = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parsed: Vec<Value> = raw.lines().filter_map(|l| parse(l).ok()).collect();
    let entries: Vec<&Value> = parsed
        .iter()
        .filter(|x| matches!(kind(x), "user" | "assistant") && !flag(x, "isSidechain"))
        .collect();
    let at = entries.iter().rposition(|x| real_user(x));
    let from = match (at, cut) {
        (Some(i), _) => i,
        (None, true) => 0,
        (None, false) => {
            let mut v = empty(p);
            v.set("session", Value::Str(session));
            return Ok(v);
        }
    };
    let turn = &entries[from..];
    let mut steps = Vec::new();
    let mut said = Vec::new();
    for x in turn.iter().filter(|x| kind(x) == "assistant") {
        for b in blocks(x) {
            match kind(&b) {
                "tool_use" => steps.push(Value::Obj(vec![
                    ("ts".into(), Value::Str(stamp(x))),
                    ("text".into(), Value::Str(scrub(&step(&b)))),
                ])),
                "text" => {
                    let t = b.get("text").and_then(Value::as_str).unwrap_or("").trim();
                    if !t.is_empty() {
                        said.push(t.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    let skip = steps.len().saturating_sub(MAX_STEPS);
    let steps: Vec<Value> = steps.into_iter().skip(skip).collect();
    let text = scrub(&said.join("\n\n"));
    let drop = text.chars().count().saturating_sub(MAX_TEXT);
    let text: String = text.chars().skip(drop).collect();
    let first = turn[0];
    let turn_id = at.map(|_| {
        first
            .get("uuid")
            .and_then(Value::as_str)
            .map_or_else(|| stamp(first), str::to_string)
    });
    let done = turn.last().is_none_or(|x| finished(x));
    Ok(Value::Obj(vec![
        ("project".into(), Value::str(p)),
        ("session".into(), Value::Str(session)),
        ("turn".into(), turn_id.map_or(Value::Null, Value::Str)),
        ("started".into(), Value::Str(stamp(first))),
        ("steps".into(), Value::Arr(steps)),
        ("text".into(), Value::Str(text)),
        ("done".into(), Value::Bool(done)),
    ]))
}

pub fn lead_text(v: &Value) -> String {
    let mut lines: Vec<String> = match v.get("steps") {
        Some(Value::Arr(a)) => a
            .iter()
            .map(|s| {
                s.get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .collect(),
        _ => Vec::new(),
    };
    let text = v.get("text").and_then(Value::as_str).unwrap_or("");
    if !text.is_empty() {
        lines.push(text.to_string());
    }
    lines.join("\n")
}

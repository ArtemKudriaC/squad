use crate::board::mtime;
use crate::lead::transcript_exact;
use crate::secrets::scrub;
use squad_core::json::{parse, Value};
use squad_core::{slug, Clock, Engine, Store};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const TAIL_BYTES: u64 = 512 * 1024;
const MAX_STEPS: usize = 50;
const MAX_TEXT: usize = 8000;
const MAX_STEP: usize = 80;
const STALE_SECS: f64 = 600.0;
const NOT_A_TURN: [&str; 2] = ["Caveat:", "Stop hook feedback:"];
const INTERNAL: [&str; 6] = [
    "Monitor",
    "TaskOutput",
    "TaskStop",
    "ToolSearch",
    "TodoWrite",
    "Skill",
];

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

fn first_text(entry: &Value) -> String {
    blocks(entry)
        .iter()
        .find(|x| kind(x) == "text")
        .and_then(|x| x.get("text").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_default()
}

fn real_user(entry: &Value) -> bool {
    let b = blocks(entry);
    let t = first_text(entry);
    let t = t.trim_start();
    kind(entry) == "user"
        && !flag(entry, "isMeta")
        && !flag(entry, "isCompactSummary")
        && !interrupted(entry)
        && b.iter().any(|x| kind(x) == "text")
        && b.iter().all(|x| kind(x) != "tool_result")
        && !NOT_A_TURN.iter().any(|p| t.starts_with(p))
}

fn interrupted(entry: &Value) -> bool {
    kind(entry) == "user"
        && first_text(entry)
            .trim_start()
            .starts_with("[Request interrupted")
}

fn secret_name(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with(".env")
        || [".pem", ".key", ".p12"].iter().any(|e| n.ends_with(e))
        || ["id_rsa", "id_ed25519", "credential", "secret", "token"]
            .iter()
            .any(|w| n.contains(w))
}

fn file_name(path: &str) -> &str {
    let n = base(path);
    if secret_name(n) {
        "a file"
    } else {
        n
    }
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
            let mut cmd = input(tool, &["command"]).trim();
            while cmd.split_whitespace().next() == Some("cd") {
                match cmd
                    .find("&&")
                    .map(|i| (i, 2))
                    .or(cmd.find(';').map(|i| (i, 1)))
                {
                    Some((i, n)) => cmd = cmd[i + n..].trim(),
                    None => break,
                }
            }
            let words: Vec<&str> = cmd.split_whitespace().collect();
            let said = words
                .windows(2)
                .find(|w| base(w[0]) == "squad" && matches!(w[1], "post" | "ask"));
            let line: Vec<&str> = cmd
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .collect();
            let plain = |w: &str| !w.is_empty() && w.bytes().all(|c| c.is_ascii_lowercase());
            match (said, line.first()) {
                (Some(w), _) if w[1] == "post" => "Posting the reply".into(),
                (Some(_), _) => "Asking the owner".into(),
                (None, Some(f)) if !f.contains(['=', '"', '\'', '`']) => {
                    match line.get(1).filter(|w| plain(w)) {
                        Some(second) => format!("Running {} {second}", base(f)),
                        None => format!("Running {}", base(f)),
                    }
                }
                _ => "Running a command".into(),
            }
        }
        "Read" => format!("Reading {}", file_name(input(tool, &["file_path", "path"]))),
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => format!(
            "Editing {}",
            file_name(input(tool, &["file_path", "path", "notebook_path"]))
        ),
        "Grep" | "Glob" => "Searching the code".into(),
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
            Some(Value::Str(s)) => {
                matches!(s.as_str(), "end_turn" | "stop_sequence") || s != "tool_use"
            }
            Some(_) => false,
            None => true,
        }
}

fn capped(step: &str) -> String {
    scrub(step).chars().take(MAX_STEP).collect()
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
        .then(|| transcript_exact(&sid))
        .flatten()
        .and_then(|path| Some((tail(&path)?, path)));
    let Some(((raw, cut), path)) = found else {
        return Ok(empty(p));
    };
    let session = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let stale = now - mtime(&path) > STALE_SECS;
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
    let Some(&first) = turn.first() else {
        let mut v = empty(p);
        v.set("session", Value::Str(session));
        v.set("done", Value::Bool(stale));
        return Ok(v);
    };
    let canary = format!("[lead:{p}]");
    let mut steps: Vec<Value> = Vec::new();
    let mut said = Vec::new();
    let mut posted = Vec::new();
    for x in turn.iter().filter(|x| kind(x) == "assistant") {
        for b in blocks(x) {
            match kind(&b) {
                "tool_use" => {
                    let name = b.get("name").and_then(Value::as_str).unwrap_or("");
                    if INTERNAL.contains(&name) || name.starts_with("mcp__ccd_") {
                        continue;
                    }
                    let line = capped(&step(&b));
                    if matches!(line.as_str(), "Posting the reply" | "Asking the owner") {
                        posted.push(input(&b, &["command"]).to_string());
                    }
                    let same = steps
                        .last()
                        .is_some_and(|l| l.get("text").and_then(Value::as_str) == Some(&line));
                    if !same {
                        steps.push(Value::Obj(vec![
                            ("ts".into(), Value::Str(stamp(x))),
                            ("text".into(), Value::Str(line)),
                        ]));
                    }
                }
                "text" => {
                    let t = b.get("text").and_then(Value::as_str).unwrap_or("");
                    let t = t.replace(&canary, "");
                    let t = t.trim();
                    if !t.is_empty() {
                        said.push(t.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    said.retain(|t| {
        let head: String = t.chars().take(200).collect();
        !posted
            .iter()
            .any(|c| c.contains(t.as_str()) || c.contains(&head))
    });
    let skip = steps.len().saturating_sub(MAX_STEPS);
    let steps: Vec<Value> = steps.into_iter().skip(skip).collect();
    let text = scrub(&said.join("\n\n"));
    let drop = text.chars().count().saturating_sub(MAX_TEXT);
    let text: String = text.chars().skip(drop).collect();
    let turn_id = at.map(|_| {
        first
            .get("uuid")
            .and_then(Value::as_str)
            .map_or_else(|| stamp(first), str::to_string)
    });
    let done = stale || turn.last().is_none_or(|x| finished(x) || interrupted(x));
    Ok(Value::Obj(vec![
        ("project".into(), Value::str(p)),
        ("session".into(), Value::Str(session)),
        ("turn".into(), turn_id.map_or(Value::Null, Value::Str)),
        (
            "started".into(),
            at.map_or(Value::Null, |_| Value::Str(stamp(first))),
        ),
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

use crate::secrets::scrub;
use squad_core::chief_talk::plain;
use squad_core::journal::int_of;
use squad_core::json::Value;
use squad_core::{slug, Clock, Engine, Store};

fn cleaned(v: Value) -> Value {
    match v {
        Value::Str(s) => Value::Str(scrub(&s)),
        Value::Arr(a) => Value::Arr(a.into_iter().map(cleaned).collect()),
        Value::Obj(o) => Value::Obj(o.into_iter().map(|(k, x)| (k, cleaned(x))).collect()),
        other => other,
    }
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn rows(v: &Value, k: &str) -> Vec<Value> {
    match v.get(k) {
        Some(Value::Arr(a)) => a.clone(),
        _ => Vec::new(),
    }
}

pub fn thread<S: Store, C: Clock>(
    e: &Engine<S, C>,
    p: &str,
    t: &str,
    since: i64,
) -> Result<Value, String> {
    if !slug(p, 61) || !e.exists(&format!("{p}/SQUAD.md")) {
        return Err(format!(
            "squad: no project {p}: start it with /squad {p}, bin/squad start {p} or bin/squad channel {p}"
        ));
    }
    let known =
        slug(t, 81) && (e.exists(&e.journal(p, t)) || e.exists(&format!("{p}/cards/{t}.md")));
    if !known {
        return Err(format!("squad: no thread {t} in #{p}"));
    }
    let all = e.events(p, t);
    let last = all.iter().map(|x| int_of(x.get("n"))).max().unwrap_or(0);
    let events = all
        .into_iter()
        .filter(|x| since == 0 || int_of(x.get("n")) > since)
        .map(cleaned)
        .collect();
    Ok(Value::Obj(vec![
        ("project".into(), Value::str(p)),
        ("thread".into(), Value::str(t)),
        ("events".into(), Value::Arr(events)),
        ("last".into(), Value::int(last)),
    ]))
}

pub fn thread_text(v: &Value) -> String {
    let events = rows(v, "events");
    if events.is_empty() {
        return "no events".into();
    }
    events
        .iter()
        .map(|x| {
            let head = format!(
                "#{} {} {} {}",
                int_of(x.get("n")),
                field(x, "ts"),
                field(x, "actor"),
                field(x, "type")
            );
            match field(x, "text") {
                "" => head,
                said => format!("{head}\n{}", indent(said)),
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn indent(s: &str) -> String {
    plain(s)
        .lines()
        .map(|l| format!("  {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn turn_no(t: &Value) -> i64 {
    field(t, "id")
        .strip_prefix('t')
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

pub fn chief<S: Store, C: Clock>(e: &Engine<S, C>, since: i64) -> Value {
    let all = e.chief_turns(usize::MAX);
    let last = all.iter().map(turn_no).max().unwrap_or(0);
    let turns = all
        .into_iter()
        .filter(|t| since == 0 || turn_no(t) > since)
        .map(cleaned)
        .collect();
    let drafts = e.chief_drafts().into_iter().map(cleaned).collect();
    Value::Obj(vec![
        ("turns".into(), Value::Arr(turns)),
        ("drafts".into(), Value::Arr(drafts)),
        ("last".into(), Value::int(last)),
    ])
}

pub fn chief_text(v: &Value) -> String {
    let mut out = Vec::new();
    for t in rows(v, "turns") {
        out.push(format!(
            "{} {} {}",
            field(&t, "id"),
            field(&t, "ts"),
            field(&t, "kind")
        ));
        out.push(format!("  question:\n{}", indent(field(&t, "question"))));
        out.push(format!("  answer:\n{}", indent(field(&t, "answer"))));
    }
    for d in rows(v, "drafts") {
        out.push(format!(
            "draft {} for {} ({}):\n{}",
            field(&d, "id"),
            plain(field(&d, "project")),
            field(&d, "status"),
            indent(field(&d, "text"))
        ));
    }
    if out.is_empty() {
        return "no turns".into();
    }
    out.join("\n")
}

fn stamp(file: &str) -> Value {
    let b = file.as_bytes();
    let ok =
        b.len() >= 15 && b[8] == b'T' && b[..8].iter().chain(&b[9..15]).all(u8::is_ascii_digit);
    if !ok {
        return Value::Null;
    }
    Value::str(&format!(
        "{}-{}-{}T{}:{}:{}Z",
        &file[..4],
        &file[4..6],
        &file[6..8],
        &file[9..11],
        &file[11..13],
        &file[13..15]
    ))
}

pub fn tells<S: Store, C: Clock>(e: &Engine<S, C>, p: &str) -> std::io::Result<Value> {
    let mut files = e.inbox_files(p)?;
    files.sort();
    Ok(Value::Arr(
        files
            .into_iter()
            .map(|(file, read)| {
                let said = scrub(e.text_of(&format!("{p}/inbox/{file}")).trim());
                Value::Obj(vec![
                    ("file".into(), Value::str(&file)),
                    ("ts".into(), stamp(&file)),
                    ("read".into(), Value::Bool(read)),
                    ("text".into(), Value::str(&said)),
                ])
            })
            .collect(),
    ))
}

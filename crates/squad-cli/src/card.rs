//! `squad card new | edit | archive | rm | list | show`: an app writes and reads cards through these.
//! docs/integrations/app-contract.md gives each one's arguments and output.

use squad_core::card::KEYS;
use squad_core::json::{dumps, Value};
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: squad card new <project> --title <t> [--key <slug>] [--<field> <v>]... [--body-file <f>|-] [--json]
       squad card edit <project> <key> [--<field> <v>]... [--body-file <f>|-] [--json]
       squad card archive|rm|show <project> <key> [--json]
       squad card list <project> [--archived|--all] [--json]
fields: title, repo, after, touches, tests, behaviour, untouched, evidence, not_verified, priority, base, effort, jira";

struct Opts {
    pos: Vec<String>,
    fields: Vec<(String, String)>,
    key: Option<String>,
    body_file: Option<String>,
    json: bool,
    archived: bool,
    all: bool,
}

fn parse(a: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        pos: Vec::new(),
        fields: Vec::new(),
        key: None,
        body_file: None,
        json: false,
        archived: false,
        all: false,
    };
    let mut it = a.iter();
    while let Some(arg) = it.next() {
        let Some(name) = arg.strip_prefix("--") else {
            o.pos.push(arg.clone());
            continue;
        };
        match name {
            "json" => o.json = true,
            "archived" => o.archived = true,
            "all" => o.all = true,
            _ => {
                let v = it
                    .next()
                    .ok_or(format!("squad: {arg} needs a value"))?
                    .clone();
                match name {
                    "key" => o.key = Some(v),
                    "body-file" => o.body_file = Some(v),
                    _ => match KEYS
                        .iter()
                        .find(|k| k.replace('_', "-") == name || **k == name)
                    {
                        Some(k) => {
                            o.fields.retain(|(have, _)| have != k);
                            o.fields.push((k.to_string(), v));
                        }
                        None => return Err(format!("squad: unknown option {arg}")),
                    },
                }
            }
        }
    }
    Ok(o)
}

fn body(file: &str) -> Result<String, String> {
    let mut text = String::new();
    let read = match file {
        "-" => std::io::stdin().read_to_string(&mut text).map(|_| ()),
        f => std::fs::read_to_string(f).map(|t| text = t),
    };
    read.map(|_| text)
        .map_err(|e| format!("squad: body {file}: {e}"))
}

pub fn run(a: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("{USAGE}");
        ExitCode::from(2)
    };
    let Some(sub) = a.get(1).map(String::as_str) else {
        return usage();
    };
    let o = match parse(&a[2..]) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    let want = match sub {
        "new" | "list" => 1,
        "edit" | "archive" | "rm" | "show" => 2,
        _ => return usage(),
    };
    if o.pos.len() != want || (sub != "new" && o.key.is_some()) {
        return usage();
    }
    let (engine, _) = match crate::state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let (p, key) = (o.pos[0].as_str(), o.pos.get(1).map_or("", String::as_str));
    // leads write cards, so an agent keeps edit and archive until a worker has run the card; rm is the owner's
    let agent = matches!(sub, "rm" | "edit" | "archive")
        && squad_adapters::chief_ask::caller_is_agent(Path::new(""), Path::new(""));
    if agent && (sub == "rm" || engine.card_has_worker(p, key)) {
        let why = if sub == "rm" {
            "only the owner removes a card"
        } else {
            "only the owner changes a card that has a worker"
        };
        eprintln!("squad: card {sub}: {why}; an agent may not");
        return ExitCode::from(1);
    }
    let text = match &o.body_file {
        Some(f) => body(f),
        None => Ok(String::new()),
    };
    let text = match text {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let given = o.body_file.is_some();
    let done = match sub {
        "new" => engine.card_new(p, o.key.as_deref(), &o.fields, &text),
        "edit" => engine.card_edit(p, key, &o.fields, given.then_some(text.as_str())),
        "archive" => engine.card_archive(p, key),
        "rm" => engine.card_rm(p, key),
        "show" => engine.card_show(p, key),
        _ => engine.card_list(p, !o.archived, o.archived || o.all),
    };
    match done {
        Ok(v) if o.json => println!("{}", dumps(&v, None)),
        Ok(v) => println!("{}", squad_core::chief_talk::plain(&plain(&v))),
        Err(e) => {
            eprintln!("squad: card {sub}: {e}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn plain(v: &Value) -> String {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    match v.get("cards") {
        Some(Value::Arr(cards)) => cards
            .iter()
            .map(|c| {
                let t = c.get("fields").map_or(String::new(), |f| s(f, "title"));
                let tag = if c.get("archived") == Some(&Value::Bool(true)) {
                    " (archived)"
                } else {
                    ""
                };
                format!("{}{tag}: {t}", s(c, "key"))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => s(v, "path"),
    }
}

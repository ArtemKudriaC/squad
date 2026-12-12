use squad_core::json::{dumps, parse, Value};
use std::path::{Component, Path};

pub const ONCE: &str = "Allow once";
pub const ALWAYS: &str = "Always for this project";
pub const NO: &str = "No";
pub const OPTIONS: [&str; 3] = [ONCE, ALWAYS, NO];
const QUESTION_CHARS: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub struct Denied {
    pub rule: String,
    pub line: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Once,
    Always,
    No(Option<String>),
}

pub fn answer(said: &str) -> Answer {
    let said = said.trim();
    match said {
        s if s.eq_ignore_ascii_case(ONCE) => Answer::Once,
        s if s.eq_ignore_ascii_case(ALWAYS) => Answer::Always,
        s if s.eq_ignore_ascii_case(NO) => Answer::No(None),
        s => Answer::No(Some(s.to_string())),
    }
}

const METAS: [&str; 12] = [
    ";", "&", "|", "`", "(", ")", "${", "\n", "\r", ">", "<", "\\",
];
const PLAIN: [&str; 14] = [
    "cat", "ls", "head", "tail", "wc", "grep", "rg", "diff", "sort", "cut", "pwd", "echo", "test",
    "which",
];
const PLAIN_MORE: [&str; 2] = ["stat", "file"];
const GIT: [&str; 7] = [
    "status",
    "diff",
    "log",
    "show",
    "blame",
    "rev-parse",
    "ls-files",
];
const PKG: [&str; 3] = ["npm", "pnpm", "yarn"];
const PKG_SUB: [&str; 3] = ["test", "ci", "install"];
const CARGO: [&str; 5] = ["test", "build", "check", "clippy", "fmt"];
const GO: [&str; 3] = ["test", "build", "vet"];
const VENV_TOOLS: [&str; 4] = ["pytest", "ruff", "mypy", "lint-imports"];
const PY_MODULES: [&str; 4] = ["pytest", "ruff", "mypy", "unittest"];
const NPX: [&str; 4] = ["vitest", "eslint", "tsc", "prettier"];
const BAD_IN_RULE: [char; 7] = ['(', ')', ',', '*', '?', '[', ']'];

enum Bash {
    Prefix(String),
    Exact(String),
    Reject,
}

fn script_name(w: &str) -> bool {
    !w.is_empty()
        && !w.starts_with('-')
        && w.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_:.-".contains(&b))
}

fn venv_tool(first: &str, tools: &[&str]) -> bool {
    let path = Path::new(first);
    let parts: Vec<_> = path.components().collect();
    path.is_relative()
        && parts.len() >= 3
        && parts[..parts.len() - 3].iter().all(|c| {
            matches!(
                c,
                Component::ParentDir | Component::CurDir | Component::Normal(_)
            )
        })
        && parts[parts.len() - 3..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .eq([
                ".venv",
                "bin",
                path.file_name().map_or("", |n| n.to_str().unwrap_or("")),
            ])
        && path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| tools.contains(&n))
}

fn allowed_prefix(w: &[&str]) -> Option<String> {
    let first = *w.first()?;
    let at = |i: usize| w.get(i).copied();
    let two = |ok: bool| ok.then(|| w[..2].join(" "));
    match first {
        f if PLAIN.contains(&f) || PLAIN_MORE.contains(&f) => Some(f.to_string()),
        "git" => two(at(1).is_some_and(|s| GIT.contains(&s))),
        f if PKG.contains(&f) => match (at(1), at(2)) {
            (Some(s), _) if PKG_SUB.contains(&s) => two(true),
            (Some("run"), Some(sc)) if script_name(sc) => Some(w[..3].join(" ")),
            _ => None,
        },
        "cargo" => two(at(1).is_some_and(|s| CARGO.contains(&s))),
        "go" => two(at(1).is_some_and(|s| GO.contains(&s))),
        "npx" => match (at(1), at(2)) {
            (Some("playwright"), Some("test")) => Some(w[..3].join(" ")),
            (Some(t), _) if NPX.contains(&t) => two(true),
            _ => None,
        },
        "python" | "python3" => match (at(1), at(2)) {
            (Some("-m"), Some(m)) if PY_MODULES.contains(&m) => Some(w[..3].join(" ")),
            _ => None,
        },
        f if venv_tool(f, &VENV_TOOLS) => Some(f.to_string()),
        f if venv_tool(f, &["python", "python3"]) => match (at(1), at(2)) {
            (Some("-m"), Some(m)) if PY_MODULES.contains(&m) => Some(w[..3].join(" ")),
            _ => None,
        },
        _ => None,
    }
}

fn bash(cmd: &str) -> Bash {
    let cmd = cmd.trim();
    let words: Vec<&str> = cmd.split_whitespace().collect();
    if words.is_empty() {
        return Bash::Reject;
    }
    let compound = METAS.iter().any(|m| cmd.contains(m));
    let prefix = match compound {
        true => None,
        false => allowed_prefix(&words),
    };
    let text = prefix.clone().unwrap_or_else(|| cmd.to_string());
    match (text.contains(BAD_IN_RULE), prefix) {
        (true, _) => Bash::Reject,
        (false, Some(p)) => Bash::Prefix(p),
        (false, None) => Bash::Exact(text),
    }
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    host.split(':').next().unwrap_or("").to_string()
}

fn one(tool: &str, input: &Value, repo: &str) -> Option<Denied> {
    let field = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    let named = !tool.is_empty() && tool.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    match tool {
        _ if !named => None,
        "Bash" => {
            let rule = match bash(field("command")) {
                Bash::Prefix(p) => format!("Bash({p}:*)"),
                Bash::Exact(c) => format!("Bash({c})"),
                Bash::Reject => return None,
            };
            let line = format!("Allow: {rule} in {repo}");
            Some(Denied { rule, line })
        }
        "WebFetch" => {
            let host = host_of(field("url"));
            let ok = !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
            ok.then(|| Denied {
                rule: format!("WebFetch(domain:{host})"),
                line: format!("Open pages on {host}"),
            })
        }
        "WebSearch" => Some(Denied {
            rule: "WebSearch".into(),
            line: "Search the web".into(),
        }),
        _ => {
            let path = ["file_path", "path", "notebook_path"]
                .iter()
                .map(|k| field(k))
                .find(|p| !p.is_empty());
            match path {
                Some(p) if p.contains(BAD_IN_RULE) || p.contains(['{', '}']) => None,
                Some(p) => {
                    let shown = match p.strip_prefix('/') {
                        Some(rest) => format!("//{rest}"),
                        None => p.to_string(),
                    };
                    Some(Denied {
                        rule: format!("{tool}({shown})"),
                        line: format!("{tool} {p}"),
                    })
                }
                None => Some(Denied {
                    rule: tool.to_string(),
                    line: format!("Use {tool}"),
                }),
            }
        }
    }
}

pub fn from_log(log: &str, repo: &str) -> Vec<Denied> {
    let list = log
        .lines()
        .rev()
        .filter_map(|l| parse(l.trim()).ok())
        .find_map(|v| match v.get("permission_denials") {
            Some(Value::Arr(a)) => Some(a.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let mut out: Vec<Denied> = Vec::new();
    for d in &list {
        let tool = d.get("tool_name").and_then(Value::as_str).unwrap_or("");
        let input = d.get("tool_input").cloned().unwrap_or(Value::Null);
        if let Some(found) = one(tool, &input, repo) {
            if !out.iter().any(|o| o.rule == found.rule) {
                out.push(found);
            }
        }
    }
    out
}

pub fn fit(found: Vec<Denied>) -> Vec<Denied> {
    let mut out: Vec<Denied> = Vec::new();
    for d in found {
        let mut lines: Vec<String> = out.iter().map(|o| o.line.clone()).collect();
        lines.push(d.line.clone());
        if question(&lines).chars().count() <= QUESTION_CHARS {
            out.push(d);
        }
    }
    out
}

pub fn question(lines: &[String]) -> String {
    lines.join("; ")
}

pub fn union(mut have: Vec<String>, more: &[String]) -> Vec<String> {
    have.extend(more.iter().cloned());
    have.sort();
    have.dedup();
    have
}

pub fn read_rules(text: &str) -> Vec<String> {
    let rules = parse(text)
        .ok()
        .and_then(|v| match v.get("permissions")?.get("allow")? {
            Value::Arr(a) => Some(
                a.iter()
                    .filter_map(|r| r.as_str().map(String::from))
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    union(rules, &[])
}

pub fn rules_json(rules: &[String]) -> String {
    let allow = Value::Arr(rules.iter().map(|r| Value::str(r)).collect());
    let perms = Value::Obj(vec![("allow".into(), allow)]);
    let doc = Value::Obj(vec![("permissions".into(), perms)]);
    format!("{}\n", dumps(&doc, Some(1)))
}

pub fn merged_settings(base: &str, rules: &[String]) -> Result<String, String> {
    let mut doc = match base.trim() {
        "" => Value::Obj(Vec::new()),
        t => parse(t).map_err(|e| format!("spec.agent.settings is not JSON: {e}"))?,
    };
    let mut perms = match doc.get("permissions") {
        Some(p @ Value::Obj(_)) => p.clone(),
        _ => Value::Obj(Vec::new()),
    };
    let have = read_rules(&dumps(&doc, None));
    let allow = union(have, rules);
    perms.set(
        "allow",
        Value::Arr(allow.iter().map(|r| Value::str(r)).collect()),
    );
    doc.set("permissions", perms);
    Ok(format!("{}\n", dumps(&doc, Some(1))))
}

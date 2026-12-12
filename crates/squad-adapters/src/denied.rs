use squad_core::json::{dumps, parse, Value};

pub const ONCE: &str = "Allow once";
pub const ALWAYS: &str = "Always for this project";
pub const NO: &str = "No";
pub const OPTIONS: [&str; 3] = [ONCE, ALWAYS, NO];
const QUESTION_CHARS: usize = 300;
const RUNNERS: [&str; 13] = [
    "python", "python3", "npm", "npx", "uv", "poetry", "cargo", "go", "node", "git", "make",
    "bash", "sh",
];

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

fn bash_words(cmd: &str) -> String {
    let w: Vec<&str> = cmd.split_whitespace().collect();
    let Some(first) = w.first() else {
        return String::new();
    };
    let base = first.rsplit('/').next().unwrap_or(first);
    let runner = RUNNERS.contains(&base);
    match (runner, w.get(1), w.get(2)) {
        (true, Some(&"-m"), Some(module)) => format!("{first} -m {module}"),
        (true, Some(second), _) => format!("{first} {second}"),
        _ => first.to_string(),
    }
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit('@').next().unwrap_or("");
    host.split(':').next().unwrap_or("").to_string()
}

fn one(tool: &str, input: &Value, repo: &str) -> Denied {
    let field = |k: &str| input.get(k).and_then(Value::as_str).unwrap_or("");
    match tool {
        "Bash" if !field("command").trim().is_empty() => {
            let words = bash_words(field("command"));
            Denied {
                rule: format!("Bash({words}:*)"),
                line: format!("Run {words} in {repo}"),
            }
        }
        "WebFetch" if !host_of(field("url")).is_empty() => {
            let host = host_of(field("url"));
            Denied {
                rule: format!("WebFetch(domain:{host})"),
                line: format!("Open pages on {host}"),
            }
        }
        "WebSearch" => Denied {
            rule: "WebSearch".into(),
            line: "Search the web".into(),
        },
        _ => {
            let path = ["file_path", "path", "notebook_path"]
                .iter()
                .map(|k| field(k))
                .find(|p| !p.is_empty());
            match path {
                Some(p) => Denied {
                    rule: format!("{tool}({p})"),
                    line: format!("{tool} {p}"),
                },
                None => Denied {
                    rule: tool.to_string(),
                    line: format!("Use {tool}"),
                },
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
        if tool.is_empty() {
            continue;
        }
        let input = d.get("tool_input").cloned().unwrap_or(Value::Null);
        let found = one(tool, &input, repo);
        if !out.iter().any(|o| o.rule == found.rule) {
            out.push(found);
        }
    }
    out
}

pub fn question(lines: &[String]) -> String {
    lines.join("; ").chars().take(QUESTION_CHARS).collect()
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

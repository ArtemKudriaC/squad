use std::fmt;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub workers_max: u32,
    pub cards_dir: String,
    pub repos: Vec<String>,
    pub worker_command: Vec<String>,
    pub worker_resume: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            workers_max: 3,
            cards_dir: "cards".into(),
            repos: Vec::new(),
            worker_command: Vec::new(),
            worker_resume: vec!["--resume".into(), "{session}".into()],
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct ConfigError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "squad.yaml:{}: {}", self.line, self.msg)
    }
}

fn fail<T>(line: usize, msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError {
        line,
        msg: msg.into(),
    })
}

#[derive(Debug)]
enum Node {
    Scalar(String),
    List(Vec<String>),
    Map(Vec<(usize, String, Node)>),
}

struct Line {
    no: usize,
    indent: usize,
    text: String,
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

// ponytail: a YAML subset (block maps, scalar lists, flow lists, quotes, comments); anything else is refused with its line.
pub fn parse(text: &str) -> Result<Config, ConfigError> {
    let mut lines = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let no = i + 1;
        let body = strip_comment(raw);
        let trimmed = body.trim_start_matches(' ');
        if trimmed.trim().is_empty() || (lines.is_empty() && trimmed.trim_end() == "---") {
            continue;
        }
        if trimmed.starts_with('\t') {
            return fail(no, "a tab in the indentation; indent with spaces");
        }
        lines.push(Line {
            no,
            indent: body.len() - trimmed.len(),
            text: trimmed.trim_end().to_string(),
        });
    }
    let mut i = 0;
    let root = match lines.first() {
        Some(l) if l.indent == 0 => block(&lines, &mut i, 0)?,
        Some(l) => return fail(l.no, "the document must start at column 1"),
        None => Node::Map(Vec::new()),
    };
    if let Some(l) = lines.get(i) {
        return fail(l.no, "unexpected indentation");
    }
    resource(root)
}

fn strip_comment(line: &str) -> &str {
    let mut quote = None;
    let mut prev = ' ';
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (None, '#') if prev == ' ' || prev == '\t' => return &line[..i],
            (None, '\'' | '"') if matches!(prev, ' ' | '\t' | '[' | ',') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            _ => {}
        }
        prev = c;
    }
    line
}

fn block(lines: &[Line], i: &mut usize, indent: usize) -> Result<Node, ConfigError> {
    if is_item(&lines[*i].text) {
        let mut items = Vec::new();
        while let Some(l) = lines
            .get(*i)
            .filter(|l| l.indent == indent && is_item(&l.text))
        {
            let v = l.text[1..].trim();
            if v.is_empty() || v.starts_with('[') || is_item(v) || key_of(v).is_some() {
                return fail(l.no, "a list item must be a plain value");
            }
            items.push(scalar(v, l.no)?);
            *i += 1;
        }
        return Ok(Node::List(items));
    }
    let mut map: Vec<(usize, String, Node)> = Vec::new();
    while let Some(l) = lines.get(*i).filter(|l| l.indent >= indent) {
        if l.indent > indent {
            return fail(l.no, "unexpected indentation");
        }
        let Some((k, rest)) = key_of(&l.text) else {
            return fail(l.no, "expected `key: value`");
        };
        let (no, k) = (l.no, scalar(k, l.no)?);
        if map.iter().any(|(_, have, _)| *have == k) {
            return fail(no, format!("{k} is set twice"));
        }
        *i += 1;
        let node = if !rest.is_empty() {
            value(rest, no)?
        } else {
            match lines.get(*i) {
                Some(n) if n.indent > indent => block(lines, i, n.indent)?,
                Some(n) if n.indent == indent && is_item(&n.text) => block(lines, i, indent)?,
                _ => Node::Scalar(String::new()),
            }
        };
        map.push((no, k, node));
    }
    Ok(Node::Map(map))
}

fn key_of(text: &str) -> Option<(&str, &str)> {
    if let Some(q) = text.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let close = text[1..].find(q)? + 1;
        let rest = text[close + 1..].strip_prefix(':')?;
        return (rest.is_empty() || rest.starts_with(' ')).then(|| (&text[..=close], rest.trim()));
    }
    if let Some(k) = text.strip_suffix(':') {
        return Some((k, ""));
    }
    let at = text.find(": ")?;
    Some((&text[..at], text[at + 2..].trim()))
}

fn value(text: &str, no: usize) -> Result<Node, ConfigError> {
    let Some(inner) = text.strip_prefix('[') else {
        return scalar(text, no).map(Node::Scalar);
    };
    let Some(inner) = inner.strip_suffix(']') else {
        return fail(no, "a [ list must close on the same line");
    };
    if inner.trim().is_empty() {
        return Ok(Node::List(Vec::new()));
    }
    let mut items = Vec::new();
    for part in inner.split(',').map(str::trim) {
        if part.is_empty() || part.starts_with('[') || part.starts_with('{') {
            return fail(no, "a list item must be a plain value");
        }
        items.push(scalar(part, no)?);
    }
    Ok(Node::List(items))
}

fn scalar(text: &str, no: usize) -> Result<String, ConfigError> {
    let t = text.trim();
    if let Some(s) = t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return Ok(s.replace("''", "'"));
    }
    if let Some(s) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return Ok(s.replace("\\\"", "\"").replace("\\\\", "\\"));
    }
    if t.starts_with(['&', '*', '!', '|', '>', '{', '@', '`', '"', '\'']) {
        return fail(no, format!("unsupported YAML: {t}"));
    }
    Ok(t.to_string())
}

fn resource(root: Node) -> Result<Config, ConfigError> {
    let mut cfg = Config::default();
    let (mut api, mut kind) = (None, None);
    for (no, k, v) in fields(root, 1, "the document")? {
        match k.as_str() {
            "apiVersion" => api = Some((no, text(v, no, &k)?)),
            "kind" => kind = Some((no, text(v, no, &k)?)),
            "metadata" => {
                for (no, k, v) in fields(v, no, "metadata")? {
                    match k.as_str() {
                        "name" => drop(text(v, no, "metadata.name")?),
                        _ => return fail(no, format!("unknown key metadata.{k}")),
                    }
                }
            }
            "spec" => spec(v, no, &mut cfg)?,
            _ => return fail(no, format!("unknown key {k}")),
        }
    }
    match api {
        Some((_, a)) if a == "squad/v1" => {}
        Some((no, a)) => return fail(no, format!("apiVersion is {a}, not squad/v1")),
        None => return fail(1, "apiVersion: squad/v1 is missing"),
    }
    match kind {
        Some((_, k)) if k == "Squad" => Ok(cfg),
        Some((no, k)) => fail(no, format!("kind is {k}, not Squad")),
        None => fail(1, "kind: Squad is missing"),
    }
}

fn spec(v: Node, no: usize, cfg: &mut Config) -> Result<(), ConfigError> {
    for (no, k, v) in fields(v, no, "spec")? {
        match k.as_str() {
            "workers" => {
                for (no, k, v) in fields(v, no, "spec.workers")? {
                    if k != "max" {
                        return fail(no, format!("unknown key spec.workers.{k}"));
                    }
                    let t = text(v, no, "spec.workers.max")?;
                    let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
                    cfg.workers_max = match t.parse() {
                        Ok(n @ 1..=10) if digits => n,
                        _ => {
                            let why =
                                format!("spec.workers.max is {t}, not a whole number from 1 to 10");
                            return fail(no, why);
                        }
                    };
                }
            }
            "worker" => {
                for (no, k, v) in fields(v, no, "spec.worker")? {
                    let argv = match v {
                        Node::List(items) => items,
                        Node::Scalar(s) => s.split_whitespace().map(String::from).collect(),
                        Node::Map(_) => return fail(no, format!("spec.worker.{k} must be a list")),
                    };
                    match k.as_str() {
                        "command" => cfg.worker_command = argv,
                        "resume" => cfg.worker_resume = argv,
                        _ => return fail(no, format!("unknown key spec.worker.{k}")),
                    }
                }
            }
            "cardsDir" => {
                cfg.cards_dir = text(v, no, "spec.cardsDir")?;
                if cfg.cards_dir.is_empty() {
                    return fail(no, "spec.cardsDir is empty");
                }
            }
            "repos" => match v {
                Node::List(items) => cfg.repos = items,
                Node::Scalar(s) if s.is_empty() => cfg.repos = Vec::new(),
                _ => return fail(no, "spec.repos must be a list"),
            },
            _ => return fail(no, format!("unknown key spec.{k}")),
        }
    }
    Ok(())
}

fn fields(v: Node, no: usize, what: &str) -> Result<Vec<(usize, String, Node)>, ConfigError> {
    match v {
        Node::Map(m) => Ok(m),
        Node::Scalar(s) if s.is_empty() => Ok(Vec::new()),
        _ => fail(no, format!("{what} must be a mapping")),
    }
}

fn text(v: Node, no: usize, what: &str) -> Result<String, ConfigError> {
    match v {
        Node::Scalar(s) => Ok(s),
        _ => fail(no, format!("{what} must be a single value")),
    }
}

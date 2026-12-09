use serde_saphyr::granit_parser;
use squad_core::config::{
    self, every_ok, fields, filled, items, plain, text_of, Config, ConfigError, Fields, Node,
    Pipeline, TaskSource, SOURCE_ERROR,
};

fn fail<T>(line: usize, msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError {
        file: String::new(),
        line,
        msg: msg.into(),
    })
}

pub fn parse(text: &str) -> Result<Config, ConfigError> {
    config::parse(node, text)
}

pub fn parse_with_pipeline(text: &str) -> Result<(Config, Pipeline), ConfigError> {
    config::parse_with_pipeline(node, text)
}

pub fn lines(text: &str) -> Result<Vec<(String, usize)>, ConfigError> {
    config::lines(node, text)
}

const NOT_IN_SUBSET: &str = "squad.yaml takes block maps, lists and one-line values";

pub fn node(text: &str) -> Result<Node, ConfigError> {
    use granit_parser::{Event, Parser, ScalarStyle, StructureStyle};
    if let Some((i, _)) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.trim_start_matches(' ').starts_with('\t'))
    {
        return fail(i + 1, "a tab in the indentation; indent with spaces");
    }
    let mut events = Vec::new();
    let mut docs = 0;
    let options = granit_parser::options! {
        emit_unresolved_aliases: true,
        emit_anchor_events: true,
    };
    for ev in Parser::new_from_str_with_options(text, options) {
        let (ev, span) = ev.map_err(|e| ConfigError {
            file: String::new(),
            line: e.marker().line(),
            msg: e.info(),
        })?;
        let mut no = span.start.line();
        let refused = match &ev {
            Event::DocumentStart(..) => {
                docs += 1;
                (docs > 1).then_some("a second document; one file holds one resource")
            }
            Event::Alias(_) | Event::UnresolvedAlias(_) => {
                Some("an alias (*name); write the value out")
            }
            Event::Anchor(..) => Some("an anchor (&name); write the value out"),
            Event::Scalar(_, _, _, Some(_))
            | Event::SequenceStart(_, _, Some(_))
            | Event::MappingStart(_, _, Some(_)) => {
                no = span.tag_start.map_or(no, |m| m.line());
                Some("a tag (!name); write a plain value")
            }
            Event::MappingStart(StructureStyle::Flow, ..) => {
                Some("a {} map; write it as a block map")
            }
            Event::Scalar(_, ScalarStyle::Literal | ScalarStyle::Folded, ..) => {
                no = events.last().map_or(no, |(_, key_line)| *key_line);
                Some("a multi-line string (| or >); write one line")
            }
            _ => None,
        };
        if let Some(why) = refused {
            return fail(no, format!("{why}; {NOT_IN_SUBSET}"));
        }
        if matches!(
            ev,
            Event::Scalar(..)
                | Event::SequenceStart(..)
                | Event::SequenceEnd
                | Event::MappingStart(..)
                | Event::MappingEnd
        ) {
            events.push((ev, no));
        }
    }
    let mut i = 0;
    let mut root = match events.is_empty() {
        true => Node::Map(Vec::new()),
        false => tree(&events, &mut i)?,
    };
    sources_in(&mut root)?;
    Ok(root)
}

const SOURCE_KINDS: [&str; 6] = [
    "cards",
    "jira",
    "github-issues",
    "gitlab-issues",
    "gitlab-pipeline",
    "vigil",
];
const SOURCE_KEYS: [&str; 3] = ["name", "kind", "into"];

fn source_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "jira" => &[
            "every", "site", "auth", "query", "repo", "assignee", "statuses",
        ],
        "github-issues" | "gitlab-issues" => &["every", "repos", "labels", "auth", "assignee"],
        "gitlab-pipeline" => &["every", "repos", "auth"],
        "vigil" => &["every"],
        _ => &[],
    }
}

fn task_sources(v: Node, no: usize, cfg: &Config) -> Result<Vec<TaskSource>, ConfigError> {
    let mut out: Vec<TaskSource> = Vec::new();
    for (no, item) in items(v, no, "spec.sources")? {
        let s = task_source(item, no, cfg)?;
        if let Some(first) = out.iter().find(|o| o.name == s.name) {
            let why = format!(
                "source {} is set twice (first at line {})",
                s.name, first.line
            );
            return fail(no, why);
        }
        if let Some(first) = out.iter().find(|o| s.kind == "cards" && o.kind == "cards") {
            let why = format!("a second cards source (first at line {})", first.line);
            return fail(no, why);
        }
        out.push(s);
    }
    Ok(out)
}

fn in_repos(cfg: &Config, repo: String, no: usize, what: &str) -> Result<String, ConfigError> {
    match cfg.repos.contains(&repo) {
        true => Ok(repo),
        false => fail(no, format!("{what} names {repo}, not a repo in spec.repos")),
    }
}

fn repo_map(
    v: Node,
    no: usize,
    what: &str,
    cfg: &Config,
) -> Result<Vec<(String, String)>, ConfigError> {
    let mut out = Vec::new();
    for (no, k, v) in fields(v, no, what)? {
        let at = format!("{what}.{k}");
        let repo = filled(v, no, &at)?;
        out.push((k, in_repos(cfg, repo, no, &at)?));
    }
    Ok(out)
}

fn task_source(item: Node, no: usize, cfg: &Config) -> Result<TaskSource, ConfigError> {
    let mut s = TaskSource {
        line: no,
        ..TaskSource::default()
    };
    let (mut keys, mut roles) = (Vec::new(), Vec::new());
    for (no, k, v) in fields(item, no, "a source")? {
        let at = format!("spec.sources.{k}");
        match k.as_str() {
            "name" => {
                s.name = filled(v, no, "source name")?;
                if !s
                    .name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
                {
                    let why = format!("source name {}: letters, digits, - and _ only", s.name);
                    return fail(no, why);
                }
            }
            "kind" => {
                s.kind = filled(v, no, "source kind")?;
                if !SOURCE_KINDS.contains(&s.kind.as_str()) {
                    let known = SOURCE_KINDS.join(", ");
                    return fail(
                        no,
                        format!("unknown source kind {}; known: {known}", s.kind),
                    );
                }
            }
            "into" => {
                s.into = filled(v, no, &at)?;
                if !["owner", "lead"].contains(&s.into.as_str()) {
                    return fail(no, format!("{at} is {}, not owner or lead", s.into));
                }
            }
            "every" => {
                s.every = text_of(v, no, &at)?;
                if !every_ok(&s.every) {
                    let why = format!("{at} is {}, not a count above 0 then s, m, h or d", s.every);
                    return fail(no, why);
                }
            }
            "site" => s.site = filled(v, no, &at)?,
            "query" => s.query = filled(v, no, &at)?,
            "auth" => {
                for (no, role, v) in fields(v, no, &at)? {
                    let at = format!("{at}.{role}");
                    let name = filled(v, no, &at)?;
                    if !cfg.secrets.iter().any(|(n, _)| *n == name) {
                        return fail(no, format!("{at} names {name}, not a name in spec.secrets"));
                    }
                    roles.push((no, role.clone()));
                    s.auth.push((role, name));
                }
            }
            "repo" => {
                for (no, r, v) in fields(v, no, &at)? {
                    let at = format!("{at}.{r}");
                    match r.as_str() {
                        "byComponent" => s.by_component = repo_map(v, no, &at, cfg)?,
                        "byLabel" => s.by_label = repo_map(v, no, &at, cfg)?,
                        "default" => s.default_repo = in_repos(cfg, filled(v, no, &at)?, no, &at)?,
                        _ => return fail(no, format!("unknown key {at}")),
                    }
                }
            }
            "repos" => {
                let list = items(v, no, &at)?;
                if list.is_empty() {
                    return fail(
                        no,
                        format!("{at} is empty; leave it out to take every repo"),
                    );
                }
                for (no, n) in list {
                    let repo = text_of(n, no, &at)?;
                    s.repos.push(in_repos(cfg, repo, no, &at)?);
                }
            }
            "labels" => s.labels = plain(items(v, no, &at)?)?,
            "assignee" => {
                let list = items(v, no, &at)?;
                if list.is_empty() {
                    return fail(
                        no,
                        format!("{at} is empty; leave it out to take every ticket"),
                    );
                }
                for (no, n) in list {
                    let who = filled(n, no, &at)?;
                    if ["me", "@me"].iter().any(|m| who.eq_ignore_ascii_case(m)) {
                        let why = format!("{at} holds {who}; name the user: a login, or an email or accountId on jira");
                        return fail(no, why);
                    }
                    s.assignee.push(who);
                }
            }
            "statuses" => {
                for (no, k, v) in fields(v, no, &at)? {
                    if k != "inProgress" {
                        return fail(no, format!("unknown key {at}.{k}"));
                    }
                    s.in_progress = filled(v, no, &format!("{at}.{k}"))?;
                }
            }
            _ => return fail(no, format!("unknown key {at}")),
        }
        keys.push((no, k));
    }
    if s.name.is_empty() || s.kind.is_empty() {
        return fail(no, "a source needs a name and a kind");
    }
    if s.name == "cards" && s.kind != "cards" {
        return fail(no, "source name cards is for the cards source");
    }
    let allowed = source_keys(&s.kind);
    if let Some((no, k)) = keys
        .iter()
        .find(|(_, k)| !SOURCE_KEYS.contains(&k.as_str()) && !allowed.contains(&k.as_str()))
    {
        return fail(
            *no,
            format!("spec.sources.{k} does not apply to kind {}", s.kind),
        );
    }
    let own_roles: &[&str] = match s.kind.as_str() {
        "jira" => &["user", "token"],
        _ => &["token"],
    };
    if let Some((no, r)) = roles.iter().find(|(_, r)| !own_roles.contains(&r.as_str())) {
        return fail(*no, format!("unknown key spec.sources.auth.{r}"));
    }
    if s.kind == "jira" {
        let has = |r: &str| s.auth.iter().any(|(k, _)| k == r);
        for (missing, what) in [
            (s.site.is_empty(), "site"),
            (s.query.is_empty(), "query"),
            (!has("user"), "auth.user"),
            (!has("token"), "auth.token"),
        ] {
            if missing {
                return fail(no, format!("source {} needs {what}", s.name));
            }
        }
    }
    if s.into.is_empty() {
        s.into = "owner".into();
    }
    if s.every.is_empty() && allowed.contains(&"every") {
        s.every = "15m".into();
    }
    if s.repos.is_empty() && allowed.contains(&"repos") {
        s.repos = cfg.repos.clone();
    }
    Ok(s)
}

fn sources_in(root: &mut Node) -> Result<(), ConfigError> {
    let Node::Map(top) = root else {
        return Ok(());
    };
    let Some((_, _, Node::Map(spec))) = top.iter_mut().find(|(_, k, _)| k == "spec") else {
        return Ok(());
    };
    let at = |key: &str| spec.iter().find(|(_, k, _)| k == key).map(|(_, _, v)| v);
    let unset = |v: Option<&Node>| v.is_none_or(|n| matches!(n, Node::Scalar(s) if s.is_empty()));
    let repos = match at("repos") {
        Some(Node::List(l)) => l.iter().map(|(_, n)| text(n)).collect::<Option<Vec<_>>>(),
        v => unset(v).then(Vec::new),
    };
    let secrets = match at("secrets") {
        Some(Node::Map(m)) => Some(
            m.iter()
                .map(|(_, k, _)| (k.clone(), String::new()))
                .collect(),
        ),
        v => unset(v).then(Vec::new),
    };
    let (Some(repos), Some(secrets)) = (repos, secrets) else {
        return Ok(());
    };
    let cfg = Config {
        repos,
        secrets,
        ..Config::default()
    };
    let Some((no, _, v)) = spec.iter_mut().find(|(_, k, _)| k == "sources") else {
        return Ok(());
    };
    *v = match (task_sources(v.clone(), *no, &cfg), v.clone()) {
        (Ok(checked), _) => Node::List(checked.iter().map(|s| (s.line, normal(s))).collect()),
        (Err(e), raw) => {
            let mut items = match raw {
                Node::List(l) => l,
                _ => Vec::new(),
            };
            items.push((e.line, Node::Quoted(format!("{SOURCE_ERROR}{}", e.msg))));
            Node::List(items)
        }
    };
    Ok(())
}

fn text(n: &Node) -> Option<String> {
    match n {
        Node::Scalar(s) | Node::Quoted(s) => Some(s.clone()),
        _ => None,
    }
}

fn normal(s: &TaskSource) -> Node {
    let no = s.line;
    let one = |v: &str| Node::Scalar(v.to_string());
    let list = |a: &[String]| Node::List(a.iter().map(|v| (no, one(v))).collect());
    let map = |m: &[(String, String)]| {
        Node::Map(m.iter().map(|(k, v)| (no, k.clone(), one(v))).collect())
    };
    let mut out = vec![
        (no, "name".to_string(), one(&s.name)),
        (no, "kind".into(), one(&s.kind)),
        (no, "into".into(), one(&s.into)),
    ];
    for k in source_keys(&s.kind) {
        let v = match *k {
            "every" => one(&s.every),
            "site" => one(&s.site),
            "query" => one(&s.query),
            "auth" => map(&s.auth),
            "repo" => Node::Map(vec![
                (no, "byComponent".into(), map(&s.by_component)),
                (no, "byLabel".into(), map(&s.by_label)),
                (no, "default".into(), one(&s.default_repo)),
            ]),
            "repos" => list(&s.repos),
            "labels" => list(&s.labels),
            "assignee" => list(&s.assignee),
            _ => Node::Map(vec![(no, "inProgress".into(), one(&s.in_progress))]),
        };
        out.push((no, k.to_string(), v));
    }
    Node::Map(out)
}

type Events<'a> = [(granit_parser::Event<'a>, usize)];

fn tree(events: &Events, i: &mut usize) -> Result<Node, ConfigError> {
    use granit_parser::{Event, ScalarStyle};
    let (ev, no) = &events[*i];
    *i += 1;
    match ev {
        Event::Scalar(v, ScalarStyle::Plain, ..) if v == "~" || v == "null" => {
            Ok(Node::Scalar(String::new()))
        }
        Event::Scalar(v, ScalarStyle::Plain, ..) => Ok(Node::Scalar(v.to_string())),
        Event::Scalar(v, ..) => Ok(Node::Quoted(v.to_string())),
        Event::SequenceStart(..) => {
            let mut items = Vec::new();
            while !matches!(events[*i].0, Event::SequenceEnd) {
                let no = events[*i].1;
                match tree(events, i)? {
                    Node::Scalar(s) if s.is_empty() => return fail(no, "a list item is empty"),
                    item => items.push((no, item)),
                }
            }
            *i += 1;
            Ok(Node::List(items))
        }
        Event::MappingStart(..) => {
            let mut map: Fields = Vec::new();
            while !matches!(events[*i].0, Event::MappingEnd) {
                let no = events[*i].1;
                let (Node::Scalar(k) | Node::Quoted(k)) = tree(events, i)? else {
                    return fail(no, "a key must be one plain value");
                };
                if map.iter().any(|(_, have, _)| *have == k) {
                    return fail(no, format!("{k} is set twice"));
                }
                let v = tree(events, i)?;
                map.push((no, k, v));
            }
            *i += 1;
            Ok(Node::Map(map))
        }
        _ => fail(*no, "unexpected YAML event"),
    }
}

#[cfg(test)]
mod main_judged {
    use super::*;

    const HEAD: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n";

    #[test]
    fn main_judged_records_come_from_squad_yaml_else_the_defaults() {
        let own = format!("{HEAD}  records:\n    - notes/**\n    - \"*.txt\"\n");
        assert!(parse(&own).is_ok(), "{own}");
        assert_eq!(
            config::records(node, &own).unwrap().unwrap(),
            ["notes/**", "*.txt"]
        );
        let off = format!("{HEAD}  records: []\n");
        assert_eq!(config::records(node, &off).unwrap(), Some(Vec::new()));
        let none = format!("{HEAD}  workers: 2\n");
        assert_eq!(config::records(node, &none).unwrap(), None);
        assert_eq!(
            crate::ops::RECORDS,
            [
                "metrics/**",
                "runs/**",
                "reports/**",
                "queue/**",
                ".claude/squad/**",
                "llm-wiki/**",
                "*.md"
            ]
        );
        let bad = format!("{HEAD}  records:\n    k: v\n");
        assert!(parse(&bad).is_err());
    }
}

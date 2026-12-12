use crate::json::{parse as parse_json, Value};
use std::fmt;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub workers_max: u32,
    pub cards_dir: String,
    pub repos: Vec<String>,
    pub worker_command: Vec<String>,
    pub worker_resume: Vec<String>,
    pub name: String,
    pub lead: String,
    pub test_command: Vec<String>,
    pub test_fix_rounds: u32,
    pub test_steps: bool,
    pub test_diff_gates: bool,
    pub test_red_green: bool,
    pub ship_sections: bool,
    pub ship_merge: bool,
    pub ship_review: bool,
    pub worktree_repo: bool,
    pub telemetry: bool,
    pub telemetry_file: String,
    pub secrets: Vec<(String, String)>,
    pub rust: bool,
    pub limits: Limits,
    pub review: Review,
    pub pass_command: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub permission_mode: String,
    pub settings: String,
    pub timeout_minutes: f64,
    pub drop_env: Vec<String>,
    pub test_first: bool,
    pub env: Vec<(String, String)>,
}

impl Default for Agent {
    fn default() -> Self {
        Agent {
            permission_mode: "acceptEdits".into(),
            settings: String::new(),
            timeout_minutes: 120.0,
            drop_env: Vec::new(),
            test_first: false,
            env: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Jail {
    pub on: bool,
    pub hide: Vec<String>,
}

impl Default for Jail {
    fn default() -> Self {
        Jail {
            on: true,
            hide: Vec::new(),
        }
    }
}

/// `spec.review`: the review loop of docs/engine.md. `loop_on` is `loop` in squad.yaml.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Review {
    pub loop_on: bool,
    pub max_rounds: u32,
}

impl Default for Review {
    fn default() -> Self {
        Review {
            loop_on: false,
            max_rounds: 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub pass_seconds: f64,
    pub quiet_ask_seconds: f64,
    pub quiet_stop_seconds: f64,
    pub sleep_min_seconds: f64,
    pub lease_seconds: f64,
    pub heartbeat_max_seconds: f64,
    pub restart_max: f64,
    pub max_failures: f64,
    pub usage_limit_hold_seconds: f64,
    pub max_bytes: f64,
    pub starts_per_week: f64,
}

pub const LIMIT_KEYS: [&str; 11] = [
    "watch.passSeconds",
    "watch.quietAskSeconds",
    "watch.quietStopSeconds",
    "watch.sleepMinSeconds",
    "lease.seconds",
    "lease.heartbeatMaxSeconds",
    "retries.restartMax",
    "retries.maxFailures",
    "retries.usageLimitHoldSeconds",
    "attachments.maxBytes",
    "starts.perWeek",
];

pub const LIMIT_ENV: [(&str, &str); 4] = [
    ("SQUAD_LEASE_SEC", "lease.seconds"),
    ("SQUAD_HEARTBEAT_MAX_SEC", "lease.heartbeatMaxSeconds"),
    ("SQUAD_WATCH_SEC", "watch.passSeconds"),
    ("SQUAD_LIMIT_SEC", "retries.usageLimitHoldSeconds"),
];

pub const RESERVED_KINDS: [&str; 5] = ["Blueprint", "Worker", "Automation", "Runner", "Scorer"];
const KINDS: [&str; 4] = ["Squad", "Machine", "Jobs", "ChiefRules"];
pub const CHIEF_KINDS: [&str; 3] = [
    "requeue-after-merged",
    "drop-after-cancelled",
    "retry-flaky",
];

impl Default for Limits {
    fn default() -> Self {
        Limits {
            pass_seconds: 300.0,
            quiet_ask_seconds: 900.0,
            quiet_stop_seconds: 1800.0,
            sleep_min_seconds: 60.0,
            lease_seconds: 300.0,
            heartbeat_max_seconds: 3600.0,
            restart_max: 3.0,
            max_failures: 3.0,
            usage_limit_hold_seconds: 600.0,
            max_bytes: 20_971_520.0,
            starts_per_week: 0.0,
        }
    }
}

impl Limits {
    pub fn get(&self, key: &str) -> Option<f64> {
        let mut l = *self;
        l.slot(key).map(|v| *v)
    }

    pub fn set(&mut self, key: &str, n: f64) -> bool {
        self.slot(key).map(|v| *v = n).is_some()
    }

    fn slot(&mut self, key: &str) -> Option<&mut f64> {
        Some(match key {
            "watch.passSeconds" => &mut self.pass_seconds,
            "watch.quietAskSeconds" => &mut self.quiet_ask_seconds,
            "watch.quietStopSeconds" => &mut self.quiet_stop_seconds,
            "watch.sleepMinSeconds" => &mut self.sleep_min_seconds,
            "lease.seconds" => &mut self.lease_seconds,
            "lease.heartbeatMaxSeconds" => &mut self.heartbeat_max_seconds,
            "retries.restartMax" => &mut self.restart_max,
            "retries.maxFailures" => &mut self.max_failures,
            "retries.usageLimitHoldSeconds" => &mut self.usage_limit_hold_seconds,
            "attachments.maxBytes" => &mut self.max_bytes,
            "starts.perWeek" => &mut self.starts_per_week,
            _ => return None,
        })
    }

    pub fn with_valid_env(self, env: &dyn Fn(&str) -> Option<String>) -> Self {
        LIMIT_ENV.iter().fold(self, |l, (name, _)| {
            let one = |n: &str| if n == *name { env(n) } else { None };
            l.with_env(&one).unwrap_or(l)
        })
    }

    pub fn with_env(mut self, env: &dyn Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        for (name, key) in LIMIT_ENV {
            if let Some(t) = env(name) {
                match t.trim().parse::<f64>() {
                    Ok(n) if n > 0.0 && n.is_finite() => self.set(key, n),
                    _ => {
                        return fail(0, format!("{name} is {t:?}, not a number above 0"))
                            .map_err(|e| e.in_file("env"))
                    }
                };
            }
        }
        Ok(self)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pipeline {
    pub runs: String,
    pub new_run: Vec<String>,
    pub worker: Vec<String>,
    pub evidence: Vec<String>,
    pub verdict: Vec<String>,
    pub ship: Vec<String>,
    pub forge: Vec<String>,
    pub hooks_lease: Vec<String>,
    pub hooks_stop: Vec<String>,
}

fn words(w: &[&str]) -> Vec<String> {
    w.iter().map(|s| s.to_string()).collect()
}

impl Default for Pipeline {
    fn default() -> Self {
        Pipeline {
            runs: "runs".into(),
            new_run: words(&["bin/new-run", "{repo}"]),
            worker: words(&[
                "bin/drain",
                "--root",
                "{root}",
                "--card",
                "{card}",
                "--name",
                "{key}",
            ]),
            evidence: words(&["bin/evidence", "{repo}", "{task_id}"]),
            verdict: words(&["bin/verdict-json", "{task_id}"]),
            ship: words(&["bin/ship-run", "{repo}", "{task_id}"]),
            forge: words(&["bin/corrections", "adapter"]),
            hooks_lease: words(&["squad", "lease", "{project}", "{key}"]),
            hooks_stop: Vec::new(),
        }
    }
}

impl Pipeline {
    pub const BUILTIN_WORKER: [&str; 4] = ["{squad}", "work", "{project}", "{key}"];

    pub fn is_builtin(&self) -> bool {
        self.worker == Self::BUILTIN_WORKER
    }

    pub fn builtin() -> Self {
        Pipeline {
            runs: "runs".into(),
            new_run: Vec::new(),
            worker: words(&Self::BUILTIN_WORKER),
            evidence: Vec::new(),
            verdict: Vec::new(),
            ship: Vec::new(),
            forge: Vec::new(),
            hooks_lease: Vec::new(),
            hooks_stop: Vec::new(),
        }
    }
}

pub const AT_START: [&str; 2] = ["login", "boot"];
// ponytail: known token prefixes only; the core may not name a forge, so fine-grained forge tokens pass this scan.
const TOKEN_MARKS: [&str; 6] = ["glpat-", "ghp_", "gho_", "ghs_", "sk-ant-", "xoxb-"];

impl Default for Config {
    fn default() -> Self {
        Config {
            workers_max: 3,
            cards_dir: "cards".into(),
            repos: Vec::new(),
            worker_command: Vec::new(),
            worker_resume: vec!["--resume".into(), "{session}".into()],
            name: String::new(),
            lead: String::new(),
            test_command: Vec::new(),
            test_fix_rounds: 0,
            test_steps: false,
            test_diff_gates: false,
            test_red_green: false,
            ship_sections: false,
            worktree_repo: false,
            telemetry: false,
            telemetry_file: String::new(),
            ship_merge: false,
            ship_review: false,
            secrets: Vec::new(),
            rust: false,
            limits: Limits::default(),
            review: Review::default(),
            pass_command: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    pub file: String,
    pub name: String,
    pub workers_max: Option<(u32, usize)>,
    pub load_max: Option<(f64, usize)>,
    pub schedules: Vec<Schedule>,
    pub projects: Vec<Project>,
    pub secrets: Vec<(String, String)>,
    pub path: String,
    pub chief_every: Option<(u32, usize)>,
    pub chief_notify: Vec<String>,
    pub chief_talk: ChiefTalk,
    pub wake: Wake,
    pub remote: Remote,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Remote {
    pub host: String,
    pub user: String,
    pub port: Option<u16>,
    pub identity: String,
}

pub fn remote_host_ok(t: &str) -> bool {
    (1..=253).contains(&t.len())
        && !t.starts_with('-')
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:_".contains(&b))
}

pub fn remote_user_ok(t: &str) -> bool {
    (1..=64).contains(&t.len())
        && !t.starts_with('-')
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

pub fn remote_identity_ok(t: &str) -> bool {
    (t.starts_with('/') || t.starts_with("~/"))
        && t.len() <= 1024
        && !t.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn remote(v: Node, no: usize) -> Result<Remote, ConfigError> {
    let mut r = Remote::default();
    for (no, k, v) in fields(v, no, "spec.remote")? {
        let what = format!("spec.remote.{k}");
        let (t, ok, want) = match k.as_str() {
            "host" => (
                text_of(v, no, &what)?,
                remote_host_ok as fn(&str) -> bool,
                "a host name or address of letters, digits and . - : _, not starting with -",
            ),
            "user" => (
                filled(v, no, &what)?,
                remote_user_ok as fn(&str) -> bool,
                "a name of letters, digits and . _ -, not starting with -",
            ),
            "identity" => (
                filled(v, no, &what)?,
                remote_identity_ok as fn(&str) -> bool,
                "an absolute path or one starting with ~/, with no space or control character",
            ),
            "port" => {
                let t = bare(v, no, &what)?;
                let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
                match t.parse::<u16>() {
                    Ok(n) if digits && n > 0 => r.port = Some(n),
                    _ => {
                        let why = format!("{what} is {t}, not a whole number from 1 to 65535");
                        return fail(no, why);
                    }
                }
                continue;
            }
            _ => return fail(no, format!("unknown key {what}")),
        };
        if k == "host" && t.is_empty() {
            continue;
        }
        if !ok(&t) {
            return fail(no, format!("{what} is {t:?}, not {want}"));
        }
        match k.as_str() {
            "host" => r.host = t,
            "user" => r.user = t,
            _ => r.identity = t,
        }
    }
    Ok(r)
}

/// The chief's conversation, memory and heartbeat switches (`spec.chief` in machine.yaml).
#[derive(Clone, Debug, PartialEq)]
pub struct ChiefTalk {
    pub enabled: bool,
    /// 0: no heartbeat; else at least 15.
    pub wake_minutes: u32,
    pub memory: bool,
    pub timeout_seconds: u32,
}

impl Default for ChiefTalk {
    fn default() -> Self {
        ChiefTalk {
            enabled: true,
            wake_minutes: 0,
            memory: true,
            timeout_seconds: 300,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wake {
    pub notify: Vec<String>,
    pub max_per_hour: u32,
    pub coordinator: Vec<String>,
}

impl Default for Wake {
    fn default() -> Self {
        Wake {
            notify: Vec::new(),
            max_per_hour: crate::wake::PER_HOUR,
            coordinator: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schedule {
    pub name: String,
    pub every: String,
    pub at: String,
    pub command: Vec<String>,
    pub project: String,
    pub log: String,
    pub line: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Project {
    pub name: String,
    pub path: String,
    pub line: usize,
}

#[derive(Debug, PartialEq)]
pub struct ConfigError {
    pub file: String,
    pub line: usize,
    pub msg: String,
}

impl ConfigError {
    pub fn in_file(mut self, file: impl Into<String>) -> Self {
        self.file = file.into();
        self
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}:{}: {}", self.file, self.line, self.msg)
    }
}

fn fail<T>(line: usize, msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError {
        file: String::new(),
        line,
        msg: msg.into(),
    })
}

#[derive(Clone, Debug)]
pub enum Node {
    Scalar(String),
    Quoted(String),
    List(Vec<(usize, Node)>),
    Map(Vec<(usize, String, Node)>),
}

pub type Fields = Vec<(usize, String, Node)>;

pub type Yaml = fn(&str) -> Result<Node, ConfigError>;

struct Line {
    no: usize,
    indent: usize,
    text: String,
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

pub fn records(yaml: Yaml, text: &str) -> Result<Option<Vec<String>>, ConfigError> {
    let (_, spec) = resource(checked(yaml, text)?, "Squad")?;
    match spec.into_iter().find(|(_, k, _)| k == "records") {
        Some((no, _, v)) => plain(items(v, no, "spec.records")?).map(Some),
        None => Ok(None),
    }
}

// ponytail: a port's spec.sources error rides as the list's last item so the spec walk reports it in file order.
pub const SOURCE_ERROR: &str = "\0spec.sources error\0";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskSource {
    pub name: String,
    pub kind: String,
    pub into: String,
    pub every: String,
    pub site: String,
    pub query: String,
    pub auth: Vec<(String, String)>,
    pub by_component: Vec<(String, String)>,
    pub by_label: Vec<(String, String)>,
    pub default_repo: String,
    pub repos: Vec<String>,
    pub labels: Vec<String>,
    pub assignee: Vec<String>,
    pub in_progress: String,
    pub line: usize,
}

fn cards_node() -> Node {
    let row = |k: &str, v: &str| (0, k.to_string(), Node::Scalar(v.into()));
    Node::Map(vec![
        row("name", "cards"),
        row("kind", "cards"),
        row("into", "owner"),
    ])
}

fn source_nodes(yaml: Yaml, file: &str) -> Result<Vec<(usize, Node)>, ConfigError> {
    let (_, _, sources) = squad_sources(yaml, file).map_err(|e| e.in_file("squad.yaml"))?;
    let mut out = match sources {
        Some((no, v)) => items(v, no, "spec.sources").map_err(|e| e.in_file("squad.yaml"))?,
        None => Vec::new(),
    };
    if !out.iter().any(|(_, n)| text(get(n, "kind")) == "cards") {
        out.insert(0, (0, cards_node()));
    }
    Ok(out)
}

pub fn sources(yaml: Yaml, text: &str) -> Result<Vec<TaskSource>, ConfigError> {
    Ok(source_nodes(yaml, text)?
        .iter()
        .map(|(no, n)| read_source(n, *no))
        .collect())
}

pub fn with_sources(shown: Value, yaml: Yaml, applied: Option<&str>) -> Result<Value, ConfigError> {
    let list = match applied {
        Some(t) => source_nodes(yaml, t)?,
        None => vec![(0, cards_node())],
    };
    let Value::Obj(mut rows) = shown else {
        return Ok(shown);
    };
    let list = list.iter().map(|(_, n)| node_json(n)).collect();
    rows.push(("sources".into(), Value::Arr(list)));
    Ok(Value::Obj(rows))
}

fn get<'a>(n: &'a Node, key: &str) -> Option<&'a Node> {
    match n {
        Node::Map(m) => m.iter().find(|(_, k, _)| k == key).map(|(_, _, v)| v),
        _ => None,
    }
}

fn text(n: Option<&Node>) -> String {
    match n {
        Some(Node::Scalar(s) | Node::Quoted(s)) => s.clone(),
        _ => String::new(),
    }
}

fn texts(n: Option<&Node>) -> Vec<String> {
    match n {
        Some(Node::List(l)) => l.iter().map(|(_, v)| text(Some(v))).collect(),
        _ => Vec::new(),
    }
}

fn pairs(n: Option<&Node>) -> Vec<(String, String)> {
    match n {
        Some(Node::Map(m)) => m
            .iter()
            .map(|(_, k, v)| (k.clone(), text(Some(v))))
            .collect(),
        _ => Vec::new(),
    }
}

fn read_source(n: &Node, line: usize) -> TaskSource {
    let repo = get(n, "repo");
    let at = |k: &str| text(get(n, k));
    TaskSource {
        name: at("name"),
        kind: at("kind"),
        into: at("into"),
        every: at("every"),
        site: at("site"),
        query: at("query"),
        auth: pairs(get(n, "auth")),
        by_component: pairs(repo.and_then(|r| get(r, "byComponent"))),
        by_label: pairs(repo.and_then(|r| get(r, "byLabel"))),
        default_repo: text(repo.and_then(|r| get(r, "default"))),
        repos: texts(get(n, "repos")),
        labels: texts(get(n, "labels")),
        assignee: texts(get(n, "assignee")),
        in_progress: text(get(n, "statuses").and_then(|s| get(s, "inProgress"))),
        line,
    }
}

fn node_json(n: &Node) -> Value {
    match n {
        Node::Scalar(s) | Node::Quoted(s) if s.is_empty() => Value::Null,
        Node::Scalar(s) | Node::Quoted(s) => Value::str(s),
        Node::List(l) => Value::Arr(l.iter().map(|(_, v)| node_json(v)).collect()),
        Node::Map(m) => Value::Obj(
            m.iter()
                .map(|(_, k, v)| (k.clone(), node_json(v)))
                .collect(),
        ),
    }
}

pub fn parse(yaml: Yaml, text: &str) -> Result<Config, ConfigError> {
    parse_with_pipeline(yaml, text).map(|(c, _)| c)
}

pub fn parse_with_pipeline(yaml: Yaml, text: &str) -> Result<(Config, Pipeline), ConfigError> {
    squad(yaml, text).map_err(|e| e.in_file("squad.yaml"))
}

fn checked(yaml: Yaml, text: &str) -> Result<Node, ConfigError> {
    let root = yaml(text)?;
    secrets_in(&root, "", 1)?;
    Ok(root)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Jobs {
    pub name: String,
    pub checkout: String,
    pub pick: Vec<String>,
    pub schedules: Vec<Schedule>,
}

pub fn parse_jobs(text: &str) -> Result<Jobs, ConfigError> {
    jobs(text).map_err(|e| e.in_file("jobs.yaml"))
}

fn jobs(text: &str) -> Result<Jobs, ConfigError> {
    let (name, spec) = resource(doc(text)?, "Jobs")?;
    let mut out = Jobs {
        name,
        ..Jobs::default()
    };
    let mut pick_line = 0;
    for (no, k, v) in spec {
        match k.as_str() {
            "schedules" => out.schedules = schedules(v, no)?,
            "pick" => (out.pick, pick_line) = (argv(v, no, "spec.pick")?, no),
            "checkout" => out.checkout = filled(v, no, "spec.checkout")?,
            _ => return fail(no, format!("unknown key spec.{k}")),
        }
    }
    if let Some(s) = out.schedules.iter().find(|s| !s.project.is_empty()) {
        let why = format!(
            "job {}: a job runs in the project of its jobs.yaml; drop project",
            s.name
        );
        return fail(s.line, why);
    }
    match out
        .pick
        .iter()
        .find(|p| !out.schedules.iter().any(|s| &s.name == *p))
    {
        Some(p) => fail(pick_line, format!("pick names {p}, not a job of this file")),
        None => Ok(out),
    }
}

fn schedules(v: Node, no: usize) -> Result<Vec<Schedule>, ConfigError> {
    let mut out: Vec<Schedule> = Vec::new();
    for (no, item) in items(v, no, "spec.schedules")? {
        let s = schedule(item, no)?;
        if let Some(first) = out.iter().find(|o| o.name == s.name) {
            let why = format!(
                "schedule {} is set twice (first at line {})",
                s.name, first.line
            );
            return fail(no, why);
        }
        out.push(s);
    }
    Ok(out)
}

pub fn parse_machine(text: &str) -> Result<Machine, ConfigError> {
    machine(text)
        .map(|(m, wake)| Machine { wake, ..m })
        .map_err(|e| e.in_file("machine.yaml"))
}

pub fn parse_wake(text: &str) -> Result<Wake, ConfigError> {
    machine(text)
        .map(|(_, w)| w)
        .map_err(|e| e.in_file("machine.yaml"))
}

pub fn lines(yaml: Yaml, text: &str) -> Result<Vec<(String, usize)>, ConfigError> {
    fn walk(n: &Node, path: &str, out: &mut Vec<(String, usize)>) {
        if let Node::Map(m) = n {
            for (no, k, v) in m {
                let p = dotted(path, k);
                out.push((p.clone(), *no));
                walk(v, &p, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(&checked(yaml, text)?, "", &mut out);
    Ok(out)
}

fn dotted(path: &str, k: &str) -> String {
    if path.is_empty() {
        k.to_string()
    } else {
        format!("{path}.{k}")
    }
}

pub fn check_paths(m: &Machine, base: &Path, home: Option<&Path>) -> Result<(), ConfigError> {
    for p in &m.projects {
        let full = match (p.path.strip_prefix("~/"), home) {
            (Some(rest), Some(h)) => h.join(rest),
            _ => base.join(&p.path),
        };
        if !full.is_dir() {
            let why = format!("project {}: path {} does not exist", p.name, p.path);
            return fail(p.line, why).map_err(|e| e.in_file(m.file.clone()));
        }
    }
    Ok(())
}

// ponytail: machine.yaml and jobs.yaml keep this YAML subset parser; squad.yaml goes through the Yaml port.
fn doc(text: &str) -> Result<Node, ConfigError> {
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
        let (indent, text) = (body.len() - trimmed.len(), trimmed.trim_end());
        if let Some(rest) = text.strip_prefix('-').filter(|_| is_item(text)) {
            let content = rest.trim_start();
            let bare = |k: &str| {
                !k.is_empty()
                    && k.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            };
            if !content.starts_with(['[', '-']) && key_of(content).is_some_and(|(k, _)| bare(k)) {
                lines.push(Line {
                    no,
                    indent,
                    text: "-".into(),
                });
                lines.push(Line {
                    no,
                    indent: indent + 1 + rest.len() - content.len(),
                    text: content.into(),
                });
                continue;
            }
        }
        lines.push(Line {
            no,
            indent,
            text: text.into(),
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
    secrets_in(&root, "", 1)?;
    Ok(root)
}

fn secrets_in(n: &Node, path: &str, no: usize) -> Result<(), ConfigError> {
    match n {
        Node::Scalar(s) | Node::Quoted(s)
            if !reference(s) && TOKEN_MARKS.iter().any(|m| s.contains(m)) =>
        {
            fail(
                no,
                format!(
                    "{path} holds a secret as a value; give a reference: env:NAME or keychain:NAME"
                ),
            )
        }
        Node::Scalar(_) | Node::Quoted(_) => Ok(()),
        Node::List(items) => items
            .iter()
            .try_for_each(|(no, v)| secrets_in(v, path, *no)),
        Node::Map(m) => m
            .iter()
            .try_for_each(|(no, k, v)| secrets_in(v, &dotted(path, k), *no)),
    }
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
            let (no, v) = (l.no, l.text[1..].trim());
            *i += 1;
            if v.is_empty() {
                match lines.get(*i) {
                    Some(n) if n.indent > indent => items.push((no, block(lines, i, n.indent)?)),
                    _ => return fail(no, "a list item is empty"),
                }
                continue;
            }
            if v.starts_with('[') || is_item(v) {
                return fail(no, "a list item must be a plain value");
            }
            items.push((no, Node::Scalar(scalar(v, no)?)));
        }
        return Ok(Node::List(items));
    }
    let mut map: Fields = Vec::new();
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
    if let Some(at) = text.find(": ") {
        return Some((&text[..at], text[at + 2..].trim()));
    }
    text.strip_suffix(':').map(|k| (k, ""))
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
        items.push((no, Node::Scalar(scalar(part, no)?)));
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

fn resource(root: Node, want: &str) -> Result<(String, Fields), ConfigError> {
    let (mut api, mut kind, mut name, mut spec) = (None, None, String::new(), Vec::new());
    for (no, k, v) in fields(root, 1, "the document")? {
        match k.as_str() {
            "apiVersion" => api = Some((no, text_of(v, no, &k)?)),
            "kind" => kind = Some((no, text_of(v, no, &k)?)),
            "metadata" => {
                for (no, k, v) in fields(v, no, "metadata")? {
                    match k.as_str() {
                        "name" => name = text_of(v, no, "metadata.name")?,
                        _ => return fail(no, format!("unknown key metadata.{k}")),
                    }
                }
            }
            "spec" => spec = fields(v, no, "spec")?,
            "status" => return fail(
                no,
                "status is written by squad into its state dir; a committed file holds spec only",
            ),
            _ => return fail(no, format!("unknown key {k}")),
        }
    }
    match api {
        Some((_, a)) if a == "squad/v1" => {}
        Some((no, a)) => return fail(no, format!("apiVersion is {a}, not squad/v1")),
        None => return fail(1, "apiVersion: squad/v1 is missing"),
    }
    match kind {
        Some((_, k)) if k == want => Ok((name, spec)),
        Some((no, k)) if RESERVED_KINDS.contains(&k.as_str()) => {
            fail(no, format!("kind {k}: reserved, not supported yet"))
        }
        Some((no, k)) if !KINDS.contains(&k.as_str()) => fail(no, format!("unknown kind {k}")),
        Some((no, k)) => fail(no, format!("kind is {k}, not {want}")),
        None => fail(1, format!("kind: {want} is missing")),
    }
}

fn squad(yaml: Yaml, text: &str) -> Result<(Config, Pipeline), ConfigError> {
    squad_sources(yaml, text).map(|(c, p, _)| (c, p))
}

type Parsed = (Config, Pipeline, Option<(usize, Node)>);

fn squad_sources(yaml: Yaml, text: &str) -> Result<Parsed, ConfigError> {
    let (name, spec) = resource(checked(yaml, text)?, "Squad")?;
    let mut cfg = Config {
        name,
        ..Config::default()
    };
    let (mut pl, mut own_worker) = (Pipeline::default(), false);
    let (mut quiet_line, mut sources) = (0, None);
    let mut agent_seen = None;
    for (no, k, v) in spec {
        match k.as_str() {
            "pipeline" => own_worker = pipeline(&mut pl, v, no)?,
            // ponytail: squad-adapters' YAML port checks spec.sources (core names no forge); another port checks none.
            "sources" => {
                if let Node::List(l) = &v {
                    if let Some((no, Node::Quoted(m))) = l.last() {
                        if let Some(why) = m.strip_prefix(SOURCE_ERROR) {
                            return fail(*no, why.to_string());
                        }
                    }
                }
                sources = Some((no, v))
            }
            "watch" | "lease" | "retries" | "attachments" | "starts" => {
                for (no, f, v) in fields(v, no, &format!("spec.{k}"))? {
                    let key = format!("{k}.{f}");
                    if key == "watch.passCommand" {
                        cfg.pass_command = match v {
                            Node::List(items) => plain(items)?,
                            Node::Scalar(s) if s.is_empty() => Vec::new(),
                            _ => {
                                return fail(no, "spec.watch.passCommand must be a list of strings")
                            }
                        };
                        continue;
                    }
                    let t = bare(v, no, &format!("spec.{key}"))?;
                    let n = match t.parse::<u64>() {
                        Ok(n) if n > 0 && t.bytes().all(|b| b.is_ascii_digit()) => n as f64,
                        _ => {
                            let why = format!("spec.{key} is {t}, not a whole number above 0");
                            return fail(no, why);
                        }
                    };
                    if !cfg.limits.set(&key, n) {
                        return fail(no, format!("unknown key spec.{key}"));
                    }
                    if key.starts_with("watch.quiet") {
                        quiet_line = no;
                    }
                }
            }
            "review" => {
                for (no, f, v) in fields(v, no, "spec.review")? {
                    let at = format!("spec.review.{f}");
                    let t = bare(v, no, &at)?;
                    match f.as_str() {
                        "loop" => match t.as_str() {
                            "true" => cfg.review.loop_on = true,
                            "false" => cfg.review.loop_on = false,
                            _ => return fail(no, format!("{at} is {t}, not true or false")),
                        },
                        "maxRounds" => match t.parse::<u32>() {
                            Ok(n)
                                if (1..=5).contains(&n)
                                    && t.bytes().all(|b| b.is_ascii_digit()) =>
                            {
                                cfg.review.max_rounds = n
                            }
                            _ => {
                                let why = format!("{at} is {t}, not a whole number from 1 to 5");
                                return fail(no, why);
                            }
                        },
                        _ => return fail(no, format!("unknown key {at}")),
                    }
                }
            }
            "workers" => {
                if let Some((n, _)) = max_of(v, no, "spec.workers", 10)? {
                    cfg.workers_max = n;
                }
            }
            "worker" => {
                for (no, k, v) in fields(v, no, "spec.worker")? {
                    let at = format!("spec.worker.{k}");
                    match k.as_str() {
                        "command" => cfg.worker_command = argv(v, no, &at)?,
                        "resume" => cfg.worker_resume = argv(v, no, &at)?,
                        "jail" | "hide" => jail_key(&mut Jail::default(), &k, v, no)?,
                        _ => return fail(no, format!("unknown key {at}")),
                    }
                }
            }
            "cardsDir" => cfg.cards_dir = filled(v, no, "spec.cardsDir")?,
            "repos" => cfg.repos = plain(items(v, no, "spec.repos")?)?,
            "records" => drop(plain(items(v, no, "spec.records")?)?),
            "lead" => cfg.lead = filled(v, no, "spec.lead")?,
            "merge" | "verify" => {
                let why = format!(
                    "spec.{k}: per-repo {k} rules live in the repo's settings.yaml, not in squad.yaml"
                );
                return fail(no, why);
            }
            "test" => {
                for (no, k, v) in fields(v, no, "spec.test")? {
                    match k.as_str() {
                        "command" => {
                            if cfg.test_steps {
                                return fail(no, STEPS_OR_COMMAND);
                            }
                            cfg.test_command = argv(v, no, "spec.test.command")?
                        }
                        "steps" => {
                            match bare(v, no, "spec.test.steps")?.as_str() {
                                "repo" => cfg.test_steps = true,
                                t => {
                                    let why = format!("spec.test.steps is {t}, not repo");
                                    return fail(no, why);
                                }
                            }
                            if !cfg.test_command.is_empty() {
                                return fail(no, STEPS_OR_COMMAND);
                            }
                        }
                        "fixRounds" => {
                            let t = bare(v, no, "spec.test.fixRounds")?;
                            match t.parse::<u32>() {
                                Ok(n) if n <= 2 && t.bytes().all(|b| b.is_ascii_digit()) => {
                                    cfg.test_fix_rounds = n
                                }
                                _ => {
                                    let why = format!(
                                        "spec.test.fixRounds is {t}, not a whole number from 0 to 2"
                                    );
                                    return fail(no, why);
                                }
                            }
                        }
                        "diffGates" => cfg.test_diff_gates = flag(v, no, "spec.test.diffGates")?,
                        "redGreen" => cfg.test_red_green = flag(v, no, "spec.test.redGreen")?,
                        _ => return fail(no, format!("unknown key spec.test.{k}")),
                    }
                }
            }
            "ship" => {
                for (no, k, v) in fields(v, no, "spec.ship")? {
                    match k.as_str() {
                        "body" => {
                            cfg.ship_sections = match bare(v, no, "spec.ship.body")?.as_str() {
                                "default" => false,
                                "sections" => true,
                                t => {
                                    let why =
                                        format!("spec.ship.body is {t}, not default or sections");
                                    return fail(no, why);
                                }
                            }
                        }
                        "merge" => {
                            cfg.ship_merge = match bare(v, no, "spec.ship.merge")?.as_str() {
                                "off" => false,
                                "rules" => true,
                                t => {
                                    let why = format!("spec.ship.merge is {t}, not off or rules");
                                    return fail(no, why);
                                }
                            }
                        }
                        "review" => {
                            cfg.ship_review = match bare(v, no, "spec.ship.review")?.as_str() {
                                "off" => false,
                                "risk" => true,
                                t => {
                                    let why = format!("spec.ship.review is {t}, not off or risk");
                                    return fail(no, why);
                                }
                            }
                        }
                        _ => return fail(no, format!("unknown key spec.ship.{k}")),
                    }
                }
            }
            "worktree" => {
                cfg.worktree_repo = match bare(v, no, "spec.worktree")?.as_str() {
                    "root" => false,
                    "repo" => true,
                    t => return fail(no, format!("spec.worktree is {t}, not root or repo")),
                }
            }
            "telemetry" => {
                for (no, k, v) in fields(v, no, "spec.telemetry")? {
                    match k.as_str() {
                        "enabled" => cfg.telemetry = flag(v, no, "spec.telemetry.enabled")?,
                        "file" => {
                            cfg.telemetry_file = bare(v, no, "spec.telemetry.file")?;
                            if cfg.telemetry_file.is_empty() {
                                return fail(no, "spec.telemetry.file is empty");
                            }
                        }
                        _ => return fail(no, format!("unknown key spec.telemetry.{k}")),
                    }
                }
            }
            "secrets" => cfg.secrets = secrets(v, no)?,
            "agent" => agent_seen = Some(agent_block(v, no)?),
            "rust" => {
                cfg.rust = match bare(v, no, "spec.rust")?.as_str() {
                    "true" => true,
                    "false" => false,
                    t => return fail(no, format!("spec.rust is {t}, not true or false")),
                }
            }
            _ => return fail(no, format!("unknown key spec.{k}")),
        }
    }
    if let Some((a, lines)) = &agent_seen {
        for ((var, secret), no) in a.env.iter().zip(lines) {
            let at = format!("spec.agent.env.{var}");
            if !cfg.secrets.iter().any(|(name, _)| name == secret) {
                let why = format!("{at} is {secret}, not a name in spec.secrets");
                return fail(*no, why);
            }
            if a.drop_env.contains(var) {
                return fail(*no, format!("{at} is also in spec.agent.dropEnv"));
            }
        }
    }
    let l = &cfg.limits;
    if l.quiet_stop_seconds <= l.quiet_ask_seconds {
        let why = format!(
            "spec.watch.quietStopSeconds is {}, not above spec.watch.quietAskSeconds {}",
            l.quiet_stop_seconds, l.quiet_ask_seconds
        );
        return fail(quiet_line, why);
    }
    if !own_worker && !cfg.worker_command.is_empty() {
        pl.worker = cfg.worker_command.clone();
    }
    Ok((cfg, pl, sources))
}

pub fn jail(yaml: Yaml, text: &str) -> Result<Jail, ConfigError> {
    let (_, spec) = resource(checked(yaml, text)?, "Squad")?;
    let mut j = Jail::default();
    for (no, _, v) in spec.into_iter().filter(|(_, k, _)| k == "worker") {
        for (no, k, v) in fields(v, no, "spec.worker")? {
            if k == "jail" || k == "hide" {
                jail_key(&mut j, &k, v, no)?;
            }
        }
    }
    Ok(j)
}

fn jail_key(j: &mut Jail, k: &str, v: Node, no: usize) -> Result<(), ConfigError> {
    let at = format!("spec.worker.{k}");
    if k == "hide" {
        j.hide = plain(items(v, no, &at)?)?;
        if let Some(bad) = j
            .hide
            .iter()
            .find(|p| p.is_empty() || p.starts_with(['/', ':']) || p.split('/').any(|c| c == ".."))
        {
            return fail(no, format!("{at}: {bad:?} is not a path inside the repo"));
        }
        return Ok(());
    }
    j.on = match bare(v, no, &at)?.as_str() {
        "on" => true,
        "off" => false,
        t => return fail(no, format!("{at} is {t}, not on or off")),
    };
    Ok(())
}

pub fn agent(yaml: Yaml, text: &str) -> Result<Agent, ConfigError> {
    let (_, spec) = resource(checked(yaml, text)?, "Squad")?;
    match spec.into_iter().find(|(_, k, _)| k == "agent") {
        Some((no, _, v)) => agent_block(v, no).map(|(a, _)| a),
        None => Ok(Agent::default()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VerifyStep {
    pub name: String,
    pub run: String,
    pub timeout_s: u64,
}

const STEPS_OR_COMMAND: &str =
    "spec.test.steps: repo and spec.test.command are two ways to test; set one";

pub const STEP_TIMEOUT_S: u64 = 900;

pub fn verify_steps(yaml: Yaml, text: &str) -> Result<Vec<VerifyStep>, ConfigError> {
    let root = checked(yaml, text)?;
    let Some((no, v)) = fields(root, 1, "the document")?
        .into_iter()
        .find_map(|(no, k, v)| (k == "verify").then_some((no, v)))
    else {
        return Ok(Vec::new());
    };
    let mut steps: Vec<VerifyStep> = Vec::new();
    for (no, item) in items(v, no, "verify")? {
        let (mut name, mut run, mut timeout_s) = (String::new(), String::new(), STEP_TIMEOUT_S);
        for (no, k, v) in fields(item, no, "a verify step")? {
            let at = format!("verify.{k}");
            match k.as_str() {
                "name" => name = filled(v, no, &at)?,
                "run" => run = filled(v, no, &at)?,
                "timeout_s" => {
                    let t = bare(v, no, &at)?;
                    timeout_s = match t.parse::<u64>() {
                        Ok(n) if n > 0 => n,
                        _ => return fail(no, format!("{at} is {t}, not a whole number above 0")),
                    }
                }
                _ => return fail(no, format!("unknown key {at}")),
            }
        }
        let named = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
        if name.is_empty() || run.is_empty() {
            return fail(no, "a verify step needs a name and a run");
        }
        if !named || name.starts_with('.') {
            return fail(
                no,
                format!("verify step name {name}: use letters, digits, - _ ."),
            );
        }
        if steps.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
            return fail(no, format!("verify step {name} is named twice"));
        }
        steps.push(VerifyStep {
            name,
            run,
            timeout_s,
        });
    }
    Ok(steps)
}

pub fn path_globs(yaml: Yaml, text: &str, key: &str) -> Result<Vec<String>, ConfigError> {
    match fields(checked(yaml, text)?, 1, "the document")?
        .into_iter()
        .find(|(_, k, _)| k == key)
    {
        Some((no, _, v)) => plain(items(v, no, key)?),
        None => Ok(Vec::new()),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MergeRules {
    pub owners: Vec<String>,
    pub max_risk: String,
    pub hold: Vec<String>,
    pub ci_required: bool,
    pub ci_timeout_s: u64,
}

pub const RISKS: [&str; 3] = ["low", "medium", "high"];
pub const CI_TIMEOUT_S: u64 = 1200;

pub fn merge_rules(yaml: Yaml, text: &str) -> Result<Option<MergeRules>, ConfigError> {
    let Some((no, v)) = fields(checked(yaml, text)?, 1, "the document")?
        .into_iter()
        .find_map(|(no, k, v)| (k == "merge").then_some((no, v)))
    else {
        return Ok(None);
    };
    let mut r = MergeRules {
        owners: Vec::new(),
        max_risk: "low".into(),
        hold: Vec::new(),
        ci_required: true,
        ci_timeout_s: CI_TIMEOUT_S,
    };
    for (no, k, v) in fields(v, no, "merge")? {
        let at = format!("merge.{k}");
        match k.as_str() {
            "owners" => r.owners = plain(items(v, no, &at)?)?,
            "hold" => r.hold = plain(items(v, no, &at)?)?,
            "max_risk" => {
                r.max_risk = bare(v, no, &at)?;
                if !RISKS.contains(&r.max_risk.as_str()) {
                    return fail(
                        no,
                        format!("{at} is {}, not low, medium or high", r.max_risk),
                    );
                }
            }
            "ci_required" => {
                r.ci_required = match bare(v, no, &at)?.as_str() {
                    "true" => true,
                    "false" => false,
                    t => return fail(no, format!("{at} is {t}, not true or false")),
                }
            }
            "ci_timeout_s" => {
                let t = bare(v, no, &at)?;
                r.ci_timeout_s = match t.parse::<u64>() {
                    Ok(n) if n > 0 => n,
                    _ => return fail(no, format!("{at} is {t}, not a whole number above 0")),
                }
            }
            _ => return fail(no, format!("unknown key {at}")),
        }
    }
    Ok(Some(r))
}

fn flag(v: Node, no: usize, at: &str) -> Result<bool, ConfigError> {
    match bare(v, no, at)?.as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        t => fail(no, format!("{at} is {t}, not true or false")),
    }
}

/// The repo file's `test_files:` command, run with `{files}` replaced by the changed test files; `None` when absent.
pub fn test_files_command(yaml: Yaml, text: &str) -> Result<Option<String>, ConfigError> {
    let Some((no, v)) = fields(checked(yaml, text)?, 1, "the document")?
        .into_iter()
        .find_map(|(no, k, v)| (k == "test_files").then_some((no, v)))
    else {
        return Ok(None);
    };
    let cmd = filled(v, no, "test_files")?;
    match cmd.contains("{files}") {
        true => Ok(Some(cmd)),
        false => fail(
            no,
            "test_files must contain {files}, the place for the test file names",
        ),
    }
}

fn env_name(n: &str) -> bool {
    n.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
        && n.bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

fn agent_block(v: Node, no: usize) -> Result<(Agent, Vec<usize>), ConfigError> {
    let mut a = Agent::default();
    let mut env_lines = Vec::new();
    for (no, k, v) in fields(v, no, "spec.agent")? {
        let at = format!("spec.agent.{k}");
        match k.as_str() {
            "permissionMode" => a.permission_mode = filled(v, no, &at)?,
            "settings" => {
                a.settings = filled(v, no, &at)?;
                let inline = a.settings.trim_start().starts_with('{');
                if inline && !matches!(parse_json(a.settings.trim()), Ok(Value::Obj(_))) {
                    return fail(no, format!("{at} starts with {{ but is not a JSON object"));
                }
            }
            "timeoutMinutes" => {
                let t = bare(v, no, &at)?;
                let decimal = t.bytes().all(|b| b.is_ascii_digit() || b == b'.');
                a.timeout_minutes = match t.parse::<f64>() {
                    Ok(n) if decimal && n > 0.0 && n.is_finite() => n,
                    _ => return fail(no, format!("{at} is {t}, not a number above 0")),
                }
            }
            "dropEnv" => {
                a.drop_env = plain(items(v, no, &at)?)?;
                let name = |n: &str| {
                    n.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                };
                if let Some(bad) = a.drop_env.iter().find(|n| !name(n)) {
                    return fail(
                        no,
                        format!("{at}: {bad} is not an environment variable name"),
                    );
                }
            }
            "testFirst" => {
                a.test_first = match bare(v, no, &at)?.as_str() {
                    "true" => true,
                    "false" => false,
                    t => return fail(no, format!("{at} is {t}, not true or false")),
                }
            }
            "env" => {
                for (no, var, v) in fields(v, no, &at)? {
                    let at = format!("{at}.{var}");
                    if !env_name(&var) {
                        let why = format!(
                            "{at}: {var} is not an environment variable name ([A-Z_][A-Z0-9_]*)"
                        );
                        return fail(no, why);
                    }
                    if a.env.iter().any(|(have, _)| *have == var) {
                        return fail(no, format!("{at} is set twice"));
                    }
                    let secret = bare(v, no, &at)?;
                    a.env.push((var, secret));
                    env_lines.push(no);
                }
            }
            _ => return fail(no, format!("unknown key {at}")),
        }
    }
    Ok((a, env_lines))
}

fn pipeline(pl: &mut Pipeline, v: Node, no: usize) -> Result<bool, ConfigError> {
    let mut own_worker = false;
    let v = match v {
        Node::Scalar(s) | Node::Quoted(s) if s == "builtin" => {
            *pl = Pipeline::builtin();
            return Ok(true);
        }
        Node::Scalar(s) | Node::Quoted(s) if !s.is_empty() => {
            return fail(
                no,
                format!("spec.pipeline is {s}, not builtin or a block of keys"),
            )
        }
        v => v,
    };
    for (no, k, v) in fields(v, no, "spec.pipeline")? {
        let at = format!("spec.pipeline.{k}");
        match k.as_str() {
            "runs" => pl.runs = filled(v, no, &at)?,
            "new_run" => pl.new_run = argv(v, no, &at)?,
            "worker" => (pl.worker, own_worker) = (argv(v, no, &at)?, true),
            "evidence" => pl.evidence = argv(v, no, &at)?,
            "verdict" => pl.verdict = argv(v, no, &at)?,
            "ship" => pl.ship = argv(v, no, &at)?,
            "forge" => pl.forge = argv(v, no, &at)?,
            "hooks" => {
                for (no, k, v) in fields(v, no, &at)? {
                    let at = format!("{at}.{k}");
                    match k.as_str() {
                        "lease" => pl.hooks_lease = argv(v, no, &at)?,
                        "stop" => pl.hooks_stop = argv(v, no, &at)?,
                        _ => return fail(no, format!("unknown key {at}")),
                    }
                }
            }
            _ => return fail(no, format!("unknown key {at}")),
        }
    }
    Ok(own_worker)
}

fn machine(text: &str) -> Result<(Machine, Wake), ConfigError> {
    let (name, spec) = resource(doc(text)?, "Machine")?;
    let mut m = Machine {
        file: "machine.yaml".into(),
        name,
        ..Machine::default()
    };
    let mut wake = Wake::default();
    for (no, k, v) in spec {
        match k.as_str() {
            "workers" => m.workers_max = max_of(v, no, "spec.workers", 20)?,
            "load" => {
                for (no, k, v) in fields(v, no, "spec.load")? {
                    if k != "max" {
                        return fail(no, format!("unknown key spec.load.{k}"));
                    }
                    let t = text_of(v, no, "spec.load.max")?;
                    let decimal = t.bytes().all(|b| b.is_ascii_digit() || b == b'.');
                    match t.parse::<f64>() {
                        Ok(n) if decimal && n > 0.0 && n.is_finite() => m.load_max = Some((n, no)),
                        _ => {
                            return fail(no, format!("spec.load.max is {t}, not a number above 0"))
                        }
                    }
                }
            }
            "schedules" => m.schedules = schedules(v, no)?,
            "projects" => {
                for (no, item) in items(v, no, "spec.projects")? {
                    let p = project(item, no)?;
                    if m.projects.iter().any(|o| o.name == p.name) {
                        return fail(no, format!("project {} is set twice", p.name));
                    }
                    m.projects.push(p);
                }
            }
            "secrets" => m.secrets = secrets(v, no)?,
            "path" => m.path = filled(v, no, "spec.path")?,
            "remote" => m.remote = remote(v, no)?,
            "chief" => {
                for (no, k, v) in fields(v, no, "spec.chief")? {
                    match k.as_str() {
                        "everyMinutes" => {
                            let t = bare(v, no, "spec.chief.everyMinutes")?;
                            let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
                            m.chief_every = match t.parse() {
                                Ok(n) if digits && (1..=1440).contains(&n) => Some((n, no)),
                                _ => {
                                    let why = format!("spec.chief.everyMinutes is {t}, not a whole number from 1 to 1440");
                                    return fail(no, why);
                                }
                            };
                        }
                        "notify" => m.chief_notify = argv(v, no, "spec.chief.notify")?,
                        "enabled" | "memory" => {
                            let what = format!("spec.chief.{k}");
                            let on = match bare(v, no, &what)?.as_str() {
                                "true" => true,
                                "false" => false,
                                t => return fail(no, format!("{what} is {t}, not true or false")),
                            };
                            if k == "enabled" {
                                m.chief_talk.enabled = on;
                            } else {
                                m.chief_talk.memory = on;
                            }
                        }
                        "wakeMinutes" | "timeoutSeconds" => {
                            let what = format!("spec.chief.{k}");
                            let t = bare(v, no, &what)?;
                            let n: u32 = t
                                .parse()
                                .ok()
                                .filter(|_| t.bytes().all(|b| b.is_ascii_digit()))
                                .unwrap_or(u32::MAX);
                            let (ok, range) = if k == "wakeMinutes" {
                                (
                                    n == 0 || (15..=1440).contains(&n),
                                    "0 or a whole number from 15 to 1440",
                                )
                            } else {
                                ((1..=3600).contains(&n), "a whole number from 1 to 3600")
                            };
                            if !ok {
                                return fail(no, format!("{what} is {t}, not {range}"));
                            }
                            if k == "wakeMinutes" {
                                m.chief_talk.wake_minutes = n;
                            } else {
                                m.chief_talk.timeout_seconds = n;
                            }
                        }
                        _ => return fail(no, format!("unknown key spec.chief.{k}")),
                    }
                }
            }
            "notify" => {
                for (no, k, v) in fields(v, no, "spec.notify")? {
                    match k.as_str() {
                        "command" => wake.notify = argv(v, no, "spec.notify.command")?,
                        "maxPerHour" => {
                            let t = bare(v, no, "spec.notify.maxPerHour")?;
                            let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
                            wake.max_per_hour = match t.parse() {
                                Ok(n) if digits && (1..=600).contains(&n) => n,
                                _ => {
                                    let why = format!("spec.notify.maxPerHour is {t}, not a whole number from 1 to 600");
                                    return fail(no, why);
                                }
                            };
                        }
                        _ => return fail(no, format!("unknown key spec.notify.{k}")),
                    }
                }
            }
            "coordinator" => {
                for (no, k, v) in fields(v, no, "spec.coordinator")? {
                    match k.as_str() {
                        "command" => wake.coordinator = argv(v, no, "spec.coordinator.command")?,
                        _ => return fail(no, format!("unknown key spec.coordinator.{k}")),
                    }
                }
            }
            _ => return fail(no, format!("unknown key spec.{k}")),
        }
    }
    for s in &m.schedules {
        if !s.project.is_empty() && !m.projects.iter().any(|p| p.name == s.project) {
            let why = format!(
                "schedule {}: project {} is not in spec.projects",
                s.name, s.project
            );
            return fail(s.line, why);
        }
    }
    Ok((m, wake))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChiefRule {
    pub id: String,
    pub kind: String,
    pub project: String,
    pub card: String,
    pub line: usize,
}

pub fn parse_chief_rules(text: &str) -> Result<Vec<ChiefRule>, ConfigError> {
    chief_rules(text).map_err(|e| e.in_file("chief-rules.yaml"))
}

fn chief_rules(text: &str) -> Result<Vec<ChiefRule>, ConfigError> {
    let (_, spec) = resource(doc(text)?, "ChiefRules")?;
    let mut out: Vec<ChiefRule> = Vec::new();
    for (no, k, v) in spec {
        if k != "rules" {
            return fail(no, format!("unknown key spec.{k}"));
        }
        for (no, item) in items(v, no, "spec.rules")? {
            let r = chief_rule(item, no)?;
            if let Some(first) = out.iter().find(|o| o.id == r.id) {
                let why = format!("rule {} is set twice (first at line {})", r.id, first.line);
                return fail(no, why);
            }
            out.push(r);
        }
    }
    Ok(out)
}

fn chief_rule(item: Node, no: usize) -> Result<ChiefRule, ConfigError> {
    let mut r = ChiefRule {
        line: no,
        ..ChiefRule::default()
    };
    for (no, k, v) in fields(item, no, "a rule")? {
        match k.as_str() {
            "id" => r.id = filled(v, no, "rule id")?,
            "kind" => {
                r.kind = filled(v, no, "rule kind")?;
                if !CHIEF_KINDS.contains(&r.kind.as_str()) {
                    let known = CHIEF_KINDS.join(", ");
                    return fail(no, format!("unknown rule kind {}; known: {known}", r.kind));
                }
            }
            "match" => {
                for (no, k, v) in fields(v, no, "rule match")? {
                    match k.as_str() {
                        "project" => r.project = filled(v, no, "match.project")?,
                        "card" => r.card = filled(v, no, "match.card")?,
                        _ => return fail(no, format!("unknown key match.{k}")),
                    }
                }
            }
            _ => return fail(no, format!("unknown key spec.rules.{k}")),
        }
    }
    if r.id.is_empty() || r.kind.is_empty() || r.project.is_empty() {
        return fail(no, "a rule needs an id, a kind and match.project");
    }
    Ok(r)
}

fn project(item: Node, no: usize) -> Result<Project, ConfigError> {
    let mut p = Project {
        line: no,
        ..Project::default()
    };
    for (no, k, v) in fields(item, no, "a project")? {
        match k.as_str() {
            "name" => p.name = filled(v, no, "project name")?,
            "path" => p.path = filled(v, no, "project path")?,
            _ => return fail(no, format!("unknown key spec.projects.{k}")),
        }
    }
    if p.name.is_empty() || p.path.is_empty() {
        return fail(no, "a project needs a name and a path");
    }
    Ok(p)
}

fn schedule(item: Node, no: usize) -> Result<Schedule, ConfigError> {
    let mut s = Schedule {
        line: no,
        ..Schedule::default()
    };
    for (no, k, v) in fields(item, no, "a schedule")? {
        match k.as_str() {
            "name" => s.name = filled(v, no, "schedule name")?,
            "every" => {
                s.every = text_of(v, no, "schedule every")?;
                if !every_ok(&s.every) {
                    let why = format!(
                        "every is {}, not a count above 0 then s, m, h or d",
                        s.every
                    );
                    return fail(no, why);
                }
            }
            "at" => {
                s.at = text_of(v, no, "schedule at")?;
                let ok = AT_START.contains(&s.at.as_str())
                    || s.at
                        .split_once(':')
                        .filter(|(h, m)| h.len() == 2 && m.len() == 2)
                        .is_some_and(|(h, m)| {
                            h.parse::<u8>().is_ok_and(|h| h < 24)
                                && m.parse::<u8>().is_ok_and(|m| m < 60)
                        });
                if !ok {
                    return fail(
                        no,
                        format!("at is {}, not a time HH:MM, login or boot", s.at),
                    );
                }
            }
            "command" => s.command = argv(v, no, "schedule command")?,
            "project" => s.project = filled(v, no, "schedule project")?,
            "log" => s.log = filled(v, no, "schedule log")?,
            _ => return fail(no, format!("unknown key spec.schedules.{k}")),
        }
    }
    if s.name.is_empty() {
        return fail(no, "a schedule needs a name");
    }
    if s.every.is_empty() == s.at.is_empty() {
        return fail(
            no,
            format!("schedule {} needs every or at, not both", s.name),
        );
    }
    if s.command.is_empty() {
        return fail(no, format!("schedule {} needs a command", s.name));
    }
    Ok(s)
}

pub fn every_ok(every: &str) -> bool {
    let (n, unit) = match every.is_ascii() {
        true => every.split_at(every.len().saturating_sub(1)),
        false => ("", ""),
    };
    let count = !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    count && n.parse::<u64>().is_ok_and(|n| n > 0) && !unit.is_empty() && "smhd".contains(unit)
}

// ponytail: a secret's reference list is one "a, b" string so Config.secrets keeps its type; secret_refs splits it.
fn secrets(v: Node, no: usize) -> Result<Vec<(String, String)>, ConfigError> {
    let mut out = Vec::new();
    for (no, k, v) in fields(v, no, "spec.secrets")? {
        let what = format!("spec.secrets.{k}");
        let refs = match v {
            Node::List(items) => items
                .into_iter()
                .map(|(no, n)| text_of(n, no, &what).map(|r| (no, r)))
                .collect::<Result<Vec<_>, _>>()?,
            v => vec![(no, text_of(v, no, &what)?)],
        };
        if refs.is_empty() {
            return fail(
                no,
                format!("{what} is empty; give a reference: env:NAME or keychain:NAME"),
            );
        }
        if let Some((no, _)) = refs.iter().find(|(_, r)| !reference(r)) {
            let why = format!("{what} is a value; give a reference: env:NAME or keychain:NAME");
            return fail(*no, why);
        }
        let refs: Vec<String> = refs.into_iter().map(|(_, r)| r).collect();
        out.push((k, refs.join(", ")));
    }
    Ok(out)
}

pub fn secret_refs(r: &str) -> Vec<&str> {
    r.split(", ").collect()
}

pub fn resolve_secret<'a>(
    r: &'a str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<(&'a str, String)> {
    secret_refs(r)
        .into_iter()
        .find_map(|one| lookup(one).filter(|v| !v.is_empty()).map(|v| (one, v)))
}

fn max_of(v: Node, no: usize, what: &str, hi: u32) -> Result<Option<(u32, usize)>, ConfigError> {
    let mut out = None;
    for (no, k, v) in fields(v, no, what)? {
        if k != "max" {
            return fail(no, format!("unknown key {what}.{k}"));
        }
        let t = bare(v, no, &format!("{what}.max"))?;
        let digits = !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        out = match t.parse() {
            Ok(n) if digits && (1..=hi).contains(&n) => Some((n, no)),
            _ => {
                let why = format!("{what}.max is {t}, not a whole number from 1 to {hi}");
                return fail(no, why);
            }
        };
    }
    Ok(out)
}

pub fn filled(v: Node, no: usize, what: &str) -> Result<String, ConfigError> {
    let t = text_of(v, no, what)?;
    if t.is_empty() {
        return fail(no, format!("{what} is empty"));
    }
    Ok(t)
}

fn argv(v: Node, no: usize, what: &str) -> Result<Vec<String>, ConfigError> {
    match v {
        Node::List(items) => plain(items),
        Node::Scalar(s) | Node::Quoted(s) => Ok(s.split_whitespace().map(String::from).collect()),
        Node::Map(_) => fail(no, format!("{what} must be a list")),
    }
}

pub fn plain(items: Vec<(usize, Node)>) -> Result<Vec<String>, ConfigError> {
    items
        .into_iter()
        .map(|(no, n)| match n {
            Node::Scalar(s) | Node::Quoted(s) => Ok(s),
            _ => fail(no, "a list item must be a plain value"),
        })
        .collect()
}

pub fn items(v: Node, no: usize, what: &str) -> Result<Vec<(usize, Node)>, ConfigError> {
    match v {
        Node::List(items) => Ok(items),
        Node::Scalar(s) if s.is_empty() => Ok(Vec::new()),
        _ => fail(no, format!("{what} must be a list")),
    }
}

pub fn fields(v: Node, no: usize, what: &str) -> Result<Fields, ConfigError> {
    match v {
        Node::Map(m) => Ok(m),
        Node::Scalar(s) if s.is_empty() => Ok(Vec::new()),
        _ => fail(no, format!("{what} must be a mapping")),
    }
}

fn bare(v: Node, no: usize, what: &str) -> Result<String, ConfigError> {
    match v {
        Node::Quoted(s) => fail(
            no,
            format!("{what} is \"{s}\", a quoted string; write it bare"),
        ),
        v => text_of(v, no, what),
    }
}

pub fn text_of(v: Node, no: usize, what: &str) -> Result<String, ConfigError> {
    match v {
        Node::Scalar(s) | Node::Quoted(s) => Ok(s),
        _ => fail(no, format!("{what} must be a single value")),
    }
}

fn reference(r: &str) -> bool {
    matches!(r.split_once(':'), Some(("env" | "keychain", n))
        if !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)))
}

pub fn render_machine(m: &Machine) -> String {
    let mut o = String::from("apiVersion: squad/v1\nkind: Machine\n");
    if !m.name.is_empty() {
        o += &format!("metadata:\n  name: {}\n", quoted(&m.name));
    }
    o += "spec:\n";
    if let Some((n, _)) = m.workers_max {
        o += &format!("  workers:\n    max: {n}\n");
    }
    if let Some((n, _)) = m.load_max {
        o += &format!("  load:\n    max: {n}\n");
    }
    if !m.path.is_empty() {
        o += &format!("  path: {}\n", quoted(&m.path));
    }
    let r = &m.remote;
    if *r != Remote::default() {
        o += "  remote:\n";
        for (k, v) in [
            ("host", &r.host),
            ("user", &r.user),
            ("identity", &r.identity),
        ] {
            if !v.is_empty() {
                o += &format!("    {k}: {}\n", quoted(v));
            }
        }
        if let Some(n) = r.port {
            o += &format!("    port: {n}\n");
        }
    }
    let t = &m.chief_talk;
    if m.chief_every.is_some() || !m.chief_notify.is_empty() || *t != ChiefTalk::default() {
        o += "  chief:\n";
    }
    if *t != ChiefTalk::default() {
        o += &format!(
            "    enabled: {}\n    wakeMinutes: {}\n    memory: {}\n    timeoutSeconds: {}\n",
            t.enabled, t.wake_minutes, t.memory, t.timeout_seconds
        );
    }
    if let Some((n, _)) = m.chief_every {
        o += &format!("    everyMinutes: {n}\n");
    }
    if !m.chief_notify.is_empty() {
        o += "    notify:\n";
        m.chief_notify
            .iter()
            .for_each(|a| o += &format!("    - {}\n", quoted(a)));
    }
    let wake = &m.wake;
    if !wake.notify.is_empty() || wake.max_per_hour != crate::wake::PER_HOUR {
        o += "  notify:\n";
    }
    if !wake.notify.is_empty() {
        o += "    command:\n";
        wake.notify
            .iter()
            .for_each(|a| o += &format!("    - {}\n", quoted(a)));
    }
    if wake.max_per_hour != crate::wake::PER_HOUR {
        o += &format!("    maxPerHour: {}\n", wake.max_per_hour);
    }
    if !wake.coordinator.is_empty() {
        o += "  coordinator:\n    command:\n";
        wake.coordinator
            .iter()
            .for_each(|a| o += &format!("    - {}\n", quoted(a)));
    }
    if !m.schedules.is_empty() {
        o += "  schedules:\n";
    }
    for s in &m.schedules {
        o += &format!("  - name: {}\n", quoted(&s.name));
        match s.every.is_empty() {
            true => o += &format!("    at: {}\n", quoted(&s.at)),
            false => o += &format!("    every: {}\n", quoted(&s.every)),
        }
        if s.command
            .iter()
            .all(|a| quoted(a) == *a && !a.contains(','))
        {
            o += &format!("    command: [{}]\n", s.command.join(", "));
        } else {
            o += "    command:\n";
            s.command
                .iter()
                .for_each(|a| o += &format!("    - {}\n", quoted(a)));
        }
        for (k, v) in [("project", &s.project), ("log", &s.log)] {
            if !v.is_empty() {
                o += &format!("    {k}: {}\n", quoted(v));
            }
        }
    }
    if !m.projects.is_empty() {
        o += "  projects:\n";
    }
    for p in &m.projects {
        o += &format!(
            "  - name: {}\n    path: {}\n",
            quoted(&p.name),
            quoted(&p.path)
        );
    }
    if !m.secrets.is_empty() {
        o += "  secrets:\n";
    }
    for (k, v) in &m.secrets {
        let refs = secret_refs(v);
        let v = match refs.len() {
            1 => quoted(v),
            _ => format!("[{}]", refs.join(", ")),
        };
        o += &format!("    {}: {v}\n", quoted(k));
    }
    o
}

pub fn quoted(v: &str) -> String {
    let plain = !["", "-", "~"].contains(&v)
        && !v.starts_with(['@', '%'])
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_./~+=@%-".contains(&b));
    match plain {
        true => v.to_string(),
        false => format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

#[cfg(test)]
mod wake_tests {
    use super::*;

    #[test]
    fn setup_keeps_spec_notify_and_spec_coordinator_of_the_machine_file() {
        let dir = std::env::temp_dir().join(format!("squad-wake-render-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("machine.yaml");
        let text = "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: mac\nspec:\n  notify:\n    command: [tell, \"{text}\"]\n    maxPerHour: 3\n  coordinator:\n    command: [coord, -x]\n";
        std::fs::write(&file, text).unwrap();
        std::env::set_var("SQUAD_MACHINE", &file);
        let parsed = parse_machine(text).unwrap();
        assert_eq!(parsed.file, "machine.yaml");
        let out = render_machine(&parsed);
        std::env::remove_var("SQUAD_MACHINE");
        let w = parse_wake(&out).unwrap();
        assert_eq!(
            w.notify,
            vec!["tell".to_string(), "{text}".to_string()],
            "{out}"
        );
        assert_eq!(w.max_per_hour, 3, "{out}");
        assert_eq!(
            w.coordinator,
            vec!["coord".to_string(), "-x".to_string()],
            "{out}"
        );
    }
}

#[cfg(test)]
mod sources_tests {
    use super::*;

    #[test]
    fn the_first_reference_that_resolves_wins() {
        let on_linux = |r: &str| (r == "env:APP_TOKEN").then(|| "from-env".to_string());
        let on_mac = |r: &str| match r {
            "env:APP_TOKEN" => Some(String::new()),
            "keychain:app-token" => Some("from-keychain".to_string()),
            _ => None,
        };
        assert!(
            !reference("env:A, keychain:b") && !reference("env:A,B") && !reference("env:A B"),
            "a reference never holds the \", \" that joins a list"
        );
        let r = "env:APP_TOKEN, keychain:app-token";
        assert_eq!(secret_refs(r), ["env:APP_TOKEN", "keychain:app-token"]);
        assert_eq!(
            resolve_secret(r, &on_linux),
            Some(("env:APP_TOKEN", "from-env".to_string()))
        );
        assert_eq!(
            resolve_secret(r, &on_mac),
            Some(("keychain:app-token", "from-keychain".to_string())),
            "an empty value does not resolve"
        );
        assert_eq!(resolve_secret(r, &|_: &str| None), None);
        assert_eq!(
            resolve_secret("env:ONE", &on_linux),
            None,
            "one reference: only that one is tried"
        );
    }

    #[test]
    fn a_project_model_keeps_every_reference_of_a_secret_in_order() {
        let cfg = Config {
            secrets: vec![("T".into(), "env:T, keychain:t".into())],
            ..Config::default()
        };
        let p = crate::model::Project::from_config("p", &cfg);
        assert_eq!(
            p.secrets,
            vec![(
                "T".to_string(),
                vec![
                    crate::model::SecretRef("env:T".into()),
                    crate::model::SecretRef("keychain:t".into())
                ]
            )]
        );
    }
}

#[cfg(test)]
mod verify_steps_tests {
    use super::*;

    #[test]
    fn a_step_gets_the_default_timeout_and_a_bad_step_names_its_line() {
        let ok = verify_steps(
            doc,
            "auto_merge: x\nverify:\n  - name: test\n    run: cargo test\n",
        );
        assert_eq!(
            ok,
            Ok(vec![VerifyStep {
                name: "test".into(),
                run: "cargo test".into(),
                timeout_s: STEP_TIMEOUT_S,
            }])
        );
        for (text, line, msg) in [
            (
                "verify:\n  - name: a\n    run: x\n    extra: 1\n",
                4,
                "unknown key verify.extra",
            ),
            (
                "verify:\n  - name: a\n    run: x\n    timeout_s: 0\n",
                4,
                "verify.timeout_s is 0, not a whole number above 0",
            ),
            (
                "verify:\n  - name: a\n",
                2,
                "a verify step needs a name and a run",
            ),
            (
                "verify:\n  - name: a/b\n    run: x\n",
                2,
                "verify step name a/b: use letters, digits, - _ .",
            ),
            (
                "verify:\n  - name: a\n    run: x\n  - name: A\n    run: y\n",
                4,
                "verify step A is named twice",
            ),
            ("verify: x\n", 1, "verify must be a list"),
        ] {
            let e = verify_steps(doc, text).unwrap_err();
            assert_eq!((e.line, e.msg.as_str()), (line, msg), "{text}");
        }
    }

    #[test]
    fn path_globs_default_to_empty_and_must_be_a_list() {
        let text = "verify:\n  - name: a\n    run: x\nprotected:\n  - ci/**\n  - deploy/**\n";
        assert_eq!(
            path_globs(doc, text, "protected"),
            Ok(vec!["ci/**".to_string(), "deploy/**".to_string()])
        );
        assert_eq!(path_globs(doc, text, "immutable"), Ok(Vec::new()));
        let e = path_globs(doc, "immutable: x\n", "immutable").unwrap_err();
        assert_eq!((e.line, e.msg.as_str()), (1, "immutable must be a list"));
    }

    #[test]
    fn merge_rules_default_to_none_and_to_safe_values_and_name_a_bad_line() {
        assert_eq!(
            merge_rules(doc, "verify:\n  - name: a\n    run: x\n"),
            Ok(None)
        );
        let r = merge_rules(doc, "merge:\n  owners: [team]\n")
            .unwrap()
            .unwrap();
        assert_eq!(r.owners, vec!["team".to_string()]);
        assert_eq!(
            (r.max_risk.as_str(), r.ci_required, r.ci_timeout_s),
            ("low", true, CI_TIMEOUT_S)
        );
        assert!(r.hold.is_empty());
        let text = "merge:\n  owners:\n    - a\n  max_risk: high\n  hold: [db/**]\n  ci_required: false\n  ci_timeout_s: 5\n";
        let r = merge_rules(doc, text).unwrap().unwrap();
        assert_eq!(
            r,
            MergeRules {
                owners: vec!["a".into()],
                max_risk: "high".into(),
                hold: vec!["db/**".into()],
                ci_required: false,
                ci_timeout_s: 5,
            }
        );
        for (text, line, msg) in [
            (
                "merge:\n  max_risk: huge\n",
                2,
                "merge.max_risk is huge, not low, medium or high",
            ),
            (
                "merge:\n  ci_required: yes\n",
                2,
                "merge.ci_required is yes, not true or false",
            ),
            (
                "merge:\n  ci_timeout_s: 0\n",
                2,
                "merge.ci_timeout_s is 0, not a whole number above 0",
            ),
            ("merge:\n  auto: true\n", 2, "unknown key merge.auto"),
            ("merge: x\n", 1, "merge must be a mapping"),
        ] {
            let e = merge_rules(doc, text).unwrap_err();
            assert_eq!((e.line, e.msg.as_str()), (line, msg), "{text}");
        }
    }
    #[test]
    fn test_files_command_needs_the_files_placeholder_and_is_optional() {
        assert_eq!(
            test_files_command(doc, "verify:\n  - name: a\n    run: x\n"),
            Ok(None)
        );
        assert_eq!(
            test_files_command(doc, "test_files: npx jest {files}\n"),
            Ok(Some("npx jest {files}".to_string()))
        );
        let e = test_files_command(doc, "verify: []\ntest_files: npx jest\n").unwrap_err();
        assert_eq!(
            (e.line, e.msg.as_str()),
            (
                2,
                "test_files must contain {files}, the place for the test file names"
            )
        );
    }
}

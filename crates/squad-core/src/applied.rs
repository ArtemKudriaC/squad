use crate::config::{self, quoted, Config, ConfigError, Pipeline, Yaml, LIMIT_KEYS};
use crate::engine::Setting;
use crate::journal::count_lines;
use crate::json::{dumps, py_float, Value};
use crate::queue::text;
use crate::{iso, Clock, Engine, Store};
use std::io;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub path: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

impl Change {
    pub fn line(&self) -> String {
        let show = |v: &Option<String>| v.clone().unwrap_or_else(|| "(none)".into());
        format!("{} {} -> {}", self.path, show(&self.old), show(&self.new))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub affects: Vec<String>,
}

impl Plan {
    pub fn lines(&self) -> Vec<String> {
        if self.changes.is_empty() {
            return vec!["no change".into()];
        }
        let mut out: Vec<String> = self.changes.iter().map(Change::line).collect();
        out.push(match self.affects.is_empty() {
            true => "affects no running worker".into(),
            false => format!("affects running workers: {}", self.affects.join(", ")),
        });
        out
    }
}

pub const LIVE_KEYS: [&str; 8] = [
    "watch.passSeconds",
    "watch.quietAskSeconds",
    "watch.quietStopSeconds",
    "watch.sleepMinSeconds",
    "lease.seconds",
    "lease.heartbeatMaxSeconds",
    "retries.restartMax",
    "retries.maxFailures",
];

pub fn spec_file(p: &str) -> String {
    format!("{p}/squad.yaml")
}

// ponytail: blanks legacy spec.merge and spec.verify blocks at the two-space spec indent only.
fn without_repo_rules(text: &str) -> String {
    let mut inside = false;
    let lines = text.split_inclusive('\n').map(|l| {
        let indent = l.len() - l.trim_start_matches(' ').len();
        let blank = l.trim().is_empty();
        if indent == 2 && (l[2..].starts_with("merge:") || l[2..].starts_with("verify:")) {
            inside = true;
        } else if !blank && indent <= 2 {
            inside = false;
        }
        match inside {
            true => {
                if l.ends_with('\n') {
                    "\n"
                } else {
                    ""
                }
            }
            false => l,
        }
    });
    lines.collect()
}

pub fn snapshot_file(p: &str) -> String {
    format!("{p}/applied/squad.yaml")
}

pub fn minimal(p: &str) -> String {
    format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: {p}\n")
}

fn shown(v: &Value) -> String {
    match v {
        Value::Str(s) if s.is_empty() => "\"\"".into(),
        Value::Str(s) => s.clone(),
        Value::Arr(a) => format!("[{}]", a.iter().map(shown).collect::<Vec<_>>().join(", ")),
        v => dumps(v, None),
    }
}

pub fn number(n: f64) -> Value {
    match n.fract() == 0.0 && n.abs() < 9e15 {
        true => Value::int(n as i64),
        false => Value::Num(py_float(n)),
    }
}

pub fn values(cfg: &Config) -> Vec<(String, Value)> {
    let argv = |a: &[String]| Value::Arr(a.iter().map(|s| Value::str(s)).collect());
    let mut out = vec![
        ("name".to_string(), Value::str(&cfg.name)),
        ("lead".into(), Value::str(&cfg.lead)),
        ("workers.max".into(), Value::int(cfg.workers_max.into())),
    ];
    out.extend([
        ("test.command".into(), argv(&cfg.test_command)),
        ("cardsDir".into(), Value::str(&cfg.cards_dir)),
        ("repos".into(), argv(&cfg.repos)),
        ("worker.command".into(), argv(&cfg.worker_command)),
        ("worker.resume".into(), argv(&cfg.worker_resume)),
        ("rust".into(), Value::Bool(cfg.rust)),
    ]);
    if cfg.test_fix_rounds > 0 {
        out.push((
            "test.fixRounds".into(),
            Value::int(cfg.test_fix_rounds.into()),
        ));
    }
    if cfg.test_steps {
        out.push(("test.steps".into(), Value::str("repo")));
    }
    for (on, key) in [
        (cfg.test_diff_gates, "test.diffGates"),
        (cfg.test_red_green, "test.redGreen"),
    ] {
        if on {
            out.push((key.into(), Value::Bool(true)));
        }
    }
    if cfg.ship_review {
        out.push(("ship.review".into(), Value::str("risk")));
    }
    if cfg.ship_sections {
        out.push(("ship.body".into(), Value::str("sections")));
    }
    if cfg.worktree_repo {
        out.push(("worktree".into(), Value::str("repo")));
    }
    if cfg.ship_merge {
        out.push(("ship.merge".into(), Value::str("rules")));
    }
    if cfg.telemetry {
        out.push(("telemetry.enabled".into(), Value::Bool(true)));
    }
    if !cfg.telemetry_file.is_empty() {
        out.push(("telemetry.file".into(), Value::str(&cfg.telemetry_file)));
    }
    for (name, r) in &cfg.secrets {
        out.push((format!("secrets.{name}"), Value::str(r)));
    }
    for key in LIMIT_KEYS {
        out.push((key.into(), number(cfg.limits.get(key).unwrap_or(0.0))));
    }
    if !cfg.pass_command.is_empty() {
        out.push(("watch.passCommand".into(), argv(&cfg.pass_command)));
    }
    // Left out at its default, so a squad.yaml without `spec.review` renders as it always did.
    if cfg.review != config::Review::default() {
        out.push(("review.loop".into(), Value::Bool(cfg.review.loop_on)));
        out.push((
            "review.maxRounds".into(),
            Value::int(cfg.review.max_rounds.into()),
        ));
    }
    out
}

pub fn show(cfg: &Config) -> Value {
    let argv = |a: &[String]| Value::Arr(a.iter().map(|s| Value::str(s)).collect());
    let obj = |rows: Vec<(&str, Value)>| {
        Value::Obj(rows.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
    };
    let limit = |k: &str| number(cfg.limits.get(k).unwrap_or(0.0));
    let mut shown = obj(vec![
        (
            "worker",
            obj(vec![
                ("command", argv(&cfg.worker_command)),
                ("resume", argv(&cfg.worker_resume)),
            ]),
        ),
        (
            "watch",
            obj(vec![
                ("passSeconds", limit("watch.passSeconds")),
                ("quietAskSeconds", limit("watch.quietAskSeconds")),
                ("quietStopSeconds", limit("watch.quietStopSeconds")),
                ("sleepMinSeconds", limit("watch.sleepMinSeconds")),
                ("passCommand", argv(&cfg.pass_command)),
            ]),
        ),
    ]);
    if cfg.review != config::Review::default() {
        let review = obj(vec![
            ("loop", Value::Bool(cfg.review.loop_on)),
            ("maxRounds", Value::int(cfg.review.max_rounds.into())),
        ]);
        shown.set("review", review);
    }
    shown
}

pub fn pipeline_values(pl: &Pipeline) -> Vec<(String, Value)> {
    let argv = |a: &[String]| Value::Arr(a.iter().map(|s| Value::str(s)).collect());
    let builtin = pl
        .is_builtin()
        .then(|| ("pipeline".to_string(), Value::str("builtin")));
    builtin
        .into_iter()
        .chain([
            ("pipeline.runs".into(), Value::str(&pl.runs)),
            ("pipeline.new_run".into(), argv(&pl.new_run)),
            ("pipeline.worker".into(), argv(&pl.worker)),
            ("pipeline.evidence".into(), argv(&pl.evidence)),
            ("pipeline.verdict".into(), argv(&pl.verdict)),
            ("pipeline.ship".into(), argv(&pl.ship)),
            ("pipeline.forge".into(), argv(&pl.forge)),
            ("pipeline.hooks.lease".into(), argv(&pl.hooks_lease)),
            ("pipeline.hooks.stop".into(), argv(&pl.hooks_stop)),
        ])
        .collect()
}

pub fn agent_values(a: &config::Agent) -> Vec<(String, Value)> {
    let was = config::Agent::default();
    let list = |l: &[String]| Value::Arr(l.iter().map(|s| Value::str(s)).collect());
    let mut out = Vec::new();
    if a.permission_mode != was.permission_mode {
        out.push((
            "agent.permissionMode".to_string(),
            Value::str(&a.permission_mode),
        ));
    }
    if !a.settings.is_empty() {
        out.push(("agent.settings".into(), Value::str(&a.settings)));
    }
    if a.timeout_minutes != was.timeout_minutes {
        out.push(("agent.timeoutMinutes".into(), number(a.timeout_minutes)));
    }
    if !a.drop_env.is_empty() {
        out.push(("agent.dropEnv".into(), list(&a.drop_env)));
    }
    if a.test_first {
        out.push(("agent.testFirst".into(), Value::Bool(true)));
    }
    for (var, secret) in &a.env {
        out.push((format!("agent.env.{var}"), Value::str(secret)));
    }
    out
}

fn rows(yaml: Yaml, text: &str) -> Result<Vec<(String, Value)>, ConfigError> {
    let (cfg, pl) = config::parse_with_pipeline(yaml, text)?;
    let mut out = values(&cfg);
    out.extend(pipeline_values(&pl));
    let jail = config::jail(yaml, text)?;
    if !jail.on {
        out.push(("worker.jail".into(), Value::str("off")));
    }
    if !jail.hide.is_empty() {
        let hide = jail.hide.iter().map(|s| Value::str(s)).collect();
        out.push(("worker.hide".into(), Value::Arr(hide)));
    }
    if let Some(records) = config::records(yaml, text)? {
        let list = records.iter().map(|s| Value::str(s)).collect();
        out.push(("records".into(), Value::Arr(list)));
    }
    out.extend(agent_values(&config::agent(yaml, text)?));
    let cards_only = config::with_sources(Value::Obj(Vec::new()), yaml, None)?;
    let sources = config::with_sources(Value::Obj(Vec::new()), yaml, Some(text))?;
    if let (true, Value::Obj(s)) = (sources != cards_only, sources) {
        out.extend(s);
    }
    Ok(out)
}

pub fn changes(yaml: Yaml, old: Option<&str>, new: &str) -> Result<Vec<Change>, ConfigError> {
    let before = old.map(|t| rows(yaml, t)).transpose()?.unwrap_or_default();
    let after = rows(yaml, new)?;
    let find = |set: &[(String, Value)], k: &str| {
        set.iter()
            .find(|(have, _)| have == k)
            .map(|(_, v)| shown(v))
    };
    let mut keys: Vec<&String> = after.iter().map(|(k, _)| k).collect();
    keys.extend(
        before
            .iter()
            .map(|(k, _)| k)
            .filter(|k| find(&after, k).is_none()),
    );
    Ok(keys
        .into_iter()
        .map(|k| Change {
            path: k.clone(),
            old: find(&before, k),
            new: find(&after, k),
        })
        .filter(|c| c.old != c.new)
        .collect())
}

// ponytail: FNV-1a names a snapshot in the event log; it is no integrity check.
fn digest(bytes: &[u8]) -> String {
    let h = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("fnv1a64:{h:016x}")
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn spec(&self, p: &str) -> Result<(Option<String>, Config), ConfigError> {
        let file = spec_file(p);
        let text = match self.store.read(&file) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok((None, config::parse(self.yaml, &minimal(p))?))
            }
            Err(e) => return Err(io_error(&file, e)),
        };
        let cfg = config::parse(self.yaml, &text).map_err(|e| e.in_file(file.clone()))?;
        if !cfg.name.is_empty() && cfg.name != p {
            let line = config::lines(self.yaml, &text)?
                .into_iter()
                .find(|(k, _)| k == "metadata.name")
                .map_or(1, |(_, n)| n);
            return Err(ConfigError {
                file,
                line,
                msg: format!(
                    "metadata.name is {}, not the project dir name {p}",
                    cfg.name
                ),
            });
        }
        Ok((Some(text), cfg))
    }

    pub fn applied(&self, p: &str) -> Result<Option<(String, Config)>, ConfigError> {
        let file = snapshot_file(p);
        match self.store.read(&file) {
            Ok(b) => {
                let text = without_repo_rules(&String::from_utf8_lossy(&b));
                let cfg = config::parse(self.yaml, &text).map_err(|e| e.in_file(file.clone()))?;
                Ok(Some((text, cfg)))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(io_error(&file, e)),
        }
    }

    pub fn shown(&self, p: &str) -> Result<Value, ConfigError> {
        let applied = self.applied(p)?;
        let mut out = show(
            &applied
                .as_ref()
                .map(|(_, cfg)| cfg.clone())
                .unwrap_or_default(),
        );
        let env = match &applied {
            Some((text, _)) => config::agent(self.yaml, text)?.env,
            None => Vec::new(),
        };
        if !env.is_empty() {
            let names = env
                .iter()
                .map(|(var, secret)| (var.clone(), Value::str(secret)))
                .collect();
            out.set("agent", Value::Obj(vec![("env".into(), Value::Obj(names))]));
        }
        Ok(out)
    }

    pub fn plan(&self, p: &str) -> Result<Plan, ConfigError> {
        let (text, _) = self.spec(p)?;
        let text = text.unwrap_or_else(|| minimal(p));
        let old = self.applied(p)?.map(|(t, _)| t);
        self.planned(p, old.as_deref(), &text)
    }

    fn planned(&self, p: &str, old: Option<&str>, new: &str) -> Result<Plan, ConfigError> {
        let changes = changes(self.yaml, old, new)?;
        let live = changes.iter().any(|c| LIVE_KEYS.contains(&c.path.as_str()));
        let mut affects = Vec::new();
        if live {
            for w in self
                .workers(p)
                .map_err(|e| io_error(&format!("{p}/workers"), e))?
            {
                if text(&w, "status") == "running" {
                    affects.push(text(&w, "key").to_string());
                }
            }
            affects.sort();
        }
        Ok(Plan { changes, affects })
    }

    pub fn apply(&self, p: &str, actor: &str) -> Result<Plan, ConfigError> {
        let file = snapshot_file(p);
        let _lock = self.store.lock(&file).map_err(|e| io_error(&file, e))?;
        let (text, _) = self.spec(p)?;
        let text = text.unwrap_or_else(|| minimal(p));
        let old = self.applied(p)?;
        let plan = self.planned(p, old.as_ref().map(|(t, _)| t.as_str()), &text)?;
        if old.is_some() && plan.changes.is_empty() {
            return Ok(plan);
        }
        self.store
            .write(&file, text.as_bytes())
            .map_err(|e| io_error(&file, e))?;
        let from = old.map_or(Value::Null, |(t, _)| Value::str(&digest(t.as_bytes())));
        let diff: Vec<Value> = plan.changes.iter().map(|c| Value::str(&c.line())).collect();
        let ts = iso(self.clock.now());
        let log = format!("{p}/events.jsonl");
        self.store
            .append(&log, &mut |have| {
                let ev = Value::Obj(vec![
                    ("n".into(), Value::int(count_lines(have) as i64 + 1)),
                    ("ts".into(), Value::str(&ts)),
                    ("project".into(), Value::str(p)),
                    ("work_item_id".into(), Value::Null),
                    ("run_id".into(), Value::Null),
                    ("attempt".into(), Value::Null),
                    ("actor".into(), Value::str(actor)),
                    ("adapter".into(), Value::Null),
                    ("type".into(), Value::str("config.applied")),
                    ("from".into(), from.clone()),
                    ("to".into(), Value::str(&digest(text.as_bytes()))),
                    ("reason".into(), Value::Null),
                    (
                        "data".into(),
                        Value::Obj(vec![("diff".into(), Value::Arr(diff.clone()))]),
                    ),
                ]);
                format!("{}\n", dumps(&ev, None)).into_bytes()
            })
            .map_err(|e| io_error(&log, e))?;
        Ok(plan)
    }
}

fn io_error(file: &str, e: io::Error) -> ConfigError {
    ConfigError {
        file: file.into(),
        line: 0,
        msg: e.to_string(),
    }
}

pub fn render(set: &[Setting], json: bool, base: &str) -> String {
    let label = |s: &Setting| match s.source {
        "env" => format!("env:{}", s.at),
        src => src.to_string(),
    };
    let at = |s: &Setting| match s.source {
        "applied" | "state" => format!("{base}/{}", s.at),
        "env" => String::new(),
        _ => s.at.clone(),
    };
    if json {
        let rows = set.iter().map(|s| {
            let row = vec![
                ("value".to_string(), s.value.clone()),
                ("source".to_string(), Value::str(&label(s))),
                ("at".to_string(), Value::str(&at(s))),
            ];
            (s.key.clone(), Value::Obj(row))
        });
        return format!("{}\n", dumps(&Value::Obj(rows.collect()), Some(1)));
    }
    let mut out = String::new();
    for s in set {
        let value = match &s.value {
            Value::Str(t) => {
                let bare = t.replace(':', "");
                match quoted(&bare) == bare && !t.starts_with(':') && !t.ends_with(':') {
                    true => t.clone(),
                    false => quoted(t),
                }
            }
            v => dumps(v, None),
        };
        let place = match s.source {
            "machine" | "state" | "default" if !s.at.is_empty() => format!(" {}", at(s)),
            _ => String::new(),
        };
        out += &format!("{}: {value}  # {}{place}\n", s.key, label(s));
    }
    out
}

use crate::forge::{self, cli_at, forge_id, origin_of, CliForge};
use crate::{forge_command, AdapterForge, FileStore, SystemClock, FORGE_TIMEOUT, STATE_DIR};
use squad_core::card::Card;
use squad_core::cmds::record_path;
use squad_core::config::{self, MergeRules, RISKS};
use squad_core::forge::section;
use squad_core::json::{dumps, parse, Value};
use squad_core::schema::{overall_lets_it_ship, Overall};
use squad_core::Engine;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const CI_POLL: Duration = Duration::from_secs(10);
const MAX_LINES: u64 = 200;
const MAX_FILES: u64 = 10;
pub const DEFAULT_HOLD: [&str; 23] = [
    ".gitlab-ci.yml",
    ".gitlab/**",
    ".github/**",
    ".circleci/**",
    "**Jenkinsfile*",
    "**CODEOWNERS",
    "vercel.json",
    "**Dockerfile*",
    "**docker-compose*",
    "**.tf",
    "k8s/**",
    "**/k8s/**",
    "**migration**",
    "**changelog*.xml",
    "**changelog*.yaml",
    "**.sql",
    "**.entitlements",
    "**.xcconfig",
    "**/auth/**",
    "**/security/**",
    "**payment**",
    "**billing**",
    "**stripe**",
];

pub struct Shipped {
    pub url: String,
    pub held: Option<String>,
}

enum Gate {
    Adapter(AdapterForge),
    Cli(CliForge, String),
}

impl Gate {
    fn checks(&self, wt: &Path, url: &str, sha: &str) -> Option<Vec<(String, String)>> {
        match self {
            Gate::Cli(f, origin) => f.checks(origin, sha),
            Gate::Adapter(a) => {
                let fields = vec![
                    ("cwd", Value::str(&wt.to_string_lossy())),
                    ("url", Value::str(url)),
                    ("sha", Value::str(sha)),
                ];
                let Some((Some(0), answer)) = a.call("ci-checks", fields) else {
                    return None;
                };
                let Some(Value::Arr(rows)) = answer.get("checks") else {
                    return None;
                };
                let text =
                    |c: &Value, k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                Some(
                    rows.iter()
                        .map(|c| (text(c, "name"), text(c, "state")))
                        .collect(),
                )
            }
        }
    }

    fn merge(&self, wt: &Path, url: &str, sha: &str) -> Result<(), String> {
        match self {
            Gate::Cli(f, _) => f.merge(url, sha),
            Gate::Adapter(a) => {
                let fields = vec![
                    ("cwd", Value::str(&wt.to_string_lossy())),
                    ("url", Value::str(url)),
                    ("sha", Value::str(sha)),
                ];
                match a.call("merge", fields) {
                    Some((Some(0), answer)) if answer.get("error").is_none() => Ok(()),
                    Some((_, answer)) => Err(answer
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("no error text")
                        .to_string()),
                    None => Err("the forge adapter gave no answer".into()),
                }
            }
        }
    }
}

pub fn ship(root: &Path, p: &str, run_id: &str, path: &OsStr) -> Result<Shipped, String> {
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: crate::yaml::node,
    };
    let dir = root.join(engine.pipeline(p).runs).join(run_id);
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    let json = |name: &str| match parse(&read(name)) {
        Ok(v @ Value::Obj(_)) => v,
        _ => Value::Obj(Vec::new()),
    };
    let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let overall = field(&json("verdict.json"), "overall");
    let recorded = field(&json("SHIPPED.json"), "mr_url");
    if !recorded.is_empty() && field(&json("SHIPPED.json"), "merge_state") == "merged" {
        return Ok(Shipped {
            url: recorded,
            held: None,
        });
    }
    let url = match recorded.is_empty() || overall_lets_it_ship(&overall) {
        true => forge::ship(root, p, run_id, path)?,
        false => recorded,
    };
    let one_at_a_time = fs::File::open(&dir).and_then(|f| f.lock().map(|_| f));
    let _shipping = one_at_a_time.map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut shipped = json("SHIPPED.json");
    let commit = field(&shipped, "commit");
    let target = field(&shipped, "target");
    let run = Run {
        p,
        run_id,
        overall: &overall,
        commit: &commit,
        target: &target,
        dir: &dir,
        repo: None,
        risk: None,
    };
    let held = merge_check(&engine, root, &run, &url, path);
    shipped.set(
        "merge_state",
        Value::str(if held.is_none() { "merged" } else { "held" }),
    );
    shipped.set("merge_why", Value::str(held.as_deref().unwrap_or("")));
    let (file, part) = (dir.join("SHIPPED.json"), dir.join("SHIPPED.json.part"));
    fs::write(&part, dumps(&shipped, Some(1)))
        .and_then(|_| fs::rename(&part, &file))
        .map_err(|e| {
            let done = if held.is_none() { "merged" } else { "held" };
            format!("{url} {done}, but {} was not written: {e}", file.display())
        })?;
    Ok(Shipped { url, held })
}

pub(crate) struct Run<'a> {
    pub p: &'a str,
    pub run_id: &'a str,
    pub overall: &'a str,
    pub commit: &'a str,
    pub target: &'a str,
    pub dir: &'a Path,
    pub repo: Option<&'a str>,
    pub risk: Option<&'a str>,
}

pub(crate) fn merge_check(
    engine: &Engine<FileStore, SystemClock>,
    root: &Path,
    run: &Run,
    url: &str,
    path: &OsStr,
) -> Option<String> {
    let wt = run.dir.join("worktree");
    match decide(engine, root, run, path) {
        Err(why) => Some(why),
        Ok((rules, gate)) => match ci_wait(&gate, &rules, &wt, url, run.commit) {
            Some(why) => Some(why),
            None => gate
                .merge(&wt, url, run.commit)
                .err()
                .map(|e| format!("the merge failed: {e}")),
        },
    }
}

pub fn hold_globs(custom: &[String]) -> Vec<String> {
    match custom.is_empty() {
        true => DEFAULT_HOLD.iter().map(|g| g.to_string()).collect(),
        false => custom.to_vec(),
    }
}

pub fn needs_review(
    risk: &(&str, String),
    files: &[String],
    hold: &[String],
    rounds: u32,
) -> Option<String> {
    if risk.0 != "low" {
        return Some(risk.1.clone());
    }
    for name in files {
        if let Some(g) = hold
            .iter()
            .find(|g| record_path(name, std::slice::from_ref(g)))
        {
            return Some(format!("{name} is a sensitive path ({g})"));
        }
    }
    (rounds >= 2).then(|| "the worker used both fix rounds".to_string())
}

pub fn risk_by_code(verdict: &Value, lines: u64, files: u64) -> (&'static str, String) {
    let overall = verdict.get("overall").and_then(Value::as_str).unwrap_or("");
    if let Some(Value::Arr(cs)) = verdict.get("criteria") {
        for c in cs {
            let g = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
            if g("status") != "MET" {
                let name = g("name");
                return ("high", format!("high: criterion {name} is {}", g("status")));
            }
        }
    }
    if Overall::parse(overall) != Some(Overall::Met) {
        return ("high", format!("high: the verdict is {overall:?}, not met"));
    }
    match (lines > MAX_LINES, files > MAX_FILES) {
        (false, false) => (
            "low",
            format!("low: {lines} changed lines in {files} files"),
        ),
        (true, _) => (
            "medium",
            format!("medium: {lines} changed lines, above {MAX_LINES}"),
        ),
        (_, true) => (
            "medium",
            format!("medium: {files} changed files, above {MAX_FILES}"),
        ),
    }
}

fn decide(
    engine: &Engine<FileStore, SystemClock>,
    root: &Path,
    run: &Run,
    path: &OsStr,
) -> Result<(MergeRules, Gate), String> {
    let (p, overall, wt) = (run.p, run.overall, run.dir.join("worktree"));
    let repo = match run.repo {
        Some(r) => r.to_string(),
        None => repo_of(engine, p, run.run_id)?,
    };
    let file = root
        .join(STATE_DIR)
        .join(p)
        .join("repos")
        .join(format!("{repo}.yaml"));
    let text = fs::read_to_string(&file).unwrap_or_default();
    let rules = config::merge_rules(crate::yaml::node, &text)
        .map_err(|e| e.in_file(file.display().to_string()).to_string())?
        .ok_or_else(|| {
            format!(
                "{} has no merge: block, so squad merges nothing",
                file.display()
            )
        })?;
    if Overall::parse(overall) != Some(Overall::Met) {
        let shown = if overall.is_empty() { "none" } else { overall };
        return Err(format!(
            "the verdict is {shown}: only a met run merges by itself"
        ));
    }
    if !wt.is_dir() {
        return Err(format!("{} is gone", wt.display()));
    }
    let origin = origin_of(&wt, path)?;
    let owner = forge_id(&origin)
        .1
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    if !rules.owners.iter().any(|o| o.to_lowercase() == owner) {
        return Err(format!(
            "{owner} is not in merge.owners: its owner merges it"
        ));
    }
    let hold = hold_globs(&rules.hold);
    for name in forge::changed(&wt, path, run.commit, run.target)? {
        if let Some(g) = hold
            .iter()
            .find(|g| record_path(&name, std::slice::from_ref(g)))
        {
            return Err(format!("{name} is a held path ({g})"));
        }
    }
    let risk = match run.risk {
        Some(r) => r.to_string(),
        None => risk_of(&fs::read_to_string(run.dir.join("STATE.md")).unwrap_or_default()),
    };
    let rank = |r: &str| RISKS.iter().position(|x| *x == r);
    if rank(&risk) > rank(&rules.max_risk) {
        return Err(format!(
            "risk {risk} is above merge.max_risk {}",
            rules.max_risk
        ));
    }
    let gate = match forge_command(engine, p) {
        Some(command) => Gate::Adapter(AdapterForge {
            root: root.to_path_buf(),
            command: Some(command),
            timeout: FORGE_TIMEOUT,
        }),
        None => Gate::Cli(cli_at(&wt, path, &origin)?, origin),
    };
    Ok((rules, gate))
}

fn repo_of(
    engine: &Engine<FileStore, SystemClock>,
    p: &str,
    run_id: &str,
) -> Result<String, String> {
    let workers = engine.workers(p).map_err(|e| format!("{p}/workers: {e}"))?;
    let w = workers
        .iter()
        .find(|w| w.get("task_id").and_then(Value::as_str) == Some(run_id))
        .ok_or_else(|| format!("no worker record of {p} names run {run_id}"))?;
    let text = |k: &str| w.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let card = Card::parse(&engine.text_of(&format!("{p}/cards/{}.md", text("key"))));
    let repo = match text("repo") {
        r if r.is_empty() => card
            .as_ref()
            .and_then(|c| c.get("repo"))
            .unwrap_or("")
            .to_string(),
        r => r,
    };
    match repo.is_empty() || repo.contains('/') || repo.starts_with('.') {
        true => Err(format!(
            "run {run_id} names no plain repo: its merge rules are unknown"
        )),
        false => Ok(repo),
    }
}

fn risk_of(state: &str) -> String {
    let risk = section(state, "risk").to_lowercase();
    let word = risk
        .split(|c: char| !c.is_ascii_alphabetic())
        .find(|w| !w.is_empty());
    match word {
        Some(w) if RISKS.contains(&w) => w.to_string(),
        _ => "high".into(),
    }
}

fn ci_wait(gate: &Gate, rules: &MergeRules, wt: &Path, url: &str, sha: &str) -> Option<String> {
    let end = Instant::now() + Duration::from_secs(rules.ci_timeout_s);
    let limit = rules.ci_timeout_s;
    let mut last: Option<Vec<(String, String)>> = None;
    loop {
        let read = gate.checks(wt, url, sha).map(|mut found| {
            found.sort();
            found
        });
        let now = Instant::now();
        let why = match &read {
            None => format!("CI could not be read in {limit} s"),
            Some(found) => {
                let named = |keep: &dyn Fn(&str) -> bool| {
                    let n: Vec<&str> = found
                        .iter()
                        .filter(|(_, s)| keep(s))
                        .map(|(n, _)| n.as_str())
                        .collect();
                    n.join(", ")
                };
                let red = named(&|s| s != "green" && s != "pending");
                if !red.is_empty() {
                    return Some(format!("CI red: {red}"));
                }
                let pending = named(&|s| s == "pending");
                if pending.is_empty() && (!found.is_empty() || !rules.ci_required) {
                    if last.as_ref() == Some(found) || now >= end {
                        return None;
                    }
                    String::new()
                } else if pending.is_empty() {
                    format!("CI required, none reported in {limit} s")
                } else {
                    format!("CI not finished in {limit} s: {pending}")
                }
            }
        };
        if now >= end {
            return Some(why);
        }
        last = read;
        std::thread::sleep(CI_POLL.min(end - now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn low() -> (&'static str, String) {
        ("low", "low: 3 changed lines in 1 files".into())
    }

    fn check(risk: &(&str, String), files: &[&str], rounds: u32) -> Option<String> {
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        needs_review(risk, &files, &hold_globs(&[]), rounds)
    }

    #[test]
    fn a_small_safe_change_with_fewer_than_two_rounds_needs_no_review() {
        assert_eq!(check(&low(), &["src/a.rs", "README.md"], 0), None);
        assert_eq!(check(&low(), &["src/a.rs"], 1), None);
    }

    #[test]
    fn each_trigger_alone_asks_for_a_review_and_names_why() {
        let big = ("medium", "medium: 300 changed lines, above 200".to_string());
        assert_eq!(check(&big, &["src/a.rs"], 0), Some(big.1.clone()));
        let high = ("high", "high: criterion x is UNMET".to_string());
        assert_eq!(check(&high, &[], 0), Some(high.1.clone()));
        let path = check(&low(), &["src/a.rs", "db/migration/1.sql"], 0).unwrap();
        assert!(
            path.starts_with("db/migration/1.sql is a sensitive path ("),
            "{path}"
        );
        assert_eq!(
            check(&low(), &["src/a.rs"], 2),
            Some("the worker used both fix rounds".into())
        );
    }

    #[test]
    fn the_repo_hold_globs_replace_the_default_ones() {
        let files = vec![".github/ci.yml".to_string()];
        let own = vec!["secrets/**".to_string()];
        assert_eq!(needs_review(&low(), &files, &hold_globs(&own), 0), None);
        let hit = vec!["secrets/key".to_string()];
        assert!(needs_review(&low(), &hit, &hold_globs(&own), 0).is_some());
    }
}

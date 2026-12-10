use crate::{worker_command, CommandLaunch, FileStore, SystemClock, STATE_DIR};
use squad_core::config::Pipeline;
use squad_core::json::{dumps, parse, Value};
use squad_core::queue::Launch;
use squad_core::{iso, schema, Engine, Store};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const CONTRACT: &str = "squad.harness/v1-draft";
const PROJECT: &str = "app";
const KEY: &str = "harness-check";
const CARD: &str = "---
title: Add HELLO.md with one line
repo: app
tests: `test -f HELLO.md`
behaviour: The repo has a file HELLO.md that says hello.
untouched: none
touches: HELLO.md
stop_if: anything but HELLO.md would have to change
wiki: none: a throwaway card from squad harness check
evidence: default
not_verified: none
category: feature
---
Add a file HELLO.md at the repo root with the one line `hello`. Work in a git worktree inside your run folder, never
in the checkout at the squad root.

This card comes from `squad harness check`: it runs in a throwaway root with no remote, so nothing can ship.
";

struct Point {
    name: &'static str,
    ok: bool,
    why: String,
}

fn pass(name: &'static str, why: String) -> Point {
    Point {
        name,
        ok: true,
        why,
    }
}

fn fail(name: &'static str, why: String) -> Point {
    Point {
        name,
        ok: false,
        why,
    }
}

type Snapshot = BTreeMap<PathBuf, (u64, Option<SystemTime>)>;

fn engine(root: &Path) -> Engine<FileStore, SystemClock> {
    Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: crate::yaml::node,
    }
}

pub fn check(root: &Path, p: &str, timeout: Duration) -> ExitCode {
    let real = engine(root);
    if !real.store.is_dir(p) {
        eprintln!("squad harness check: {p}: no such project");
        return ExitCode::from(1);
    }
    let pl = real.pipeline(p);
    let builtin = pl.worker.is_empty() || pl.is_builtin();
    let (argv, runs) = match builtin {
        true => (Pipeline::builtin().worker, "runs".to_string()),
        false => (pl.worker.clone(), pl.runs.clone()),
    };
    println!("squad harness check {p}: {CONTRACT}");
    match builtin {
        true => println!("worker: the built-in squad work ({})", argv.join(" ")),
        false => println!("worker: {}", argv.join(" ")),
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let top = env::temp_dir().join(format!("squad-harness-{}-{stamp}", std::process::id()));
    let t = top.join("root");
    let dispatch = format!("{:012x}", stamp & 0xffff_ffff_ffff);
    if let Err(why) = setup(&t, builtin, &argv, &runs, &dispatch) {
        eprintln!("squad harness check: {why}");
        let _ = fs::remove_dir_all(&top);
        return ExitCode::from(1);
    }
    let (before, real_before) = (snapshot(&top), changed_in(root));
    let ended = run(root, &t, &argv, &pl.hooks_lease, &dispatch, timeout);
    let after = snapshot(&top);
    let real_after = changed_in(root);
    let record = read_json(
        &t.join(STATE_DIR)
            .join(PROJECT)
            .join("workers")
            .join(format!("{KEY}.json")),
    );
    let text = |k: &str| {
        record
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let (status, task) = (text("status"), text("task_id"));
    let run_dir = t.join(&runs).join(&task);
    let points = [
        inputs(&record, &status, &dispatch),
        verdict(&run_dir, &runs, &task),
        mr(&run_dir, &status, &text("mr_url"), &task),
        exit(&ended, &status),
        scope(&before, &after, &runs, &task, &real_before, &real_after),
    ];
    for pt in &points {
        println!(
            "{} {}: {}",
            if pt.ok { "PASS" } else { "FAIL" },
            pt.name,
            pt.why
        );
    }
    let failed = points.iter().filter(|pt| !pt.ok).count();
    if failed == 0 {
        let _ = fs::remove_dir_all(&top);
        println!("all {} points pass", points.len());
        return ExitCode::SUCCESS;
    }
    println!(
        "{failed} of {} points fail; kept {} for a look",
        points.len(),
        top.display()
    );
    ExitCode::from(1)
}

fn setup(
    t: &Path,
    builtin: bool,
    argv: &[String],
    runs: &str,
    dispatch: &str,
) -> Result<(), String> {
    let state = t.join(STATE_DIR).join(PROJECT);
    for d in ["cards", "workers"] {
        fs::create_dir_all(state.join(d)).map_err(|e| format!("{}: {e}", state.display()))?;
    }
    fs::write(
        t.join("README.md"),
        "A throwaway repo for squad harness check.\n",
    )
    .map_err(|e| e.to_string())?;
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "harness-check@forge.example"],
        &["config", "user.name", "squad harness check"],
        &["add", "README.md"],
        &[
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--no-verify",
            "-m",
            "a throwaway root for squad harness check",
        ],
    ] {
        let o = Command::new("git")
            .args(args)
            .current_dir(t)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("git: {e}"))?;
        if !o.status.success() {
            return Err(format!(
                "git {}: {}",
                args.join(" "),
                String::from_utf8_lossy(&o.stderr).trim()
            ));
        }
    }
    let words = |w: &[String]| dumps(&Value::Arr(w.iter().map(|s| Value::str(s)).collect()), None);
    let pipeline = match builtin {
        true => "  pipeline: builtin\n".to_string(),
        false => format!(
            "  pipeline:\n    runs: {}\n    worker: {}\n",
            dumps(&Value::str(runs), None),
            words(argv)
        ),
    };
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: {PROJECT}\nspec:\n  repos: [{PROJECT}]\n{pipeline}"),
    )
    .map_err(|e| e.to_string())?;
    engine(t)
        .apply(PROJECT, "squad harness check")
        .map_err(|e| format!("the throwaway squad.yaml: {e:?}"))?;
    let card = state.join("cards").join(format!("{KEY}.md"));
    fs::write(&card, CARD).map_err(|e| e.to_string())?;
    let reserved = Value::Obj(
        [
            ("key", Value::str(KEY)),
            ("repo", Value::str(PROJECT)),
            ("card", Value::str(&card.to_string_lossy())),
            ("status", Value::str("running")),
            ("pid", Value::Null),
            ("reserved", Value::str(&iso(crate::wall_now()))),
            ("dispatch", Value::str(dispatch)),
            ("attempt", Value::int(1)),
            ("retry_of", Value::Null),
            ("prior_status", Value::Null),
            ("prior_reason", Value::Null),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect(),
    );
    fs::write(
        state.join("workers").join(format!("{KEY}.json")),
        dumps(&reserved, Some(1)),
    )
    .map_err(|e| e.to_string())
}

fn run(
    programs: &Path,
    t: &Path,
    argv: &[String],
    lease_hook: &[String],
    dispatch: &str,
    timeout: Duration,
) -> Result<ExitStatus, String> {
    let state = t.join(STATE_DIR);
    let (mut cmd, prog) = worker_command(t, &state, programs, PROJECT, KEY, argv)?;
    for (k, _) in env::vars_os() {
        if k.to_string_lossy().starts_with("SQUAD_") {
            cmd.env_remove(k);
        }
    }
    cmd.env("SQUAD_ROOT", t)
        .env("SQUAD_PROJECT", PROJECT)
        .env("SQUAD_DISPATCH", dispatch)
        .env("SQUAD_ATTEMPT", "1");
    if !lease_hook.is_empty() {
        let filled: Vec<String> = lease_hook
            .iter()
            .map(|w| w.replace("{project}", PROJECT).replace("{key}", KEY))
            .collect();
        cmd.env("SQUAD_LEASE_HOOK", filled.join(" "));
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("{prog} did not start: {e}"))?;
    let start = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if start.elapsed() >= timeout => {
                break Err(format!(
                    "did not end within {}s and was stopped",
                    timeout.as_secs()
                ))
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => break Err(e.to_string()),
        }
    };
    let pid = child.id();
    if ended.is_err() {
        CommandLaunch {
            root: t.to_path_buf(),
            state,
        }
        .kill(pid.into());
        let grace = Instant::now();
        while grace.elapsed() < Duration::from_secs(2) && matches!(child.try_wait(), Ok(None)) {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    if let Ok(pgid @ 1..) = i32::try_from(pid) {
        unsafe { crate::kill(-pgid, 9) };
        let gone = Instant::now();
        while unsafe { crate::kill(-pgid, 0) } == 0 && gone.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    ended
}

fn read_json(f: &Path) -> Value {
    fs::read_to_string(f)
        .ok()
        .and_then(|s| parse(&s).ok())
        .unwrap_or(Value::Null)
}

fn inputs(record: &Value, status: &str, dispatch: &str) -> Point {
    let kept_dispatch = record.get("dispatch").and_then(Value::as_str) == Some(dispatch);
    let kept_attempt = match record.get("attempt") {
        Some(v) => v.as_f64() == Some(1.0) || v.as_str() == Some("1"),
        None => false,
    };
    match (status, kept_dispatch && kept_attempt) {
        ("running", _) | ("", _) => fail(
            "inputs",
            format!("the record of card {KEY} under the root it was given still says {:?}: the worker never ended the card {{card}} and {{key}} named", if status.is_empty() { "nothing" } else { "running" }),
        ),
        (_, false) => fail(
            "inputs",
            format!("the record of card {KEY} lost its dispatch {dispatch} or attempt 1: write it through the fence (squad record --dispatch --attempt)"),
        ),
        _ => pass(
            "inputs",
            format!("it ended card {KEY} under the root it was given, keeping dispatch {dispatch} and attempt 1"),
        ),
    }
}

fn verdict(run_dir: &Path, runs: &str, task: &str) -> Point {
    if task.is_empty() {
        return fail(
            "verdict",
            "the record names no run: task_id is empty".into(),
        );
    }
    let shown = format!("{runs}/{task}/verdict.json");
    let f = run_dir.join("verdict.json");
    let Ok(text) = fs::read_to_string(&f) else {
        return fail("verdict", format!("{shown} is missing"));
    };
    let v = match parse(&text) {
        Ok(v) => v,
        Err(e) => return fail("verdict", format!("{shown} is not JSON: {e:?}")),
    };
    if let Err(e) = schema::verdict(&v) {
        return fail("verdict", format!("{shown} is not squad.verdict/v1: {e}"));
    }
    match v.get("task_id").and_then(Value::as_str) {
        Some(id) if id == task => pass(
            "verdict",
            format!(
                "{shown} is squad.verdict/v1, overall {}",
                v.get("overall").and_then(Value::as_str).unwrap_or("")
            ),
        ),
        other => fail(
            "verdict",
            format!("{shown} names task_id {other:?}, not the record's {task}"),
        ),
    }
}

fn mr(run_dir: &Path, status: &str, mr_url: &str, task: &str) -> Point {
    let shipped = read_json(&run_dir.join("SHIPPED.json"));
    let shipped_url = shipped.get("mr_url").and_then(Value::as_str).unwrap_or("");
    let shipped_url = if task.is_empty() { "" } else { shipped_url };
    match (mr_url, shipped_url) {
        ("", "") if matches!(status, "waits_owner" | "done") => fail(
            "mr",
            format!("the record says {status} but names no mr_url"),
        ),
        ("", "") => pass("mr", "no merge request, and none recorded".into()),
        ("", url) => fail(
            "mr",
            format!("SHIPPED.json names {url} but the record has no mr_url"),
        ),
        (url, "") => fail(
            "mr",
            format!("the record names {url} but the run has no SHIPPED.json with it"),
        ),
        (url, other) if url != other => fail(
            "mr",
            format!("the record names {url} but SHIPPED.json names {other}"),
        ),
        (url, _) => match schema::shipped_mr_url(&shipped) {
            Ok(_) => pass(
                "mr",
                format!("{url}, the same in SHIPPED.json (squad.shipped/v1)"),
            ),
            Err(e) => fail("mr", format!("SHIPPED.json is not squad.shipped/v1: {e}")),
        },
    }
}

fn exit(ended: &Result<ExitStatus, String>, status: &str) -> Point {
    let code = match ended {
        Err(why) => return fail("exit", why.clone()),
        Ok(s) => s.code(),
    };
    let ended_card = !status.is_empty() && status != "running";
    match (code, ended_card) {
        (Some(0), true) => pass("exit", format!("exit 0 and the card ended {status}")),
        (Some(0), false) => fail(
            "exit",
            "exit 0 but the record still says running: 0 means the worker ended the card".into(),
        ),
        (Some(n @ (1 | 2)), false) => pass(
            "exit",
            format!("exit {n}: it could not end the card and left the record to squad"),
        ),
        (Some(n @ (1 | 2)), true) => fail(
            "exit",
            format!("exit {n} after it ended the card {status}: exit 0 once the record is ended"),
        ),
        (Some(n), _) => fail("exit", format!("exit {n} is none of 0, 1 or 2")),
        (None, _) => fail("exit", "it was stopped by a signal".into()),
    }
}

fn mine(rel: &Path, runs: &str, task: &str) -> bool {
    if !task.is_empty() && rel.starts_with(Path::new(runs).join(task)) {
        return true;
    }
    let s = rel.to_string_lossy();
    let Some((dir, name)) = s
        .strip_prefix(&format!("{STATE_DIR}/{PROJECT}/"))
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    let own = !name.contains('/') && (name == KEY || name.starts_with(&format!("{KEY}.")));
    match dir {
        "workers" | "leases" | "locks" | "logs" => own,
        "cards" => name == format!("{KEY}.events.jsonl"),
        _ => false,
    }
}

fn scope(
    before: &Snapshot,
    after: &Snapshot,
    runs: &str,
    task: &str,
    real_before: &BTreeSet<String>,
    real_after: &BTreeSet<String>,
) -> Point {
    let outside: Vec<String> = before
        .keys()
        .chain(after.keys())
        .filter(|k| before.get(*k) != after.get(*k))
        .filter_map(|k| match k.strip_prefix("root") {
            Ok(rel) if mine(rel, runs, task) => None,
            Ok(rel) => Some(rel.to_string_lossy().into_owned()),
            Err(_) => Some(format!("../{}", k.display())),
        })
        .chain(
            real_after
                .difference(real_before)
                .map(|f| format!("the project's own {f}")),
        )
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    match outside.len() {
        0 => pass(
            "scope",
            format!("it wrote only its run ({runs}/{task}/) and card {KEY}'s record, lease, lock, log and events"),
        ),
        n => fail(
            "scope",
            format!(
                "it wrote outside its run and card {KEY}'s record: {}{}",
                outside[..n.min(5)].join(", "),
                if n > 5 { format!(" and {} more", n - 5) } else { String::new() }
            ),
        ),
    }
}

// ponytail: the project's own tree is seen through git status (not ignored files, not a file already dirty before).
fn changed_in(root: &Path) -> BTreeSet<String> {
    let out = Command::new("git")
        .args(["status", "--porcelain", "-z", "--untracked-files=all"])
        .current_dir(root)
        .stdin(Stdio::null())
        .output();
    let text = out.map(|o| o.stdout).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .split('\0')
        .filter_map(|entry| entry.get(3..))
        .filter(|f| !f.is_empty() && !f.starts_with(STATE_DIR))
        .map(String::from)
        .collect()
}

// ponytail: only the throwaway dir (the root and what sits beside it) is watched; a write elsewhere goes unseen.
fn snapshot(top: &Path) -> Snapshot {
    let mut out = Snapshot::new();
    let mut dirs = vec![top.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let path = e.path();
            if e.file_name() == ".git" {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                dirs.push(path);
            } else if let Ok(rel) = path.strip_prefix(top) {
                out.insert(rel.to_path_buf(), (meta.len(), meta.modified().ok()));
            }
        }
    }
    out
}

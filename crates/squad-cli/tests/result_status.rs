mod common;

use squad_core::fence::{moves, FenceError};
use squad_core::json::{parse, Value};
use squad_core::queue::Forge;
use squad_core::result;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const DEAD_PID: i64 = 999_999_999;
const UNMET: &str = r#"{"schema": "squad.verdict/v1", "task_id": "t-1", "overall": "unmet", "criteria": [{"name": "verify", "status": "MET"}, {"name": "check", "status": "UNMET"}, {"name": "adversarial-review", "status": "UNMET"}]}"#;
const MET: &str = r#"{"schema": "squad.verdict/v1", "task_id": "t-1", "overall": "all-met", "criteria": [{"name": "check", "status": "MET"}]}"#;
const REFUSED: &str = "bin/ship-run refused: main is red at abc1234; verdict all-met";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-result-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p/workers")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    squad_as(root, args, &[])
}

fn squad_as(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_NOW", "2026-12-05T12:00:00Z")
        .env("SQUAD_LOAD_MAX", "1000")
        .env("LAUNCH_AGENTS_DIR", root.join("agents"));
    c.envs(env.iter().copied()).output().unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn wf(root: &Path, key: &str) -> PathBuf {
    root.join(format!(".claude/squad/p/workers/{key}.json"))
}

fn put(root: &Path, key: &str, record: &str) {
    fs::write(wf(root, key), record).unwrap();
}

fn verdict(root: &Path, task: &str, body: &str) {
    fs::create_dir_all(root.join("runs").join(task)).unwrap();
    fs::write(root.join("runs").join(task).join("verdict.json"), body).unwrap();
}

fn record(root: &Path, key: &str) -> Value {
    parse(&fs::read_to_string(wf(root, key)).unwrap()).unwrap()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn running(task: &str) -> String {
    let task = match task {
        "" => String::new(),
        t => format!(r#", "task_id": "{t}""#),
    };
    format!(
        r#"{{"key": "k", "repo": "r", "status": "running", "pid": {DEAD_PID}, "dispatch": "d1", "attempt": 1, "failures": 0{task}}}"#
    )
}

#[test]
fn a_worker_that_crashes_or_times_out_with_no_verdict_ends_failed() {
    for (name, task) in [("crash", ""), ("timeout-no-verdict", "t-1")] {
        let root = tmp(name);
        put(&root, "k", &running(task));
        if !task.is_empty() {
            fs::create_dir_all(root.join("runs/t-1")).unwrap();
        }
        assert_eq!(ok(&squad(&root, &["tick", "p"])), "k: died\n", "{name}");
        let w = record(&root, "k");
        assert_eq!(s(&w, "status"), "failed", "{name}");
        assert_eq!(
            s(&w, "reason"),
            "the worker process ended without writing its result"
        );
        assert_eq!(w.get("failures"), Some(&Value::int(1)), "{name}");
    }
}

#[test]
fn a_run_whose_verdict_is_unmet_ends_unmet_with_the_unmet_criteria_names() {
    let root = tmp("unmet");
    put(&root, "k", &running("t-1"));
    verdict(&root, "t-1", UNMET);
    ok(&squad(&root, &["tick", "p"]));
    let w = record(&root, "k");
    assert_eq!(s(&w, "status"), "unmet");
    assert_eq!(s(&w, "reason"), "verdict unmet: check, adversarial-review");
    assert_eq!(w.get("failures"), Some(&Value::int(0)));
}

#[test]
fn a_run_whose_verdict_passed_but_did_not_ship_ends_verified_with_the_refusal_line() {
    let root = tmp("verified");
    put(&root, "k", &running("t-1"));
    verdict(&root, "t-1", MET);
    ok(&squad(&root, &["tick", "p"]));
    assert_eq!(s(&record(&root, "k"), "status"), "verified");

    let root = tmp("verified-record");
    put(&root, "k", &running("t-1"));
    let fields = format!(r#"{{"status": "verified", "reason": "{REFUSED}"}}"#);
    let o = squad(
        &root,
        &[
            "record",
            "p",
            "k",
            "--dispatch",
            "d1",
            "--attempt",
            "1",
            "--json",
            &fields,
        ],
    );
    ok(&o);
    let w = record(&root, "k");
    assert_eq!(s(&w, "status"), "verified");
    assert_eq!(s(&w, "reason"), REFUSED);
    assert_eq!(w.get("failures"), Some(&Value::int(0)));
}

fn start_after(root: &Path, status: &str, task: &str) -> (String, String) {
    let (state, seen) = ready_to_start(root, status, task);
    let started = ok(&squad(root, &["run", "p", "k"]));
    assert!(started.starts_with("started k"), "{status}: {started}");
    let t = Instant::now();
    while !seen.exists() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let restarts = fs::read_to_string(state.join("restarts.json")).unwrap_or_default();
    (fs::read_to_string(&seen).unwrap_or_default(), restarts)
}

fn ready_to_start(root: &Path, status: &str, task: &str) -> (PathBuf, PathBuf) {
    let state = root.join(".claude/squad/p");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::create_dir_all(state.join("applied")).unwrap();
    fs::write(
        state.join("cards/k.md"),
        "---\ntitle: k\nrepo: r\n---\nbody\n",
    )
    .unwrap();
    fs::write(state.join("SQUAD.md"), "# p\nrepos: r\n").unwrap();
    fs::write(state.join("watch.pid"), format!("{}\n", std::process::id())).unwrap();
    let seen = root.join("seen");
    let worker = root.join("worker");
    fs::write(
        &worker,
        format!(
            "#!/bin/sh\necho \"$*\" > {0}.tmp\nmv {0}.tmp {0}\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        state.join("applied/squad.yaml"),
        format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{}\", \"{{key}}\"]\n",
            worker.display()
        ),
    )
    .unwrap();
    let task = match task {
        "" => String::new(),
        t => format!(r#", "task_id": "{t}""#),
    };
    put(
        root,
        "k",
        &format!(
            r#"{{"key": "k", "repo": "r", "status": "{status}", "session": "sess-9", "dispatch": "d0", "attempt": 1, "failures": 1{task}}}"#
        ),
    );
    (state, seen)
}

#[test]
fn a_capped_card_whose_run_passed_and_did_not_ship_goes_to_the_owner_saying_so() {
    for (name, verdict_body, reason) in [
        (
            "cap-passed-unshipped",
            Some(MET),
            "its run passed and did not ship; stopped 4 times; it goes to the owner (was: ",
        ),
        (
            "cap-unjudged",
            None,
            "stopped 4 times before its result; it goes to the owner (was: ",
        ),
    ] {
        let root = tmp(name);
        let _watchers = common::StopsWatchersOnDrop(root.clone());
        if let Some(v) = verdict_body {
            verdict(&root, "t-1", v);
        }
        let (state, seen) = ready_to_start(&root, "failed", "t-1");
        fs::write(state.join("restarts.json"), r#"{"k": 3}"#).unwrap();
        let o = squad_as(&root, &["run", "p", "k"], &[("CLAUDECODE", "1")]);
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(out.starts_with("refused k: "), "{name}: {out}");
        let w = record(&root, "k");
        assert_eq!(s(&w, "status"), "needs_owner", "{name}");
        assert!(
            s(&w, "reason").starts_with(reason),
            "{name}: {}",
            s(&w, "reason")
        );
        assert!(!seen.exists(), "{name}: no worker started");
    }
}

#[test]
fn only_failed_starts_a_retry_and_counts_toward_the_restart_cap() {
    let root = tmp("retry-failed");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    let (_, restarts) = start_after(&root, "failed", "");
    assert!(restarts.contains("\"k\": 1"), "{restarts}");

    for (name, status, verdict_body, resumes) in [
        ("retry-unmet", "unmet", None, false),
        ("retry-verified", "verified", None, false),
        ("retry-failed-unmet", "failed", Some(UNMET), false),
        ("retry-failed-verified", "failed", Some(MET), true),
    ] {
        let root = tmp(name);
        let _watchers = common::StopsWatchersOnDrop(root.clone());
        if let Some(v) = verdict_body {
            verdict(&root, "t-1", v);
        }
        let (args, restarts) = start_after(&root, status, "t-1");
        assert!(!args.contains("--resume"), "{name}: {args}");
        assert_eq!(restarts.contains("\"k\": 1"), resumes, "{name}: {restarts}");
    }
}

#[test]
fn a_crash_after_a_start_is_not_judged_by_the_last_runs_verdict() {
    let root = tmp("stale");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    verdict(&root, "t-1", UNMET);
    start_after(&root, "unmet", "t-1");
    let w = record(&root, "k");
    assert_eq!(s(&w, "status"), "running");
    assert!(w.get("task_id").is_none(), "{w:?}");
    let mut dead = w.clone();
    dead.set("pid", Value::int(DEAD_PID));
    put(&root, "k", &squad_core::json::dumps(&dead, Some(1)));
    ok(&squad(&root, &["tick", "p"]));
    assert_eq!(s(&record(&root, "k"), "status"), "failed");
}

#[test]
fn a_run_that_shipped_and_then_died_is_failed_not_verified() {
    let root = tmp("shipped");
    put(&root, "k", &running("t-1"));
    verdict(&root, "t-1", MET);
    fs::write(
        root.join("runs/t-1/SHIPPED.json"),
        r#"{"mr_url": "https://forge/mr/3"}"#,
    )
    .unwrap();
    ok(&squad(&root, &["tick", "p"]));
    assert_eq!(s(&record(&root, "k"), "status"), "failed");
    put(
        &root,
        "v",
        r#"{"key": "v", "status": "failed", "reason": "worker exit 1", "task_id": "t-1"}"#,
    );
    let v = parse(&ok(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("{v:?}")
    };
    let row = rows.iter().find(|r| s(r, "key") == "v").unwrap();
    assert_eq!(s(row, "status"), "failed");
}

#[test]
fn the_leads_fail_of_a_running_worker_stays_failed_whatever_the_verdict() {
    let root = tmp("lead-fail");
    let w = running("t-1").replace(&format!("{DEAD_PID}"), "null");
    put(&root, "k", &w);
    verdict(&root, "t-1", MET);
    let o = squad_as(
        &root,
        &["end", "p", "k", "fail", "wrong approach"],
        &[("SQUAD_PROJECT", "p")],
    );
    ok(&o);
    let w = record(&root, "k");
    assert_eq!(s(&w, "status"), "failed");
    assert!(w.get("task_id").is_none(), "{w:?}");
    let v = parse(&ok(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("{v:?}")
    };
    assert_eq!(s(&rows[0], "status"), "failed");
    assert_eq!(s(&rows[0], "reason"), "wrong approach");
}

struct Runs(PathBuf);

impl Forge for Runs {
    fn mr_state(&self, _repo: &str, _url: &str) -> Option<String> {
        None
    }
    fn shipped_mr(&self, _task_id: &str) -> Option<String> {
        None
    }
    fn run_file(&self, task_id: &str, file: &str) -> Value {
        fs::read_to_string(self.0.join(task_id).join(file))
            .ok()
            .and_then(|t| parse(&t).ok())
            .unwrap_or(Value::Obj(Vec::new()))
    }
}

#[test]
fn only_failed_counts_toward_a_failure_hold() {
    let root = tmp("hold");
    verdict(&root, "t-1", UNMET);
    let forge = Runs(root.join("runs"));
    let rec = |status: &str, task: &str| {
        parse(&format!(
            r#"{{"status": "{status}", "failures": 3, "task_id": "{task}"}}"#
        ))
        .unwrap()
    };
    assert_eq!(result::failures(&rec("failed", "t-0"), &forge), 3.0);
    assert_eq!(result::failures(&rec("failed", "t-1"), &forge), 2.0);
    assert_eq!(result::failures(&rec("unmet", "t-1"), &forge), 3.0);
    let queued: Value =
        parse(r#"{"status": "queued", "prior_status": "failed", "failures": 3, "task_id": "t-1"}"#)
            .unwrap();
    assert_eq!(result::failures(&queued, &forge), 2.0);
    verdict(&root, "t-2", r#"{"overall": "bogus"}"#);
    let judged = |task: &str| result::judged(&rec("failed", task), &forge);
    assert!(judged("t-1") && judged("t-2") && !judged("t-0"));
}

#[test]
fn status_shows_failed_unmet_and_verified_in_separate_groups() {
    let root = tmp("groups");
    put(&root, "a", r#"{"key": "a", "status": "running"}"#);
    put(
        &root,
        "b",
        r#"{"key": "b", "status": "failed", "reason": "it crashed"}"#,
    );
    put(
        &root,
        "c",
        r#"{"key": "c", "status": "unmet", "reason": "verdict unmet: check"}"#,
    );
    put(
        &root,
        "d",
        &format!(r#"{{"key": "d", "status": "verified", "reason": "{REFUSED}"}}"#),
    );
    put(
        &root,
        "e",
        r#"{"key": "e", "status": "failed", "reason": "no verdict"}"#,
    );
    let out = ok(&squad(&root, &["status", "p"]));
    let body: Vec<&str> = out.lines().skip(1).collect();
    assert_eq!(
        body,
        [
            "a: running",
            "failed:",
            "b: failed it crashed",
            "e: failed no verdict",
            "unmet:",
            "c: unmet verdict unmet: check",
            "verified:",
            &format!("d: verified {REFUSED}"),
        ]
    );
    let v = parse(&ok(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("{v:?}")
    };
    let names: Vec<(String, String)> = rows.iter().map(|r| (s(r, "key"), s(r, "status"))).collect();
    for (k, st) in [("b", "failed"), ("c", "unmet"), ("d", "verified")] {
        assert!(names.contains(&(k.into(), st.into())), "{names:?}");
    }
    for r in rows.iter().filter(|r| s(r, "key") != "a") {
        assert_eq!(s(r, "outcome"), "fail", "{r:?}");
    }
    assert_eq!(v.get("waiting_on_owner"), Some(&Value::int(4)));
}

#[test]
fn a_failed_record_with_a_verdict_reads_as_unmet_or_verified_and_stays_unwritten() {
    let root = tmp("failed-with-verdict");
    verdict(&root, "t-1", UNMET);
    verdict(&root, "t-2", MET);
    let unmet = r#"{"key": "u", "status": "failed", "reason": "verdict unmet", "task_id": "t-1", "failures": 1}"#;
    let met = format!(
        r#"{{"key": "v", "status": "failed", "reason": "{REFUSED}", "task_id": "t-2", "failures": 1}}"#
    );
    let crash = r#"{"key": "x", "status": "failed", "reason": "worker exit 1", "task_id": "t-3", "failures": 1}"#;
    put(&root, "u", unmet);
    put(&root, "v", &met);
    put(&root, "x", crash);
    let v = parse(&ok(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("{v:?}")
    };
    let row = |k: &str| rows.iter().find(|r| s(r, "key") == k).unwrap().clone();
    assert_eq!(s(&row("u"), "status"), "unmet");
    assert_eq!(
        s(&row("u"), "reason"),
        "verdict unmet: check, adversarial-review"
    );
    assert_eq!(s(&row("v"), "status"), "verified");
    assert_eq!(s(&row("v"), "reason"), REFUSED);
    assert_eq!(s(&row("x"), "status"), "failed");
    assert_eq!(fs::read_to_string(wf(&root, "u")).unwrap(), unmet);
    assert_eq!(fs::read_to_string(wf(&root, "v")).unwrap(), met);
    assert_eq!(fs::read_to_string(wf(&root, "x")).unwrap(), crash);
}

#[test]
fn the_fence_graph_gains_unmet_and_verified_and_refuses_any_other_new_move() {
    let retry = ["queued", "running", "needs_owner", "cancelled"];
    for end in ["unmet", "verified"] {
        assert!(moves(Some("running")).contains(&end));
        assert!(moves(Some("stopping")).contains(&end));
        assert_eq!(moves(Some(end)), retry, "{end}");
        for from in [
            None,
            Some("queued"),
            Some("interrupted"),
            Some("failed"),
            Some("stalled"),
            Some("waits_owner"),
            Some("stopped"),
            Some("needs_owner"),
            Some("done"),
            Some("cancelled"),
        ] {
            assert!(!moves(from).contains(&end), "{from:?} -> {end}");
        }
    }

    let root = tmp("fence");
    let engine = squad_core::Engine {
        store: squad_adapters::FileStore::new(root.join(".claude/squad")),
        clock: squad_adapters::SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let at = |status: &str| -> Value {
        parse(&format!(r#"{{"key": "k", "status": "{status}"}}"#)).unwrap()
    };
    for (from, to) in [
        ("queued", "unmet"),
        ("waits_owner", "verified"),
        ("unmet", "done"),
        ("verified", "waits_owner"),
        ("unmet", "verified"),
    ] {
        put(
            &root,
            "k",
            &format!(r#"{{"key": "k", "status": "{from}"}}"#),
        );
        match engine.put_worker("p", "k", at(to), &[]) {
            Err(FenceError::Refused(why)) => {
                assert_eq!(why, format!("{from} -> {to} is not an allowed move"))
            }
            other => panic!("{from} -> {to}: {other:?}"),
        }
        assert_eq!(s(&record(&root, "k"), "status"), from);
    }
    put(
        &root,
        "k",
        r#"{"key": "k", "status": "unmet", "failures": 2}"#,
    );
    let back = engine.put_worker("p", "k", at("queued"), &[]).unwrap();
    assert_eq!(back.get("failures"), Some(&Value::int(2)));
}

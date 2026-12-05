mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const DUE: &str = r#"{"items": [{"id": "s1", "next": "2000-01-01T00:00:00Z", "text": "hello", "actor": "lead"}]}"#;
const EVERY_SECOND: &str = r#"{"items": [{"id": "s1", "next": "2000-01-01T00:00:00Z", "every": 1, "text": "hello", "actor": "lead"}]}"#;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-pass-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn script(root: &Path, rel: &str, body: &str) -> String {
    put(root, rel, &format!("#!/bin/sh\n{body}\n"));
    let f = root.join(rel);
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f.to_string_lossy().into_owned()
}

fn spec(root: &Path, watch: &str) {
    put(
        root,
        ".claude/squad/p/squad.yaml",
        &format!("apiVersion: squad/v1\nkind: Squad\nspec:\n{watch}"),
    );
}

fn yaml(root: &Path, watch: &str) {
    spec(root, watch);
    let o = command(root, &["apply", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn recording_pass_command(root: &Path, then: &str) -> String {
    script(
        root,
        "bin/pass",
        &format!(
            "n=$(($(cat calls.log 2>/dev/null | wc -l) + 1))\n\
             echo \"call $n: $1 $2 $(tr -d '\\n' < .claude/squad/p/schedules.json 2>/dev/null)\" >> calls.log\n\
             echo \"pass out $n\"\necho \"pass err $n\" >&2\n{then}"
        ),
    )
}

fn command(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_WATCH_SEC", "1")
        .env("SQUAD_LOAD_MAX", "1000")
        .env("TZ", "UTC")
        .env_remove("SQUAD_PASS_TIMEOUT_SEC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_FORGE_COMMAND")
        .env_remove("SQUAD_NOW")
        .stdin(Stdio::null());
    c
}

fn watch_once(root: &Path) -> Output {
    command(root, &["watch", "p"]).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn calls(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("calls.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

fn at(lines: &[String], want: &str) -> usize {
    lines
        .iter()
        .position(|l| l.starts_with(want))
        .unwrap_or_else(|| panic!("no line {want:?} in {lines:#?}"))
}

fn queued(root: &Path) {
    put(
        root,
        ".claude/squad/p/cards/k.md",
        "---\ntitle: k\nrepo: r\n---\nbody\n",
    );
    put(
        root,
        ".claude/squad/p/queue.json",
        r#"[{"project": "p", "key": "k", "priority": 0, "queued_at": "2026-12-03T00:00:00Z", "blocker": {"kind": "new", "text": ""}}]"#,
    );
}

fn read_lines(child: &mut Child) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    let r = BufReader::new(child.stdout.take().unwrap());
    std::thread::spawn(move || {
        for l in r.lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    rx
}

#[test]
fn every_loop_pass_runs_the_pass_command_once_first_before_the_tick_and_the_schedules() {
    let root = tmp("order");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    let pass = recording_pass_command(&root, "");
    yaml(
        &root,
        &format!("  watch:\n    passCommand: [\"{pass}\", \"{{root}}\", \"{{project}}\"]\n"),
    );
    queued(&root);
    put(&root, ".claude/squad/p/schedules.json", EVERY_SECOND);
    let mut child = command(&root, &["watch", "p", "--loop"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let rx = read_lines(&mut child);
    let mut seen = Vec::new();
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end && !seen.iter().any(|l: &String| l == "pass out 3") {
        if let Ok(l) = rx.recv_timeout(Duration::from_millis(200)) {
            seen.push(l);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    let first = at(&seen, "pass out 1");
    assert_eq!(first, 0, "the pass command runs first: {seen:#?}");
    let tick = at(&seen, "waiting k: ");
    let sent = at(&seen, "schedule s1: sent");
    let second = at(&seen, "pass out 2");
    assert!(first < tick && tick < sent && sent < second, "{seen:#?}");
    let runs = |a: usize, b: usize| {
        seen[a..b]
            .iter()
            .filter(|l| l.starts_with("pass out"))
            .count()
    };
    assert_eq!(runs(first, second), 1, "once per pass: {seen:#?}");
    assert_eq!(runs(second, at(&seen, "pass out 3")), 1, "{seen:#?}");
    let c = calls(&root);
    assert!(
        c[0].starts_with(&format!("call 1: {} p {EVERY_SECOND}", root.display())),
        "root and project are filled in, and the due schedule is still there: {c:#?}"
    );
}

#[test]
fn a_schedule_the_pass_command_marks_done_is_not_sent_again_in_that_pass() {
    let root = tmp("done");
    let pass = recording_pass_command(
        &root,
        "echo '{\"items\": []}' > .claude/squad/p/schedules.json",
    );
    yaml(&root, &format!("  watch:\n    passCommand: [\"{pass}\"]\n"));
    put(&root, ".claude/squad/p/schedules.json", DUE);
    let o = watch_once(&root);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(calls(&root).len(), 1);
    assert!(!out(&o).contains("schedule s1"), "{}", out(&o));
    let threads = root.join(".claude/squad/p/threads");
    assert!(
        !threads.exists() || fs::read_dir(&threads).unwrap().count() == 0,
        "no message was sent"
    );
}

#[test]
fn a_failing_pass_command_is_logged_with_its_exit_and_the_pass_goes_on() {
    let root = tmp("exit");
    let pass = recording_pass_command(&root, "exit 3");
    yaml(&root, &format!("  watch:\n    passCommand: [\"{pass}\"]\n"));
    put(&root, ".claude/squad/p/schedules.json", DUE);
    let o = watch_once(&root);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let lines: Vec<String> = out(&o).lines().map(String::from).collect();
    let failed = at(&lines, "pass command: exit 3");
    assert!(failed < at(&lines, "schedule s1: sent"), "{lines:#?}");
}

#[test]
fn a_pass_command_past_its_timeout_is_logged_as_timed_out_and_the_pass_goes_on() {
    let root = tmp("timeout");
    let pass = recording_pass_command(&root, "exec sleep 30");
    yaml(&root, &format!("  watch:\n    passCommand: [\"{pass}\"]\n"));
    put(&root, ".claude/squad/p/schedules.json", DUE);
    let t = Instant::now();
    let o = command(&root, &["watch", "p"])
        .env("SQUAD_PASS_TIMEOUT_SEC", "1")
        .output()
        .unwrap();
    assert!(
        t.elapsed() < Duration::from_secs(20),
        "the watch waited for the sleeper"
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let lines: Vec<String> = out(&o).lines().map(String::from).collect();
    let late = at(&lines, "pass command: timed out after 1 s");
    assert!(late < at(&lines, "schedule s1: sent"), "{lines:#?}");
}

#[test]
fn the_pass_command_output_goes_to_the_watch_log() {
    let root = tmp("log");
    let pass = recording_pass_command(&root, "");
    yaml(&root, &format!("  watch:\n    passCommand: [\"{pass}\"]\n"));
    let o = watch_once(&root);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let lines: Vec<String> = out(&o).lines().map(String::from).collect();
    at(&lines, "pass out 1");
    at(&lines, "pass err 1");
}

#[test]
fn without_a_pass_command_the_watch_sends_the_due_schedule_as_today() {
    let root = tmp("none");
    recording_pass_command(&root, "");
    yaml(&root, "  workers:\n    max: 2\n");
    put(&root, ".claude/squad/p/schedules.json", DUE);
    let o = watch_once(&root);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(calls(&root).len(), 0);
    assert!(
        out(&o).lines().any(|l| l == "schedule s1: sent"),
        "{}",
        out(&o)
    );
    assert!(!out(&o).contains("pass command"), "{}", out(&o));
}

#[test]
fn validate_refuses_a_pass_command_that_is_not_a_list_of_strings() {
    let root = tmp("validate");
    let list = "spec.watch.passCommand must be a list of strings";
    for (watch, line, why) in [
        ("  watch:\n    passCommand: bin/pass {root}\n", 5, list),
        (
            "  watch:\n    passCommand:\n      - name: x\n",
            6,
            "a list item must be a plain value",
        ),
        ("  watch:\n    passCommand:\n      a: b\n", 5, list),
    ] {
        spec(&root, watch);
        let o = command(&root, &["validate", "p"]).output().unwrap();
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert_eq!(o.status.code(), Some(1), "{watch}: {err}");
        assert!(
            err.ends_with(&format!("squad.yaml:{line}: {why}\n")),
            "{watch}: {err}"
        );
    }
    spec(&root, "  watch:\n    passCommand: [bin/pass, \"{root}\"]\n");
    let o = command(&root, &["validate", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn plan_and_apply_show_a_pass_command_change() {
    let root = tmp("plan");
    yaml(&root, "  workers:\n    max: 2\n");
    spec(
        &root,
        "  workers:\n    max: 2\n  watch:\n    passCommand: [bin/pass]\n",
    );
    let o = command(&root, &["plan", "p"]).output().unwrap();
    assert_eq!(o.status.code(), Some(2), "{}", out(&o));
    assert!(out(&o).contains("watch.passCommand"), "{}", out(&o));
    let o = command(&root, &["apply", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = command(&root, &["plan", "p"]).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
}

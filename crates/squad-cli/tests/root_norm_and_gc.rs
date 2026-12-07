use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-gc-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/app/workers")).unwrap();
    fs::create_dir_all(d.join(".claude/squad/app/cards")).unwrap();
    fs::write(
        d.join(".claude/squad/app/SQUAD.md"),
        "# squad: app\n\nrepos: app\n",
    )
    .unwrap();
    d
}

fn run_squad(root_env: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root_env)
        .env("SQUAD_NOW", "2026-12-07T12:00:00Z")
        .output()
        .unwrap()
}

#[test]
fn squad_root_ending_in_dot_claude_squad_is_normalized() {
    let d = tmp("norm");
    let nested_env = d.join(".claude/squad");
    let o = run_squad(&nested_env, &["gc", "--days", "14"]);
    assert!(
        o.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        !d.join(".claude/squad/.claude").exists(),
        "nested .claude/squad/.claude was created"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn uninitialized_project_never_creates_run_lock_or_state_json() {
    let d = tmp("uninit");
    let o = run_squad(&d, &["run", "typo", "c1"]);
    assert!(!o.status.success());
    assert!(
        !d.join(".claude/squad/typo/run.lock").exists(),
        "run.lock created in uninitialized project dir"
    );
    let _ = run_squad(&d, &["status", "typo"]);
    assert!(
        !d.join(".claude/squad/typo/state.json").exists(),
        "state.json created in uninitialized project dir"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn gc_archives_old_terminal_workers_removes_orphan_locks_and_compacts_state() {
    let d = tmp("gc-apply");
    let wdir = d.join(".claude/squad/app/workers");
    // Old done worker (30d old) -> archived
    fs::write(
        wdir.join("old-done.json"),
        r#"{"key": "old-done", "status": "done", "finished": "2026-11-01T00:00:00Z"}"#,
    )
    .unwrap();
    fs::write(wdir.join("old-done.json.lock"), "").unwrap();
    // Recent done worker (2d old) -> kept
    fs::write(
        wdir.join("new-done.json"),
        r#"{"key": "new-done", "status": "done", "finished": "2026-12-05T00:00:00Z"}"#,
    )
    .unwrap();
    // Old running worker -> kept (non-terminal)
    fs::write(
        wdir.join("old-run.json"),
        r#"{"key": "old-run", "status": "running", "started": "2026-11-01T00:00:00Z"}"#,
    )
    .unwrap();
    // Orphan zero-byte lock -> removed
    fs::write(wdir.join("ghost.json.lock"), "").unwrap();
    // state.json with old-done and new-done
    fs::write(
        d.join(".claude/squad/app/state.json"),
        r#"{"project": "app", "workers": [{"key": "old-done"}, {"key": "new-done"}]}"#,
    )
    .unwrap();

    // Dry run touches nothing.
    let dry = run_squad(&d, &["gc", "--days", "14"]);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    let v = parse(&String::from_utf8_lossy(&dry.stdout)).unwrap();
    assert_eq!(v.get("apply"), Some(&Value::Bool(false)));
    assert_eq!(v.get("archived").and_then(Value::as_f64), Some(1.0));
    assert_eq!(v.get("locks_removed").and_then(Value::as_f64), Some(2.0));
    assert!(wdir.join("old-done.json").exists());
    assert!(wdir.join("ghost.json.lock").exists());

    // --apply archives old-done, removes orphan locks, compacts state.json.
    let applied = run_squad(&d, &["gc", "--days", "14", "--apply"]);
    assert!(
        applied.status.success(),
        "{}",
        String::from_utf8_lossy(&applied.stderr)
    );
    assert!(!wdir.join("old-done.json").exists());
    assert!(wdir.join(".archive/old-done.json").exists());
    assert!(wdir.join("new-done.json").exists());
    assert!(wdir.join("old-run.json").exists());
    assert!(!wdir.join("old-done.json.lock").exists());
    assert!(!wdir.join("ghost.json.lock").exists());

    let state =
        parse(&fs::read_to_string(d.join(".claude/squad/app/state.json")).unwrap()).unwrap();
    let keys: Vec<&str> = match state.get("workers") {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(|r| r.get("key").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    };
    assert_eq!(keys, vec!["new-done"]);
    let _ = fs::remove_dir_all(&d);
}

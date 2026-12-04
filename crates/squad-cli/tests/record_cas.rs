use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-record-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p1/workers")).unwrap();
    d
}

fn wf(root: &Path) -> PathBuf {
    root.join(".claude/squad/p1/workers/k.json")
}

fn rec(root: &Path, json: &str) {
    fs::write(wf(root), json).unwrap();
}

fn cmd(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.arg("record")
        .arg("p1")
        .arg("k")
        .args(args)
        .env("SQUAD_ROOT", root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

fn record(root: &Path, args: &[&str]) -> Output {
    cmd(root, args).output().unwrap()
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn read(root: &Path) -> Value {
    parse(&fs::read_to_string(wf(root)).unwrap()).unwrap()
}

fn field(root: &Path, k: &str) -> String {
    match read(root).get(k) {
        Some(Value::Str(s)) => s.clone(),
        Some(Value::Num(n)) => n.clone(),
        Some(v) => format!("{v:?}"),
        None => String::new(),
    }
}

fn move_to(root: &Path, to: &str, args: &[&str]) -> i32 {
    let json = format!("{{\"status\":\"{to}\"}}");
    let mut all = args.to_vec();
    all.extend(["--json", &json]);
    code(&record(root, &all))
}

#[test]
fn the_current_attempt_writes_its_fields_along_an_allowed_move() {
    let r = tmp("writes");
    rec(
        &r,
        r#"{"key":"k","status":"running","dispatch":"d2","attempt":2,"repo":"x"}"#,
    );
    let o = record(
        &r,
        &[
            "--dispatch",
            "d2",
            "--attempt",
            "2",
            "--json",
            r#"{"status":"waits_owner","task_id":"t1","pid":null}"#,
        ],
    );
    assert_eq!(code(&o), 0, "{}", err(&o));
    let now = read(&r);
    assert_eq!(field(&r, "status"), "waits_owner");
    assert_eq!(field(&r, "task_id"), "t1");
    assert_eq!(field(&r, "repo"), "x", "the other fields stay");
    assert_eq!(now.get("pid"), Some(&Value::Null));
    assert_eq!(field(&r, "failures"), "0");
    let printed = parse(String::from_utf8(o.stdout).unwrap().trim()).unwrap();
    assert_eq!(printed.get("task_id"), now.get("task_id"));
}

#[test]
fn a_stale_attempt_is_refused_with_exit_3_and_the_record_is_unchanged() {
    let r = tmp("stale");
    let before = r#"{"key":"k","status":"running","dispatch":"d2","attempt":2}"#;
    rec(&r, before);
    for (d, n) in [("d1", "1"), ("d2", "1"), ("d1", "2")] {
        let o = record(
            &r,
            &[
                "--dispatch",
                d,
                "--attempt",
                n,
                "--json",
                r#"{"status":"waits_owner"}"#,
            ],
        );
        assert_eq!(code(&o), 3, "{d}/{n}: {}", err(&o));
        assert!(
            err(&o).contains("squad moved on from this attempt"),
            "{}",
            err(&o)
        );
        assert_eq!(fs::read_to_string(wf(&r)).unwrap(), before);
    }
}

#[test]
fn a_move_the_fence_forbids_is_refused_with_exit_2_and_named() {
    let r = tmp("forbidden");
    let before = r#"{"key":"k","status":"queued","dispatch":"d","attempt":1}"#;
    rec(&r, before);
    let o = record(
        &r,
        &[
            "--dispatch",
            "d",
            "--attempt",
            "1",
            "--status",
            "queued",
            "--json",
            r#"{"status":"done"}"#,
        ],
    );
    assert_eq!(code(&o), 2);
    assert!(
        err(&o).contains("queued -> done is not an allowed move"),
        "{}",
        err(&o)
    );
    assert_eq!(fs::read_to_string(wf(&r)).unwrap(), before);
}

#[test]
fn two_writers_racing_on_one_attempt_one_wins_one_gets_exit_3() {
    let r = tmp("race");
    for i in 0..30 {
        rec(
            &r,
            r#"{"key":"k","status":"running","dispatch":"d","attempt":1}"#,
        );
        let spawn = |to: &str| {
            let json = format!("{{\"status\":\"{to}\"}}");
            cmd(
                &r,
                &["--dispatch", "d", "--attempt", "1", "--json", json.as_str()],
            )
            .spawn()
            .unwrap()
        };
        let (a, b) = (spawn("waits_owner"), spawn("failed"));
        let (a, b) = (a.wait_with_output().unwrap(), b.wait_with_output().unwrap());
        let mut codes = [code(&a), code(&b)];
        codes.sort();
        assert_eq!(codes, [0, 3], "round {i}: {} {}", err(&a), err(&b));
        let won = if code(&a) == 0 {
            "waits_owner"
        } else {
            "failed"
        };
        assert_eq!(
            field(&r, "status"),
            won,
            "round {i}: the record is the winner's"
        );
    }
}

#[test]
fn bad_arguments_are_refused_with_exit_2_and_write_nothing() {
    let r = tmp("usage");
    for args in [
        &["--json", "not json"][..],
        &["--json", "[1]"],
        &["--attempt", "1"],
        &["--dispatch", "d", "--json", "{}"],
        &["--attempt", "x", "--dispatch", "d", "--json", "{}"],
        &["--json", "{}", "--bogus", "x"],
        &["--json"],
        &["--attempt", "1.5", "--dispatch", "d", "--json", "{}"],
        &["--attempt", "-1", "--dispatch", "d", "--json", "{}"],
        &["--json", "{}", "--json", "{}"],
        &["--status", "running,", "--json", "{}"],
        &["--status", "", "--json", "{}"],
    ] {
        let o = record(&r, args);
        assert_eq!(code(&o), 2, "{args:?}: {}", err(&o));
        assert!(!wf(&r).exists(), "{args:?}");
    }
    for (p, k) in [("P1", "k"), ("p1", "../k"), ("p1", ""), ("p2", "k")] {
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(["record", p, k, "--json", "{}"])
            .env("SQUAD_ROOT", &r)
            .output()
            .unwrap();
        assert_eq!(code(&o), 2, "{p}/{k}");
    }
}

#[test]
fn fence_suite_allowed_moves() {
    let r = tmp("moves");
    rec(&r, r#"{"key":"k","status":"queued"}"#);
    assert_eq!(move_to(&r, "running", &[]), 0, "queued -> running");
    assert_eq!(move_to(&r, "waits_owner", &[]), 0, "running -> waits_owner");
    assert_eq!(move_to(&r, "done", &[]), 0, "waits_owner -> done");
    let o = record(&r, &["--json", r#"{"status":"running"}"#]);
    assert_eq!(code(&o), 2, "done is final");
    assert!(err(&o).contains("(done is final)"), "{}", err(&o));
    assert_eq!(field(&r, "status"), "done");
    let o = record(
        &r,
        &["--json", r#"{"status":"done","rework":{"ended":"x"}}"#],
    );
    assert_eq!(
        code(&o),
        0,
        "a final record still takes fields: {}",
        err(&o)
    );
    assert!(fs::read_to_string(wf(&r))
        .unwrap()
        .contains("\"ended\": \"x\""));

    rec(&r, r#"{"key":"k","status":"cancelled"}"#);
    assert_eq!(move_to(&r, "queued", &[]), 2, "cancelled is final");
    rec(&r, r#"{"key":"k","status":"queued"}"#);
    assert_eq!(
        move_to(&r, "done", &[]),
        2,
        "queued -> done is outside the graph"
    );
    rec(&r, r#"{"key":"k","status":"running"}"#);
    assert_eq!(move_to(&r, "stopping", &[]), 0);
    assert_eq!(move_to(&r, "interrupted", &[]), 0);
    assert_eq!(move_to(&r, "needs_owner", &[]), 0);
    assert_eq!(move_to(&r, "running", &[]), 0, "the owner's start");
}

#[test]
fn fence_suite_compare_and_set_on_the_attempt() {
    let r = tmp("cas");
    rec(
        &r,
        r#"{"key":"k","status":"running","dispatch":"d2","attempt":2}"#,
    );
    let old = ["--dispatch", "d1", "--attempt", "1", "--status", "running"];
    assert_eq!(move_to(&r, "waits_owner", &old), 3, "an older attempt (d1)");
    assert_eq!(field(&r, "status"), "running");
    let stale = ["--dispatch", "d2", "--attempt", "1"];
    assert_eq!(
        move_to(&r, "waits_owner", &stale),
        3,
        "a stale attempt number"
    );
    let now = ["--dispatch", "d2", "--attempt", "2", "--status", "running"];
    assert_eq!(move_to(&r, "waits_owner", &now), 0, "the current attempt");
}

#[test]
fn fence_suite_failures() {
    let r = tmp("failures");
    rec(&r, r#"{"key":"k","status":"running"}"#);
    for to in ["failed", "running", "stalled", "running"] {
        assert_eq!(move_to(&r, to, &[]), 0, "{to}");
    }
    assert_eq!(field(&r, "failures"), "2", "failed and stalled each count");
    assert_eq!(move_to(&r, "interrupted", &[]), 0);
    assert_eq!(
        field(&r, "failures"),
        "3",
        "an interruption too: the owner's turn"
    );
    assert_eq!(move_to(&r, "running", &[]), 0);
    assert_eq!(move_to(&r, "waits_owner", &[]), 0);
    assert_eq!(
        field(&r, "failures"),
        "0",
        "a passing attempt clears the count"
    );
}

#[test]
fn fence_suite_status_any_of() {
    let r = tmp("anyof");
    rec(
        &r,
        r#"{"key":"k","status":"stalled","dispatch":"d","attempt":1}"#,
    );
    let retry = [
        "--dispatch",
        "d",
        "--attempt",
        "1",
        "--status",
        "failed,stalled,interrupted",
    ];
    assert_eq!(
        move_to(&r, "running", &retry),
        0,
        "a retry from any failed status"
    );
    assert_eq!(
        move_to(&r, "running", &retry),
        3,
        "running is not a failed status"
    );
}

#[test]
fn a_field_write_racing_a_move_keeps_both() {
    let r = tmp("merge");
    for i in 0..30 {
        rec(
            &r,
            r#"{"key":"k","status":"running","dispatch":"d","attempt":1}"#,
        );
        let note = cmd(&r, &["--json", r#"{"note":"x"}"#]).spawn().unwrap();
        let moved = cmd(
            &r,
            &[
                "--dispatch",
                "d",
                "--attempt",
                "1",
                "--json",
                r#"{"status":"waits_owner"}"#,
            ],
        )
        .spawn()
        .unwrap();
        let (note, moved) = (
            note.wait_with_output().unwrap(),
            moved.wait_with_output().unwrap(),
        );
        assert_eq!(
            (code(&note), code(&moved)),
            (0, 0),
            "round {i}: {} {}",
            err(&note),
            err(&moved)
        );
        assert_eq!(field(&r, "status"), "waits_owner", "round {i}");
        assert_eq!(field(&r, "note"), "x", "round {i}");
    }
}

#[test]
fn a_stale_attempt_exits_3_whatever_the_record_values_say() {
    let r = tmp("crafted");
    rec(
        &r,
        r#"{"key":"k","status":"running","dispatch":"x is not an allowed move","attempt":2}"#,
    );
    let o = record(
        &r,
        &[
            "--dispatch",
            "d",
            "--attempt",
            "2",
            "--json",
            r#"{"status":"done"}"#,
        ],
    );
    assert_eq!(code(&o), 3, "{}", err(&o));
}

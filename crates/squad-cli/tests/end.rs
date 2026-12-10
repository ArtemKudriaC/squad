use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn root(name: &str, record: Option<&str>) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-end-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let app = d.join(".claude/squad/app");
    fs::create_dir_all(app.join("cards")).unwrap();
    fs::create_dir_all(app.join("workers")).unwrap();
    fs::write(app.join("SQUAD.md"), "# app\n\nrepos: brain\n").unwrap();
    fs::write(
        app.join("cards/card.md"),
        "---\nrepo: brain\ntitle: Fix brain\n---\nbody\n",
    )
    .unwrap();
    if let Some(r) = record {
        fs::write(app.join("workers/card.json"), r).unwrap();
    }
    fs::write(
        app.join("queue.json"),
        r#"[{"project":"app","key":"card","priority":0,"queued_at":"2026-12-01T00:00:00Z","blocker":{"kind":"slots","text":"1 workers run"}}]"#,
    )
    .unwrap();
    d
}

const QUEUED: &str = r#"{"key":"card","repo":"brain","status":"queued","hold":"slots","reason":"1 workers run","queued_at":"2026-12-01T00:00:00Z"}"#;

fn cmd(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args).env("SQUAD_ROOT", root).stdin(Stdio::null());
    for k in [
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "SQUAD_KEY",
    ] {
        c.env_remove(k);
    }
    c.env("SQUAD_PROJECT", "app").env_remove("SQUAD_ROLE");
    c
}
fn end(root: &Path, outcome: &str, reason: &str) -> (i32, String, String) {
    let mut args = vec!["end", "app", "card", outcome];
    if !reason.is_empty() {
        args.push(reason);
    }
    let out = cmd(root, &args).output().unwrap();
    let (o, e) = (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    );
    println!("end {outcome}: exit {:?}\n{o}{e}", out.status.code());
    (out.status.code().unwrap_or(-1), o, e)
}

fn record(root: &Path) -> Value {
    let raw = fs::read_to_string(root.join(".claude/squad/app/workers/card.json")).unwrap();
    parse(&raw).unwrap()
}

fn status(root: &Path) -> String {
    record(root)
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn queued_keys(root: &Path) -> Vec<String> {
    let raw = fs::read_to_string(root.join(".claude/squad/app/queue.json")).unwrap();
    match parse(&raw).unwrap() {
        Value::Arr(a) => a
            .iter()
            .filter_map(|e| e.get("key").and_then(Value::as_str).map(String::from))
            .collect(),
        _ => panic!("queue.json is not an array"),
    }
}
fn stays_out(root: &Path) {
    assert!(queued_keys(root).is_empty(), "card still in queue.json");
    let out = cmd(root, &["tick", "app"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!text.contains("started"), "tick started it: {text}");
    assert_ne!(status(root), "queued");
    assert_ne!(status(root), "running");
}

#[test]
fn complete_closes_a_queued_card() {
    let r = root("complete", Some(QUEUED));
    let (code, out, _) = end(&r, "complete", "merged by hand");
    assert_eq!(code, 0);
    assert!(out.contains("the card is done"), "{out}");
    assert_eq!(status(&r), "done");
    stays_out(&r);
}

#[test]
fn block_closes_a_queued_card_to_the_owner() {
    let r = root("block", Some(QUEUED));
    let (code, out, _) = end(&r, "block", "needs a decision");
    assert_eq!(code, 0);
    assert!(out.contains("waits for the owner"), "{out}");
    assert_eq!(status(&r), "needs_owner");
    stays_out(&r);
}

#[test]
fn cancel_still_cancels_a_queued_card() {
    let r = root("cancel", Some(QUEUED));
    let (code, out, _) = end(&r, "cancel", "");
    assert_eq!(code, 0);
    assert!(out.contains("the card is cancelled"), "{out}");
    assert_eq!(status(&r), "cancelled");
    stays_out(&r);
}

#[test]
fn release_keeps_a_queued_card_in_the_queue() {
    let r = root("release", Some(QUEUED));
    let (code, _, _) = end(&r, "release", "");
    assert_eq!(code, 0);
    assert_eq!(status(&r), "queued");
    assert_eq!(queued_keys(&r), vec!["card".to_string()]);
}

#[test]
fn cancel_closes_a_card_that_never_ran() {
    let r = root("never-cancel", None);
    let (code, out, err) = end(&r, "cancel", "");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("the card is cancelled"), "{out}");
    assert_eq!(status(&r), "cancelled");
    stays_out(&r);
}

#[test]
fn complete_closes_a_card_that_never_ran() {
    let r = root("never-complete", None);
    let (code, out, err) = end(&r, "complete", "done elsewhere");
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("the card is done"), "{out}");
    assert_eq!(status(&r), "done");
    assert_eq!(
        record(&r).get("repo").and_then(Value::as_str),
        Some("brain")
    );
    stays_out(&r);
}

#[test]
fn a_card_with_no_file_and_no_record_still_has_no_worker() {
    let r = root("nothing", None);
    fs::remove_file(r.join(".claude/squad/app/cards/card.md")).unwrap();
    let (code, _, err) = end(&r, "cancel", "");
    assert_ne!(code, 0);
    assert!(err.contains("has no worker"), "{err}");
}

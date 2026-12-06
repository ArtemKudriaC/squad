use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-reopen-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/app/cards")).unwrap();
    fs::create_dir_all(d.join(".claude/squad/app/workers")).unwrap();
    fs::write(
        d.join(".claude/squad/app/SQUAD.md"),
        "# app\n\nrepos: brain\n",
    )
    .unwrap();
    d
}

fn run_squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("SQUAD_ACTOR", "owner")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

#[test]
fn cli_reopen_transitions_done_card_and_updates_queue_and_status() {
    let root = tmp("happy");
    fs::write(
        root.join(".claude/squad/app/cards/card.md"),
        "---\nrepo: brain\ntitle: Fix brain\n---\nbody\n",
    )
    .unwrap();
    fs::write(
        root.join(".claude/squad/app/workers/card.json"),
        r#"{"key":"card","repo":"brain","status":"done","finished":"2026-12-01T00:00:00Z","mr_url":"https://forge.example/mr/1","hold":"main"}"#,
    )
    .unwrap();

    let out = run_squad(&root, &["reopen", "app", "card", "--reason", "regression"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let rec: Value = parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
    assert_eq!(rec.get("status").and_then(Value::as_str), Some("queued"));
    assert_eq!(
        rec.get("prior_status").and_then(Value::as_str),
        Some("done")
    );
    assert_eq!(rec.get("reopens").and_then(Value::as_f64), Some(1.0));
    assert!(rec.get("finished").is_none());
    assert!(rec.get("mr_url").is_none());
    assert!(rec.get("hold").is_none());

    let q_raw = fs::read_to_string(root.join(".claude/squad/app/queue.json")).unwrap();
    let q: Value = parse(&q_raw).unwrap();
    let Value::Arr(items) = q else {
        panic!("expected queue.json array");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].get("key").and_then(Value::as_str), Some("card"));

    let st = run_squad(&root, &["status", "app", "--json"]);
    assert_eq!(
        st.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&st.stderr)
    );
    let st_json: Value = parse(&String::from_utf8_lossy(&st.stdout)).unwrap();
    let Value::Arr(workers) = st_json.get("workers").unwrap() else {
        panic!("expected workers array");
    };
    assert_eq!(
        workers[0].get("status").and_then(Value::as_str),
        Some("queued")
    );
    assert_eq!(workers[0].get("finished"), Some(&Value::Null));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cli_reopen_refuses_cancelled_and_wontfix_and_record_still_refuses_done_to_queued() {
    let root = tmp("refuse");
    fs::write(
        root.join(".claude/squad/app/cards/c1.md"),
        "---\nrepo: brain\n---\nbody\n",
    )
    .unwrap();
    fs::write(
        root.join(".claude/squad/app/workers/c1.json"),
        r#"{"key":"c1","repo":"brain","status":"cancelled"}"#,
    )
    .unwrap();
    let out = run_squad(&root, &["reopen", "app", "c1", "--reason", "regression"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cancelled"));

    fs::write(
        root.join(".claude/squad/app/cards/c2.md"),
        "---\nrepo: brain\nresolution: wontfix\n---\nbody\n",
    )
    .unwrap();
    fs::write(
        root.join(".claude/squad/app/workers/c2.json"),
        r#"{"key":"c2","repo":"brain","status":"done"}"#,
    )
    .unwrap();
    let out = run_squad(&root, &["reopen", "app", "c2", "--reason", "regression"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("wontfix"));

    let rec = run_squad(
        &root,
        &["record", "app", "c2", "--json", r#"{"status":"queued"}"#],
    );
    assert_eq!(rec.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&rec.stderr).contains("done is final"));

    let _ = fs::remove_dir_all(&root);
}

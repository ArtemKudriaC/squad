use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const SID: &str = "5e55e55e-0000-4000-8000-00000000000a";

fn world(name: &str, last: &str) -> PathBuf {
    let root: PathBuf =
        std::env::temp_dir().join(format!("squad-login-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let p = root.join(".claude/squad/app");
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("SQUAD.md"), "# squad: app\n\nrepos: app\n").unwrap();
    fs::write(p.join("lead.id"), format!("{SID}\n")).unwrap();
    let transcripts = root.join(".claude/projects/x");
    fs::create_dir_all(&transcripts).unwrap();
    let filler = "{\"type\": \"assistant\", \"text\": \"authentication_failed\"}\n".repeat(4000);
    fs::write(
        transcripts.join(format!("{SID}.jsonl")),
        format!("{{\"error\": \"authentication_failed\"}}\n{filler}{last}\n"),
    )
    .unwrap();
    let claude = root.join("claude");
    let row = format!(
        "[{{\"id\": \"{SID}\", \"pid\": {}, \"status\": \"idle\"}}]",
        std::process::id()
    );
    fs::write(&claude, format!("#!/bin/sh\necho '{row}'\n")).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    root
}

fn run(root: &Path, args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_CLAUDE", root.join("claude"))
        .env("LAUNCH_AGENTS_DIR", root.join("agents"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    parse(&String::from_utf8_lossy(&out.stdout)).unwrap()
}

fn login(lead: &Value) -> Option<&Value> {
    lead.get("login")
}

#[test]
fn a_lead_is_logged_out_when_the_last_line_of_a_large_transcript_says_so() {
    let root = world("out", "{\"error\": \"authentication_failed\"}");
    let status = run(&root, &["status", "app", "--json"]);
    let snapshot = run(&root, &["snapshot", "--json"]);
    let _ = fs::remove_dir_all(&root);
    let lead = status.get("lead").unwrap();
    assert_eq!(login(lead), Some(&Value::Bool(true)));
    assert_eq!(lead.get("alive"), Some(&Value::Bool(false)));
    let Some(Value::Arr(rows)) = snapshot.get("leads") else {
        panic!("no leads in {snapshot:?}")
    };
    assert_eq!(login(&rows[0]), None, "the lead row has no login field");
    assert_eq!(rows[0].get("alive"), Some(&Value::Bool(false)));
    let Some(Value::Arr(projects)) = snapshot.get("projects") else {
        panic!("no projects")
    };
    let inner = projects[0]
        .get("status")
        .and_then(|s| s.get("lead"))
        .unwrap();
    assert_eq!(login(inner), Some(&Value::Bool(true)));
}

#[test]
fn an_error_earlier_than_the_last_line_does_not_log_the_lead_out() {
    let root = world("in", "{\"type\": \"assistant\", \"text\": \"fine\"}");
    let status = run(&root, &["status", "app", "--json"]);
    let _ = fs::remove_dir_all(&root);
    let lead = status.get("lead").unwrap();
    assert_eq!(login(lead), Some(&Value::Bool(false)));
    assert_eq!(lead.get("alive"), Some(&Value::Bool(true)));
}

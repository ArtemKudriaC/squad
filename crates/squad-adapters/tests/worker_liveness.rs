use squad_adapters::{lease_hook_output, lease_hook_output_by, ClaudeCode, CommandLaunch};
use squad_core::json::{parse, Value};
use squad_core::ports::WorkerLiveness;
use std::fs;
use std::path::{Path, PathBuf};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-liveness-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(f: &Path, text: &str) {
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

struct PlainTextAdapter;

impl WorkerLiveness for PlainTextAdapter {
    fn lease_note(&self, card: &str, words: &str) -> String {
        format!("NOTE {card}: {words}")
    }
    fn transcript_since(&self, session: &str, _since: f64) -> bool {
        session == "s-live"
    }
    fn transcript_bytes(&self, _session: &str) -> u64 {
        7
    }
}

fn worker(session: &str) -> Value {
    parse(&format!(r#"{{"key": "k", "session": "{session}"}}"#)).unwrap()
}

#[test]
fn the_lease_hook_text_comes_from_the_liveness_adapter() {
    let cc = lease_hook_output_by(&ClaudeCode::from_env(), "p", "k", "use csv");
    assert_eq!(cc, lease_hook_output("p", "k", "use csv"));
    let v = parse(&cc).unwrap();
    let inner = v.get("hookSpecificOutput").unwrap();
    assert_eq!(
        inner.get("hookEventName").and_then(Value::as_str),
        Some("PostToolUse")
    );
    let said = inner
        .get("additionalContext")
        .and_then(Value::as_str)
        .unwrap();
    assert!(
        said.contains(".claude/squad/p/cards/k.md") && said.ends_with("\nuse csv"),
        "{said}"
    );
    assert_eq!(
        lease_hook_output_by(&PlainTextAdapter, "p", "k", "use csv"),
        "NOTE .claude/squad/p/cards/k.md: use csv"
    );
}

#[test]
fn claude_code_reads_the_session_and_subagent_transcripts() {
    let home = tmp("cc");
    let cc = ClaudeCode { home: home.clone() };
    assert!(!cc.transcript_since("s-1", 0.0));
    put(&home.join(".claude/projects/-w/s-1.jsonl"), "12345");
    put(&home.join(".claude/projects/-w/s-2/subagents/a.jsonl"), "x");
    assert!(cc.transcript_since("s-1", 0.0));
    assert!(cc.transcript_since("s-2", 0.0));
    assert!(!cc.transcript_since("s-1", 4_000_000_000.0));
    assert_eq!(cc.transcript_bytes("s-1"), 5);
    assert_eq!(cc.transcript_bytes("s-3"), 0);
}

#[test]
fn the_heartbeat_asks_the_liveness_port_it_is_given() {
    let root = tmp("beat");
    let launch = CommandLaunch {
        root: root.clone(),
        state: root.join(".claude/squad"),
    };
    let empty_home = ClaudeCode {
        home: root.join("no-home"),
    };
    assert!(launch.working_with(&PlainTextAdapter, &worker("s-live"), 0.0));
    assert!(!launch.working_with(&PlainTextAdapter, &worker("s-other"), 0.0));
    assert!(!launch.working_with(&empty_home, &worker("s-live"), 0.0));
}

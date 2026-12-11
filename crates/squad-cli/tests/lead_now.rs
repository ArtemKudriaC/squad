use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const NOW: &str = "2026-12-03T12:00:00Z";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-now-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::write(
        d.join(".claude/squad/p/SQUAD.md"),
        "# squad: p\n\nrepos: app\n",
    )
    .unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_MACHINE")
        .env("SQUAD_NOW", NOW)
        .env("LAUNCH_AGENTS_DIR", root.join("agents"))
        .output()
        .unwrap()
}

fn json(o: &Output) -> Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    parse(&String::from_utf8_lossy(&o.stdout)).unwrap()
}

fn file(root: &Path) -> PathBuf {
    root.join(".claude/squad/p/now.json")
}

fn lead_now(root: &Path, all: bool) -> Value {
    let s = if all {
        json(&squad(root, &["status", "--json"]))
            .get("leads")
            .and_then(|l| match l {
                Value::Arr(a) => a.first().cloned(),
                _ => None,
            })
            .unwrap()
    } else {
        json(&squad(root, &["status", "p", "--json"]))
            .get("lead")
            .cloned()
            .unwrap()
    };
    s.get("now").cloned().unwrap_or(Value::Null)
}

#[test]
fn now_stores_one_trimmed_line_with_a_timestamp() {
    let root = tmp("store");
    let o = squad(&root, &["now", "p", "  reviewing\nthe  card\t w1 "]);
    let v = json(&o);
    assert_eq!(
        v.get("text").and_then(Value::as_str),
        Some("reviewing the card w1")
    );
    assert_eq!(v.get("at").and_then(Value::as_str), Some(NOW));
    assert_eq!(
        json(&Output {
            stdout: fs::read(file(&root)).unwrap(),
            ..o
        }),
        v
    );
}

#[test]
fn now_cuts_a_long_line_at_200_characters() {
    let root = tmp("cap");
    let v = json(&squad(&root, &["now", "p", &"é".repeat(500)]));
    assert_eq!(
        v.get("text")
            .and_then(Value::as_str)
            .unwrap()
            .chars()
            .count(),
        200
    );
}

#[test]
fn only_clear_clears_the_line_and_no_text_shows_it() {
    let root = tmp("clear");
    assert_eq!(json(&squad(&root, &["now", "p"])), Value::Null);
    squad(&root, &["now", "p", "busy"]);
    assert!(file(&root).exists());
    for args in [vec!["now", "p"], vec!["now", "p", "  "]] {
        let v = json(&squad(&root, &args));
        assert_eq!(v.get("text").and_then(Value::as_str), Some("busy"));
        assert!(v.get("at").is_some());
        assert!(file(&root).exists(), "{args:?} changed nothing");
    }
    let o = squad(&root, &["now", "p", "--clear", "x"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(file(&root).exists());
    assert_eq!(json(&squad(&root, &["now", "p", "--clear"])), Value::Null);
    assert!(!file(&root).exists());
    assert_eq!(json(&squad(&root, &["now", "p"])), Value::Null);
}

#[test]
fn an_unknown_project_or_no_project_is_refused() {
    let root = tmp("bad");
    assert_eq!(squad(&root, &["now", "nope", "x"]).status.code(), Some(1));
    assert_eq!(squad(&root, &["now"]).status.code(), Some(2));
}

#[test]
fn status_json_returns_the_line_per_lead_and_omits_it_when_none() {
    let root = tmp("status");
    fs::write(root.join(".claude/squad/p/lead.id"), "abc12345\n").unwrap();
    for all in [false, true] {
        assert_eq!(lead_now(&root, all), Value::Null);
    }
    squad(&root, &["now", "p", "waiting for CI"]);
    for all in [false, true] {
        let n = lead_now(&root, all);
        assert_eq!(
            n.get("text").and_then(Value::as_str),
            Some("waiting for CI")
        );
        assert_eq!(n.get("at").and_then(Value::as_str), Some(NOW));
    }
}

#[test]
fn status_of_a_project_without_a_lead_has_no_line() {
    let root = tmp("nolead");
    squad(&root, &["now", "p", "stale"]);
    let st = json(&squad(&root, &["status", "p", "--json"]));
    assert_eq!(st.get("lead"), Some(&Value::Null));
}

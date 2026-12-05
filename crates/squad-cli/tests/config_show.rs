use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-show-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_LOAD_MAX")
        .env_remove("SQUAD_LEASE_SEC")
        .env_remove("SQUAD_HEARTBEAT_MAX_SEC")
        .env_remove("SQUAD_WATCH_SEC")
        .env_remove("SQUAD_LIMIT_SEC")
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn spec_file(root: &Path) -> PathBuf {
    root.join(".claude/squad/p/squad.yaml")
}

fn snapshot(root: &Path) -> PathBuf {
    root.join(".claude/squad/p/applied/squad.yaml")
}

fn write_spec(root: &Path, body: &str) {
    let head = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n";
    fs::write(spec_file(root), format!("{head}{body}")).unwrap();
}

fn shown(root: &Path) -> Value {
    let o = squad(root, &["show", "p", "--json"]);
    assert_eq!(err(&o), "");
    assert!(o.status.success());
    let text = out(&o);
    assert_eq!(
        text.matches('\n').count(),
        1,
        "one JSON object on one line: {text}"
    );
    parse(&text).unwrap()
}

const DEFAULTS: &str = r#"{"worker": {"command": [], "resume": ["--resume", "{session}"]}, "watch": {"passSeconds": 300, "quietAskSeconds": 900, "quietStopSeconds": 1800, "sleepMinSeconds": 60, "passCommand": []}}"#;

#[test]
fn a_project_with_no_applied_file_shows_every_default() {
    let root = tmp("defaults");
    assert_eq!(shown(&root), parse(DEFAULTS).unwrap());
}

#[test]
fn show_reads_the_applied_file_not_the_unapplied_spec() {
    let root = tmp("unapplied");
    write_spec(&root, "  worker:\n    command: [claude, -p]\n");
    assert_eq!(shown(&root), parse(DEFAULTS).unwrap());
}

#[test]
fn an_applied_file_shows_worker_and_watch() {
    let root = tmp("applied");
    write_spec(
        &root,
        "  worker:\n    command: [claude, -p]\n  watch:\n    passSeconds: 120\n    passCommand: [bin/pass]\n",
    );
    let o = squad(&root, &["apply", "p"]);
    assert!(o.status.success(), "{}", err(&o));
    let want = r#"{"worker": {"command": ["claude", "-p"], "resume": ["--resume", "{session}"]},
      "watch": {"passSeconds": 120, "quietAskSeconds": 900, "quietStopSeconds": 1800, "sleepMinSeconds": 60, "passCommand": ["bin/pass"]}}"#;
    assert_eq!(shown(&root), parse(want).unwrap());
}

#[test]
fn show_takes_a_project_and_json() {
    let root = tmp("usage");
    for args in [
        &["show"][..],
        &["show", "p"],
        &["show", "p", "--yaml"],
        &["show", "../x", "--json"],
    ] {
        let o = squad(&root, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert_eq!(err(&o), "usage: squad show <project> --json\n");
        assert_eq!(out(&o), "");
    }
}

#[test]
fn the_docs_defaults_are_what_show_prints() {
    let doc = include_str!("../../../docs/config.md");
    let want = doc
        .split("```text\n")
        .find(|b| b.starts_with("{\"worker\""))
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let o = squad(&tmp("docs"), &["show", "p", "--json"]);
    assert_eq!(out(&o), want);
    assert_eq!(parse(want).unwrap(), parse(DEFAULTS).unwrap());
}

#[test]
fn a_snapshot_applied_before_the_refusal_still_reads_and_reapplies() {
    let root = tmp("legacy");
    fs::create_dir_all(snapshot(&root).parent().unwrap()).unwrap();
    let old = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  merge:\n    max_risk: low\n    hold: [bin/**]\n  verify:\n    web:\n      taste: personal\n  lead: x\n";
    fs::write(snapshot(&root), old).unwrap();
    write_spec(&root, "  lead: y\n");
    let o = squad(&root, &["show", "p", "--json"]);
    assert!(o.status.success(), "show: {}", err(&o));
    assert!(parse(&out(&o)).unwrap().get("merge").is_none());
    let o = squad(&root, &["config", "p", "--json"]);
    assert!(o.status.success(), "config: {}", err(&o));
    let lead = parse(&out(&o)).unwrap().get("lead").unwrap().clone();
    let at = format!("{}:12", snapshot(&root).display());
    assert_eq!(lead.get("at").and_then(|v| v.as_str()), Some(at.as_str()));
    let o = squad(&root, &["plan", "p"]);
    assert_eq!(o.status.code(), Some(2), "plan: {}", err(&o));
    assert_eq!(out(&o), "lead x -> y\naffects no running worker\n");
    let o = squad(&root, &["apply", "p"]);
    assert!(o.status.success(), "apply: {}", err(&o));
    let o = squad(&root, &["plan", "p"]);
    assert_eq!(o.status.code(), Some(0), "plan after apply: {}", err(&o));
}

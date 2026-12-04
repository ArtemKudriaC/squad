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

const DEFAULTS: &str = r#"{"merge": {"low": "auto", "medium": "owner", "high": "owner", "ci": "none"}, "verify": {}, "worker": {"command": [], "resume": ["--resume", "{session}"]}, "watch": {"passSeconds": 300, "quietAskSeconds": 900, "quietStopSeconds": 1800, "sleepMinSeconds": 60, "passCommand": []}}"#;

#[test]
fn a_project_with_no_applied_file_shows_every_default() {
    let root = tmp("defaults");
    assert_eq!(shown(&root), parse(DEFAULTS).unwrap());
}

#[test]
fn show_reads_the_applied_file_not_the_unapplied_spec() {
    let root = tmp("unapplied");
    write_spec(&root, "  merge:\n    ci: required\n");
    assert_eq!(shown(&root), parse(DEFAULTS).unwrap());
}

#[test]
fn an_applied_file_shows_merge_verify_worker_and_watch() {
    let root = tmp("applied");
    write_spec(
        &root,
        "  merge:\n    low: owner\n    ci: required\n  verify:\n    web:\n      taste: \"off\"\n      ui_viewports: [mobile, desktop]\n      ui_test: tests\n    app:\n      ui_paths:\n      - src/ui\n      - src/screens\n      ui_invariants: [no-scroll]\n      fast_check: npm run lint\n      smoke: [bin/smoke, --quick]\n      writes: [db]\n      simulator: Bodr iPhone\n  worker:\n    command: [claude, -p]\n  watch:\n    passSeconds: 120\n    passCommand: [bin/pass]\n",
    );
    let o = squad(&root, &["apply", "p"]);
    assert!(o.status.success(), "{}", err(&o));
    let want = r#"{"merge": {"low": "owner", "medium": "owner", "high": "owner", "ci": "required"},
      "verify": {
        "web": {"taste": "off", "ui_viewports": ["mobile", "desktop"], "ui_test": "tests", "ui_paths": null, "ui_invariants": null, "fast_check": null, "smoke": null, "writes": null, "simulator": null},
        "app": {"taste": null, "ui_viewports": null, "ui_test": null, "ui_paths": ["src/ui", "src/screens"], "ui_invariants": ["no-scroll"], "fast_check": "npm run lint", "smoke": ["bin/smoke", "--quick"], "writes": ["db"], "simulator": "Bodr iPhone"}},
      "worker": {"command": ["claude", "-p"], "resume": ["--resume", "{session}"]},
      "watch": {"passSeconds": 120, "quietAskSeconds": 900, "quietStopSeconds": 1800, "sleepMinSeconds": 60, "passCommand": ["bin/pass"]}}"#;
    assert_eq!(shown(&root), parse(want).unwrap());
}

#[test]
fn merge_ci_applies_and_a_change_shows_in_plan() {
    let root = tmp("ci");
    write_spec(&root, "  merge:\n    ci: none\n");
    assert!(squad(&root, &["apply", "p"]).status.success());
    let v = shown(&root);
    assert_eq!(v.get("merge").unwrap().get("ci"), Some(&Value::str("none")));

    write_spec(
        &root,
        "  merge:\n    ci: required\n  verify:\n    web:\n      taste: personal\n",
    );
    let o = squad(&root, &["plan", "p"]);
    assert_eq!(err(&o), "");
    let plan = out(&o);
    assert!(plan.contains("merge.ci (none) -> required\n"), "{plan}");
    assert!(
        plan.contains("verify.web.taste (none) -> personal\n"),
        "{plan}"
    );
    assert!(squad(&root, &["apply", "p"]).status.success());
    let v = shown(&root);
    assert_eq!(
        v.get("merge").unwrap().get("ci"),
        Some(&Value::str("required"))
    );
}

fn refused(root: &Path, args: &[&str], line: &str) {
    let o = squad(root, args);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert_eq!(err(&o), format!("{}:{line}\n", spec_file(root).display()));
    assert_eq!(out(&o), "");
}

#[test]
fn a_bad_merge_or_verify_value_is_refused_with_its_line() {
    let root = tmp("bad");
    for (body, line) in [
        (
            "  merge:\n    ci: maybe\n",
            "7: spec.merge.ci is maybe, not required or none",
        ),
        (
            "  merge:\n    ci: [required]\n",
            "7: spec.merge.ci must be a single value",
        ),
        (
            "  verify:\n    web:\n      colour: red\n",
            "8: unknown key spec.verify.web.colour",
        ),
        (
            "  verify:\n    web: personal\n",
            "7: spec.verify.web must be a mapping",
        ),
        (
            "  verify:\n    web:\n      taste:\n        name: x\n",
            "8: spec.verify.web.taste must be a string or a list of strings",
        ),
        ("  verify: [web]\n", "6: spec.verify must be a mapping"),
        (
            "  verify:\n    web:\n      taste: a\n      taste: b\n",
            "9: taste is set twice",
        ),
        (
            "  verify:\n    web:\n      taste: a\n    web:\n      ui_test: b\n",
            "9: web is set twice",
        ),
    ] {
        write_spec(&root, body);
        refused(&root, &["validate", "p"], line);
        refused(&root, &["apply", "p"], line);
    }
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
        .find(|b| b.starts_with("{\"merge\""))
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let o = squad(&tmp("docs"), &["show", "p", "--json"]);
    assert_eq!(out(&o), want);
    assert_eq!(parse(want).unwrap(), parse(DEFAULTS).unwrap());
}

use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-maxrisk-{}-{name}", std::process::id()));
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
        .env_remove("SQUAD_KEY")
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

fn merge(root: &Path) -> Value {
    let o = squad(root, &["show", "p", "--json"]);
    assert_eq!(err(&o), "");
    assert!(o.status.success());
    parse(&out(&o)).unwrap().get("merge").unwrap().clone()
}

fn applied(root: &Path) {
    let o = squad(root, &["apply", "p"]);
    assert!(o.status.success(), "{}", err(&o));
}

fn refused(root: &Path, args: &[&str], line: &str) {
    let o = squad(root, args);
    assert_eq!(o.status.code(), Some(1), "{args:?}: {}", err(&o));
    assert_eq!(err(&o), format!("{}:{line}\n", spec_file(root).display()));
    assert_eq!(out(&o), "");
}

const NOTHING: &str = r#"{"max_risk": "none", "hold": [], "ci": "none"}"#;

#[test]
fn merge_takes_max_risk_hold_and_ci_and_show_prints_them() {
    let root = tmp("accepts");
    for risk in ["none", "low", "medium", "high"] {
        write_spec(
            &root,
            &format!(
                "  merge:\n    max_risk: {risk}\n    hold: [docs/**, bin/*]\n    ci: required\n"
            ),
        );
        applied(&root);
        let want =
            format!(r#"{{"max_risk": "{risk}", "hold": ["docs/**", "bin/*"], "ci": "required"}}"#);
        assert_eq!(merge(&root), parse(&want).unwrap(), "{risk}");
    }
    write_spec(
        &root,
        "  merge:\n    max_risk: low\n    hold:\n    - src/auth/**\n    ci: none\n",
    );
    applied(&root);
    let want = r#"{"max_risk": "low", "hold": ["src/auth/**"], "ci": "none"}"#;
    assert_eq!(merge(&root), parse(want).unwrap());
}

#[test]
fn a_project_that_says_nothing_merges_nothing_by_itself() {
    let root = tmp("closed");
    assert_eq!(merge(&root), parse(NOTHING).unwrap(), "no squad.yaml");
    applied(&root);
    assert_eq!(merge(&root), parse(NOTHING).unwrap(), "applied minimal");
    write_spec(&root, "  lead: lead-1\n");
    applied(&root);
    assert_eq!(merge(&root), parse(NOTHING).unwrap(), "no spec.merge");
    write_spec(&root, "  merge:\n");
    applied(&root);
    assert_eq!(merge(&root), parse(NOTHING).unwrap(), "empty spec.merge");
    write_spec(&root, "  merge:\n    hold: [docs/**]\n");
    applied(&root);
    let want = r#"{"max_risk": "none", "hold": ["docs/**"], "ci": "none"}"#;
    assert_eq!(merge(&root), parse(want).unwrap(), "hold only");
}

#[test]
fn old_per_risk_keys_other_keys_and_wrong_shapes_are_refused_with_their_line() {
    let root = tmp("refused");
    for (body, line) in [
        (
            "  merge:\n    low: auto\n",
            "7: spec.merge.low is the old per-risk form; set spec.merge.max_risk",
        ),
        (
            "  merge:\n    max_risk: low\n    medium: lead\n",
            "8: spec.merge.medium is the old per-risk form; set spec.merge.max_risk",
        ),
        (
            "  merge:\n    high: owner\n",
            "7: spec.merge.high is the old per-risk form; set spec.merge.max_risk",
        ),
        (
            "  merge:\n    colour: red\n",
            "7: unknown key spec.merge.colour",
        ),
        (
            "  merge:\n    max_risk: urgent\n",
            "7: spec.merge.max_risk is urgent, not none, low, medium or high",
        ),
        (
            "  merge:\n    max_risk: auto\n",
            "7: spec.merge.max_risk is auto, not none, low, medium or high",
        ),
        (
            "  merge:\n    max_risk: [low]\n",
            "7: spec.merge.max_risk must be a single value",
        ),
        (
            "  merge:\n    max_risk:\n      low: x\n",
            "7: spec.merge.max_risk must be a single value",
        ),
        (
            "  merge:\n    ci: [required]\n",
            "7: spec.merge.ci must be a single value",
        ),
        (
            "  merge:\n    ci:\n      a: b\n",
            "7: spec.merge.ci must be a single value",
        ),
        (
            "  merge:\n    hold: docs/**\n",
            "7: spec.merge.hold must be a list",
        ),
        (
            "  merge:\n    hold:\n      docs: x\n",
            "7: spec.merge.hold must be a list",
        ),
        (
            "  merge:\n    hold:\n    - a: b\n",
            "8: a list item must be a plain value",
        ),
        ("  merge: low\n", "6: spec.merge must be a mapping"),
    ] {
        write_spec(&root, body);
        refused(&root, &["validate", "p"], line);
        refused(&root, &["plan", "p"], line);
    }
}

#[test]
fn global_merge_policy_keys_are_refused_by_plan_with_their_line() {
    let root = tmp("global");
    for key in ["doors", "judge_paths", "hold_paths", "personal_owners"] {
        write_spec(&root, &format!("  {key}: [x]\n"));
        refused(&root, &["plan", "p"], &format!("6: unknown key spec.{key}"));
        write_spec(
            &root,
            &format!("  merge:\n    max_risk: low\n    {key}: [x]\n"),
        );
        refused(
            &root,
            &["plan", "p"],
            &format!("8: unknown key spec.merge.{key}"),
        );
    }
}

#[test]
fn config_lists_the_merge_values_with_their_source() {
    let root = tmp("config");
    let o = squad(&root, &["config", "p", "--json"]);
    assert_eq!(err(&o), "");
    let v = parse(&out(&o)).unwrap();
    for (key, want) in [
        ("merge.max_risk", Value::str("none")),
        ("merge.hold", Value::Arr(vec![])),
        ("merge.ci", Value::str("none")),
    ] {
        let row = v.get(key).unwrap_or_else(|| panic!("{key} missing"));
        assert_eq!(row.get("value"), Some(&want), "{key}");
        assert_eq!(row.get("source"), Some(&Value::str("default")), "{key}");
    }
    for old in ["merge.low", "merge.medium", "merge.high"] {
        assert!(v.get(old).is_none(), "{old} still listed");
    }

    write_spec(
        &root,
        "  merge:\n    max_risk: medium\n    hold: [docs/**]\n    ci: required\n",
    );
    applied(&root);
    let o = squad(&root, &["config", "p", "--json"]);
    assert_eq!(err(&o), "");
    let v = parse(&out(&o)).unwrap();
    let snap = root.join(".claude/squad/p/applied/squad.yaml");
    for (key, want, n) in [
        ("merge.max_risk", Value::str("medium"), 7),
        ("merge.hold", Value::Arr(vec![Value::str("docs/**")]), 8),
        ("merge.ci", Value::str("required"), 9),
    ] {
        let row = v.get(key).unwrap();
        assert_eq!(row.get("value"), Some(&want), "{key}");
        assert_eq!(row.get("source"), Some(&Value::str("applied")), "{key}");
        let at = format!("{}:{n}", snap.display());
        assert_eq!(row.get("at"), Some(&Value::str(&at)), "{key}");
    }
}

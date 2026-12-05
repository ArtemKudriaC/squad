use squad_core::json::parse;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-norepo-{}-{name}", std::process::id()));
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

fn snapshot(root: &Path) -> PathBuf {
    root.join(".claude/squad/p/applied/squad.yaml")
}

fn write_spec(root: &Path, body: &str) {
    let head = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n";
    fs::write(spec_file(root), format!("{head}{body}")).unwrap();
}

fn refused(root: &Path, args: &[&str], line: &str) {
    let o = squad(root, args);
    assert_eq!(o.status.code(), Some(1), "{args:?}: {}", err(&o));
    assert_eq!(err(&o), format!("{}:{line}\n", spec_file(root).display()));
    assert_eq!(out(&o), "");
}

#[test]
fn validate_plan_and_apply_refuse_merge_and_verify_with_their_line() {
    for (key, body, line) in [
        (
            "merge",
            "  workers:\n    max: 2\n  merge:\n    max_risk: low\n",
            8,
        ),
        ("merge", "  merge:\n", 6),
        ("merge", "  merge: low\n", 6),
        ("verify", "  verify:\n    web:\n      taste: \"off\"\n", 6),
        ("verify", "  lead: l\n  verify: [web]\n", 7),
    ] {
        let root = tmp(&format!("{key}-{line}"));
        write_spec(&root, body);
        let want = format!(
            "{line}: spec.{key}: per-repo {key} rules live in the repo's settings.yaml, not in squad.yaml"
        );
        for cmd in ["validate", "plan", "apply"] {
            refused(&root, &[cmd, "p"], &want);
        }
        assert!(!snapshot(&root).exists(), "{key}: apply wrote a snapshot");
    }
}

#[test]
fn show_and_config_print_no_merge_or_verify() {
    let root = tmp("show");
    write_spec(&root, "  workers:\n    max: 2\n");
    for (cmd, code) in [("validate", 0), ("plan", 2), ("apply", 0), ("plan", 0)] {
        let o = squad(&root, &[cmd, "p"]);
        assert_eq!(o.status.code(), Some(code), "{cmd}: {}", err(&o));
    }
    assert!(snapshot(&root).exists());
    let o = squad(&root, &["show", "p", "--json"]);
    assert!(o.status.success(), "{}", err(&o));
    let v = parse(&out(&o)).unwrap();
    assert!(v.get("merge").is_none(), "show prints merge");
    assert!(v.get("verify").is_none(), "show prints verify");
    assert!(v.get("worker").is_some() && v.get("watch").is_some());
    for args in [&["config", "p", "--json"][..], &["config", "p"][..]] {
        let o = squad(&root, args);
        assert!(o.status.success(), "{}", err(&o));
        let text = out(&o);
        assert!(!text.contains("merge."), "{args:?} lists merge: {text}");
        assert!(!text.contains("verify."), "{args:?} lists verify: {text}");
    }
}

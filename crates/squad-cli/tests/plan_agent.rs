use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-plan-agent-{}-{name}", std::process::id()));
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
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn spec(root: &Path, body: &str) {
    let head = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n";
    fs::write(
        root.join(".claude/squad/p/squad.yaml"),
        format!("{head}{body}"),
    )
    .unwrap();
}

fn snapshot(root: &Path) -> String {
    fs::read_to_string(root.join(".claude/squad/p/applied/squad.yaml")).unwrap()
}

#[test]
fn plan_and_apply_see_every_spec_agent_key() {
    let root = tmp("agent");
    spec(&root, "  repos: [p]\n");
    assert!(squad(&root, &["apply", "p"]).status.success());
    assert_eq!(out(&squad(&root, &["plan", "p"])), "no change\n");

    let edited = "  repos: [p]\n  agent:\n    settings: .claude/worker.json\n    testFirst: true\n    permissionMode: plan\n    timeoutMinutes: 30\n    dropEnv: [A_KEY]\n";
    spec(&root, edited);
    let plan = out(&squad(&root, &["plan", "p"]));
    for line in [
        "agent.settings (none) -> .claude/worker.json\n",
        "agent.testFirst (none) -> true\n",
        "agent.permissionMode (none) -> plan\n",
        "agent.timeoutMinutes (none) -> 30\n",
        "agent.dropEnv (none) -> [A_KEY]\n",
        "affects no running worker\n",
    ] {
        assert!(plan.contains(line), "{plan}");
    }
    assert!(!snapshot(&root).contains("testFirst"));

    let applied = out(&squad(&root, &["apply", "p"]));
    assert!(
        applied.contains("agent.testFirst (none) -> true"),
        "{applied}"
    );
    assert!(snapshot(&root).contains("settings: .claude/worker.json"));
    assert!(snapshot(&root).contains("testFirst: true"));
    assert_eq!(out(&squad(&root, &["plan", "p"])), "no change\n");

    spec(&root, "  repos: [p]\n  agent:\n    settings: other.json\n");
    let plan = out(&squad(&root, &["plan", "p"]));
    assert!(
        plan.contains("agent.settings .claude/worker.json -> other.json\n"),
        "{plan}"
    );
    assert!(plan.contains("agent.testFirst true -> (none)\n"), "{plan}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plan_and_apply_see_worker_jail_hide_and_records() {
    let root = tmp("jail");
    spec(&root, "  repos: [p]\n");
    assert!(squad(&root, &["apply", "p"]).status.success());
    spec(
        &root,
        "  repos: [p]\n  records: [\"notes/**\"]\n  worker:\n    jail: off\n    hide: [eval/*.tar.gz]\n",
    );
    let plan = out(&squad(&root, &["plan", "p"]));
    for line in [
        "worker.jail (none) -> off\n",
        "worker.hide (none) -> [eval/*.tar.gz]\n",
        "records (none) -> [notes/**]\n",
    ] {
        assert!(plan.contains(line), "{plan}");
    }
    assert!(squad(&root, &["apply", "p"]).status.success());
    assert!(snapshot(&root).contains("jail: off"));
    assert_eq!(out(&squad(&root, &["plan", "p"])), "no change\n");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn show_lists_the_env_names_and_validate_names_the_bad_line() {
    let root = tmp("env");
    let body = "  repos: [p]\n  secrets:\n    GEMINI: [env:P_GEMINI_KEY, keychain:squad-p-gemini]\n  agent:\n    env:\n      GEMINI_API_KEY: GEMINI\n";
    spec(&root, body);
    let plan = out(&squad(&root, &["plan", "p"]));
    assert!(
        plan.contains("agent.env.GEMINI_API_KEY (none) -> GEMINI\n"),
        "{plan}"
    );
    assert!(squad(&root, &["apply", "p"]).status.success());
    let shown = out(&squad(&root, &["show", "p", "--json"]));
    let shown = squad_core::json::parse(&shown).unwrap();
    let env = shown.get("agent").and_then(|a| a.get("env")).unwrap();
    assert_eq!(
        env.get("GEMINI_API_KEY")
            .and_then(squad_core::json::Value::as_str),
        Some("GEMINI")
    );
    assert!(!squad_core::json::dumps(&shown, None).contains("P_GEMINI_KEY"));

    spec(
        &root,
        &body.replace("GEMINI_API_KEY: GEMINI", "GEMINI_API_KEY: OTHER"),
    );
    let o = squad(&root, &["validate", "p"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains(
            "squad.yaml:11: spec.agent.env.GEMINI_API_KEY is OTHER, not a name in spec.secrets"
        ),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let _ = fs::remove_dir_all(&root);
}

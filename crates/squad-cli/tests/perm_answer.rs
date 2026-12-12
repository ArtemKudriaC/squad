use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const AGENT_ENV: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
];

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-perm-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/a")).unwrap();
    let ask = |id: &str, kind: &str| {
        format!(
            "{{\"id\":\"{id}\",\"ts\":\"2026-12-12T09:00:00Z\",\"project\":\"a\",\"card\":\"c\",\"session\":\"\",\"question\":\"Allow: Bash(ls:*) in a\",\"options\":[\"Allow once\",\"Always for this project\",\"No\"],\"default\":\"No\",\"link\":\"\"{kind},\"status\":\"open\"}}\n"
        )
    };
    let feed = ask("q1", ",\"kind\":\"permission\"") + &ask("q2", "");
    fs::write(d.join(".claude/squad/needs-you.jsonl"), feed).unwrap();
    d
}

fn squad(root: &Path, agent: bool, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args).env("SQUAD_ROOT", root);
    for k in AGENT_ENV {
        c.env_remove(k);
    }
    if agent {
        c.env("CLAUDECODE", "1");
    }
    c.output().unwrap()
}

#[test]
fn an_agent_may_not_answer_a_permission_ask_but_may_answer_any_other() {
    let root = tmp("agent");
    let o = squad(&root, true, &["answer", "q1", "Allow once"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr).trim(),
        "squad: answer: only the owner answers a permission ask; an agent may not"
    );
    let still = squad(&root, false, &["needs-you"]);
    assert!(String::from_utf8_lossy(&still.stdout).contains("q1"));
    assert!(squad(&root, true, &["answer", "q2", "yes"])
        .status
        .success());
    let engine = squad_core::Engine {
        store: squad_adapters::FileStore::new(root.join(".claude/squad")),
        clock: squad_adapters::SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    assert!(engine.answer_as("q1", "Allow once", "cli", false).is_ok());
    assert!(engine.answer_as("q1", "again", "cli", true).is_err());
    let _ = fs::remove_dir_all(&root);
}

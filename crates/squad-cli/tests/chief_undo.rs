use squad_adapters::yaml::node;
use squad_adapters::{FileStore, SystemClock};
use squad_core::config::ChiefRule;
use squad_core::json::parse;
use squad_core::queue::Forge;
use squad_core::Engine;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct NoForge;

impl Forge for NoForge {
    fn mr_state(&self, _repo: &str, _url: &str) -> Option<String> {
        None
    }
    fn shipped_mr(&self, _task_id: &str) -> Option<String> {
        None
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-undo-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p/cards")).unwrap();
    fs::create_dir_all(d.join(".claude/squad/p/workers")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .output()
        .unwrap()
}

#[test]
fn squad_undo_reverses_a_logged_action_once_and_fails_with_one_line_otherwise() {
    let root = tmp("cli");
    let state = root.join(".claude/squad");
    let c3 = "---\ntitle: c3\nrepo: r\nafter: c0\n---\nDo c3.\n";
    fs::write(state.join("p/cards/c3.md"), c3).unwrap();
    fs::write(
        state.join("p/cards/c0.md"),
        "---\ntitle: c0\nrepo: r\n---\n",
    )
    .unwrap();
    fs::write(
        state.join("p/workers/c0.json"),
        r#"{"status": "cancelled"}"#,
    )
    .unwrap();
    let e = Engine {
        store: FileStore::new(&state),
        clock: SystemClock,
        yaml: node,
    };
    let rule = ChiefRule {
        id: "d1".into(),
        kind: "drop-after-cancelled".into(),
        project: "p".into(),
        card: "c3".into(),
        line: 1,
    };
    let item = parse(r#"{"id": "q1", "project": "p", "card": "c3"}"#).unwrap();
    assert_eq!(
        e.chief_act(&[rule], &item, &NoForge).unwrap(),
        Some("c1".into())
    );
    assert!(!fs::read_to_string(state.join("p/cards/c3.md"))
        .unwrap()
        .contains("after:"));

    let out = squad(&root, &["undo", "c1"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "undone c1: `after: c0` is back in p/cards/c3.md\n"
    );
    assert_eq!(fs::read_to_string(state.join("p/cards/c3.md")).unwrap(), c3);
    let log = fs::read_to_string(state.join("chief.jsonl")).unwrap();
    assert_eq!(log.lines().count(), 2, "{log}");

    let again = squad(&root, &["undo", "c1"]);
    assert_eq!(again.status.code(), Some(1));
    let err = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(
        err.starts_with("squad: undo: c1 is already undone ("),
        "{err}"
    );
    assert_eq!(err.lines().count(), 1, "{err}");

    let unknown = squad(&root, &["undo", "c9"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&unknown.stderr),
        "squad: undo: no chief action c9\n"
    );
    assert!(unknown.stdout.is_empty());
    assert_eq!(fs::read_to_string(state.join("chief.jsonl")).unwrap(), log);
    let _ = fs::remove_dir_all(&root);
}

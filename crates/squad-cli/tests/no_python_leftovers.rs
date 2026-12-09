use squad_core::json::parse;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const SQUAD_YAML: &str =
    "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [/usr/bin/true]\n  workers:\n    max: 5\n";

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn world(name: &str, machine_spec: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-no-py-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    let root = fs::canonicalize(d).unwrap();
    put(
        &root,
        "machine.yaml",
        &format!(
            "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n{machine_spec}"
        ),
    );
    put(&root, ".claude/squad/config.json", r#"{"max_workers": 1}"#);
    put(
        &root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(&root, ".claude/squad/p/squad.yaml", SQUAD_YAML);
    put(&root, ".claude/squad/p/applied/squad.yaml", SQUAD_YAML);
    put(
        &root,
        ".claude/squad/other/workers/busy.json",
        &format!(
            r#"{{"key": "busy", "repo": "x", "status": "running", "pid": {}, "started": "2026-12-05T12:00:00Z"}}"#,
            std::process::id()
        ),
    );
    for key in ["a", "b"] {
        put(
            &root,
            &format!(".claude/squad/p/cards/{key}.md"),
            &format!("---\ntitle: {key}\nrepo: app\n---\n{key}\n"),
        );
    }
    root
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_MACHINE", root.join("machine.yaml"))
        .env("SQUAD_NOW", "2026-12-05T13:00:00Z")
        .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
        .env("SQUAD_LOAD_MAX", "1000")
        .env("TZ", "UTC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_FORGE_COMMAND")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

#[test]
fn a_python_config_json_does_not_set_the_machine_cap_on_any_path() {
    let root = world("default", "  load:\n    max: 1000\n");
    let config = text(&squad(&root, &["config", "p"]));
    assert!(
        config.contains("machine.workers.max: 6  # default\n"),
        "{config}"
    );
    put(
        &root,
        ".claude/squad/p/queue.json",
        r#"[{"project": "p", "key": "b", "priority": 0, "queued_at": "2026-12-05T12:30:00Z"}]"#,
    );
    let tick = text(&squad(&root, &["tick", "p"]));
    assert!(tick.contains("started b"), "{tick}");
    let run = text(&squad(&root, &["run", "p", "a"]));
    assert!(run.contains("started a"), "{run}");
    let status = parse(&String::from_utf8_lossy(
        &squad(&root, &["status", "--json"]).stdout,
    ))
    .unwrap();
    assert_eq!(
        status.get("machine").and_then(|m| m.get("max")),
        Some(&parse("6").unwrap())
    );
}

#[test]
fn squad_run_and_status_take_the_machine_cap_from_machine_yaml() {
    let root = world("yaml", "  workers:\n    max: 1\n  load:\n    max: 1000\n");
    fs::remove_file(root.join(".claude/squad/config.json")).unwrap();
    let run = text(&squad(&root, &["run", "p", "a"]));
    assert!(run.contains("waiting a"), "{run}");
    assert!(!run.contains("started a"), "{run}");
    let status = parse(&String::from_utf8_lossy(
        &squad(&root, &["status", "--json"]).stdout,
    ))
    .unwrap();
    assert_eq!(
        status.get("machine").and_then(|m| m.get("max")),
        Some(&parse("1").unwrap())
    );
}

#[test]
fn thread_and_config_max_workers_are_gone() {
    let root = world("gone", "  load:\n    max: 1000\n");
    let thread = squad(&root, &["thread", "p", "t"]);
    assert_eq!(thread.status.code(), Some(2), "{}", text(&thread));
    assert!(
        !text(&thread).contains("not supported"),
        "{}",
        text(&thread)
    );
    let config = squad(&root, &["config", "--max-workers", "4"]);
    assert!(
        !text(&config).contains("not supported"),
        "{}",
        text(&config)
    );
}

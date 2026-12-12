use squad_core::json::{parse, Value};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn squad(root: &PathBuf, args: &[&str], stdin: &str) -> Output {
    let child = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env_remove("SQUAD_LEASE_SEC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    feed(child, stdin)
}

fn feed(mut child: Child, stdin: &str) -> Output {
    let w = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    if let Err(e) = w {
        assert_eq!(
            e.kind(),
            ErrorKind::BrokenPipe,
            "stdin write failed; only a closed pipe (the child read all it needed) is fine: {e}"
        );
    }
    child.wait_with_output().unwrap()
}

fn recorded_case(name: &str) -> Value {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/py/lease.json");
    let doc = parse(&fs::read_to_string(p).unwrap()).unwrap();
    let Some(Value::Arr(cases)) = doc.get("cases") else {
        panic!()
    };
    cases
        .iter()
        .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
        .unwrap()
        .clone()
}

fn field(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap().to_string()
}

#[test]
fn squad_lease_prints_the_recorded_hook_output_and_consumes_the_news() {
    let case = recorded_case("post-news");
    let root = tmp("news");
    let state = root.join(".claude/squad/p1");
    fs::create_dir_all(state.join("news")).unwrap();
    fs::write(state.join("news/k3.md"), field(&case, "news")).unwrap();
    let out = squad(&root, &["lease", "p1", "k3"], &field(&case, "payload"));
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        field(&case, "stdout")
    );
    assert_eq!(out.stderr, b"");
    assert!(!state.join("news/k3.md").exists());
    let lease = parse(&fs::read_to_string(state.join("leases/k3.json")).unwrap()).unwrap();
    let (until, at) = (field(&lease, "until"), field(&lease, "at"));
    assert!(until > at, "{until} after {at}");
    assert_eq!(at.len(), "2025-12-03T18:52:47Z".len());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn squad_lease_is_silent_without_news_or_for_a_bad_key() {
    let root = tmp("quiet");
    fs::create_dir_all(root.join(".claude/squad/p1")).unwrap();
    for (key, payload) in [
        ("k1", "{\"hook_event_name\": \"PreToolUse\"}"),
        ("K_5", ""),
        ("k2", "x"),
    ] {
        let out = squad(&root, &["lease", "p1", key], payload);
        assert!(out.status.success(), "{key}");
        assert_eq!(
            (out.stdout.as_slice(), out.stderr.as_slice()),
            (&b""[..], &b""[..]),
            "{key}"
        );
    }
    assert!(root.join(".claude/squad/p1/leases/k1.json").is_file());
    assert!(!root.join(".claude/squad/p1/leases/K_5.json").exists());
    let out = squad(&root, &["lease", "nope", "k1"], "");
    assert!(out.status.success());
    assert!(!root.join(".claude/squad/nope").exists());
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn squad_lease_without_a_project_prints_its_usage() {
    let root = tmp("usage");
    for args in [&["lease"][..], &["lease", "Bad_Project"][..]] {
        let out = squad(&root, args, "");
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(
            String::from_utf8(out.stderr).unwrap(),
            "usage: bin/squad lease <project> ...\n"
        );
    }
    let out = squad(&root, &["nonsense"], "");
    assert_eq!(out.status.code(), Some(2));
    fs::remove_dir_all(&root).unwrap();
}

fn isolated(name: &str) -> PathBuf {
    let base = PathBuf::from("/tmp").canonicalize().unwrap();
    let d = base.join(format!("squad-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("bin")).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_squad"), d.join("bin/squad")).unwrap();
    assert!(d.ancestors().all(|a| !a.join(".claude/squad").exists()));
    d
}

fn squad_in(root: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(root.join("bin/squad"))
        .args(args)
        .current_dir(cwd)
        .env_remove("SQUAD_ROOT")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

#[test]
fn without_squad_root_the_state_dir_is_found_above_the_cwd_or_the_run_fails_loudly() {
    let root = isolated("walk");
    let deep = root.join("repo/sub/dir");
    fs::create_dir_all(&deep).unwrap();
    let out = squad_in(&root, &deep, &["lease", "p1", "k1"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8(out.stderr)
        .unwrap()
        .contains("set SQUAD_ROOT"));
    fs::create_dir_all(root.join("repo/.claude/squad/p1")).unwrap();
    let out = squad_in(&root, &deep, &["lease", "p1", "k1"]);
    assert!(out.status.success());
    assert!(root.join("repo/.claude/squad/p1/leases/k1.json").is_file());
    fs::remove_dir_all(&root).unwrap();
}

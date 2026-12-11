use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-qmove-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p/cards")).unwrap();
    fs::create_dir_all(d.join(".claude/squad/p/applied")).unwrap();
    let cmd = d.join("worker");
    fs::write(&cmd, "#!/bin/sh\ntrue\n").unwrap();
    fs::set_permissions(&cmd, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    fs::write(
        d.join(".claude/squad/p/applied/squad.yaml"),
        format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{}\"]\n",
            cmd.display()
        ),
    )
    .unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env("SQUAD_NOW", "2026-12-03T12:00:00Z")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_FORGE_COMMAND")
        .output()
        .unwrap()
}

/// Cards in queue.json order; every card touches the same files, so a tick starts only the first.
fn queued(root: &Path, cards: &[(&str, i64)]) {
    let s = root.join(".claude/squad/p");
    let mut rows = Vec::new();
    for (key, prio) in cards {
        fs::write(
            s.join(format!("cards/{key}.md")),
            format!("---\ntitle: {key}\nrepo: r\ntouches: src/**\npriority: {prio}\n---\nbody\n"),
        )
        .unwrap();
        rows.push(format!(
            r#"{{"project": "p", "key": "{key}", "priority": {prio}, "queued_at": "2026-12-03T00:00:00Z", "blocker": {{"kind": "new", "text": ""}}}}"#
        ));
    }
    fs::write(s.join("queue.json"), format!("[{}]", rows.join(","))).unwrap();
}

fn keys(o: &Output) -> Vec<String> {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let v = parse(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let Some(Value::Arr(items)) = v.get("items") else {
        panic!("no items")
    };
    items
        .iter()
        .map(|i| i.get("key").and_then(Value::as_str).unwrap().to_string())
        .collect()
}

fn refused(root: &Path, args: &[&str], code: i32, why: &str) {
    let before = fs::read(root.join(".claude/squad/p/queue.json")).unwrap();
    let o = squad(root, args);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(o.status.code(), Some(code), "{args:?}: {err}");
    assert!(err.contains(why), "{args:?}: {err}");
    assert_eq!(
        fs::read(root.join(".claude/squad/p/queue.json")).unwrap(),
        before
    );
}

#[test]
fn top_before_and_after_reorder_and_print_the_new_order() {
    let root = tmp("order");
    queued(&root, &[("a", 0), ("b", 0), ("c", 0), ("d", 0)]);
    let o = squad(&root, &["queue", "move", "p", "c", "--top", "--json"]);
    assert_eq!(keys(&o), ["c", "a", "b", "d"]);
    let o = squad(
        &root,
        &["queue", "move", "p", "c", "--after", "b", "--json"],
    );
    assert_eq!(keys(&o), ["a", "b", "c", "d"]);
    let o = squad(
        &root,
        &["queue", "move", "p", "d", "--before", "b", "--json"],
    );
    assert_eq!(keys(&o), ["a", "d", "b", "c"]);
    let v = parse(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(v.get("project").and_then(Value::as_str), Some("p"));
    let first = match v.get("items") {
        Some(Value::Arr(a)) => a[0].clone(),
        _ => panic!(),
    };
    assert_eq!(first.get("position").and_then(Value::as_f64), Some(1.0));
    assert_eq!(
        first
            .get("blocker")
            .and_then(|b| b.get("kind"))
            .and_then(Value::as_str),
        Some("new")
    );
    let t = squad(&root, &["queue", "move", "p", "a", "--top"]);
    assert_eq!(String::from_utf8_lossy(&t.stdout), "moved a to 1 of 4\n");
}

#[test]
fn the_order_set_by_a_move_is_the_order_the_tick_dispatches() {
    let root = tmp("tick");
    // b has the higher priority, so without a move the tick starts b.
    queued(&root, &[("a", 0), ("b", 5)]);
    squad(&root, &["queue", "move", "p", "a", "--top"]);
    let o = squad(&root, &["tick", "p"]);
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(text.starts_with("started a\n"), "{text}");
    assert!(text.contains("waiting b: touches:"), "{text}");
    let file = fs::read_to_string(root.join(".claude/squad/p/queue.json")).unwrap();
    assert!(file.contains("\"rank\""), "{file}");
}

#[test]
fn a_card_never_moved_still_starts_by_priority() {
    let root = tmp("plain");
    queued(&root, &[("a", 0), ("b", 5)]);
    let text = String::from_utf8_lossy(&squad(&root, &["tick", "p"]).stdout).into_owned();
    assert!(text.starts_with("started b\n"), "{text}");
}

#[test]
fn a_bad_move_is_refused_and_leaves_the_queue_alone() {
    let root = tmp("refuse");
    queued(&root, &[("a", 0), ("b", 0)]);
    refused(
        &root,
        &["queue", "move", "nope", "a", "--top"],
        1,
        "unknown project nope",
    );
    refused(
        &root,
        &["queue", "move", "p", "zz", "--top"],
        1,
        "zz is not in p's queue",
    );
    refused(
        &root,
        &["queue", "move", "p", "a", "--before", "zz"],
        1,
        "zz is not in p's queue",
    );
    refused(
        &root,
        &["queue", "move", "p", "a", "--before", "a"],
        1,
        "next to itself",
    );
    refused(
        &root,
        &["queue", "move", "p", "a", "--after", "a"],
        1,
        "next to itself",
    );
    refused(
        &root,
        &["queue", "move", "p", "a", "--top", "--after", "b"],
        2,
        "usage: squad queue move",
    );
    refused(
        &root,
        &["queue", "move", "p", "a", "--before", "b", "--after", "b"],
        2,
        "usage: squad queue move",
    );
    refused(
        &root,
        &["queue", "move", "p", "a"],
        2,
        "usage: squad queue move",
    );
    refused(&root, &["queue", "move", "p"], 2, "usage: squad queue move");
}

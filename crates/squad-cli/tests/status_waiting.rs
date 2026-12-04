use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-wait-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad/p").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn card(root: &Path, key: &str, meta: &str) {
    put(
        root,
        &format!("cards/{key}.md"),
        &format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
    );
}

fn record(root: &Path, key: &str, status: &str) {
    put(
        root,
        &format!("workers/{key}.json"),
        &format!("{{\"key\": \"{key}\", \"repo\": \"r\", \"status\": \"{status}\"}}"),
    );
}

fn squad(root: &Path, args: &[&str]) -> Output {
    let o = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_FORGE_COMMAND")
        .output()
        .unwrap();
    assert!(o.status.success(), "{o:?}");
    o
}

fn text(root: &Path) -> String {
    String::from_utf8_lossy(&squad(root, &["status", "p"]).stdout).into_owned()
}

fn rows(root: &Path) -> Vec<Value> {
    let o = squad(root, &["status", "p", "--json"]);
    match parse(&String::from_utf8_lossy(&o.stdout))
        .unwrap()
        .get("workers")
    {
        Some(Value::Arr(a)) => a.clone(),
        other => panic!("no workers list: {other:?}"),
    }
}

fn field<'a>(r: &'a Value, k: &str) -> &'a str {
    r.get(k).and_then(Value::as_str).unwrap_or("")
}

#[test]
fn a_card_waiting_on_an_unmerged_after_card_shows_as_waiting() {
    let root = tmp("open");
    card(&root, "base", "");
    record(&root, "base", "running");
    card(&root, "next", "after: base\n");

    assert_eq!(
        text(&root),
        "lead: none\nbase: running\nnext: waiting after base\n"
    );
    let all = rows(&root);
    let r = &all[1];
    assert_eq!(field(r, "key"), "next");
    assert_eq!(field(r, "status"), "waiting");
    assert_eq!(field(r, "reason"), "after base");
    assert!(!root.join(".claude/squad/p/workers/next.json").exists());
}

#[test]
fn an_after_card_with_no_worker_yet_still_counts_as_open() {
    let root = tmp("unstarted");
    card(&root, "a", "");
    card(&root, "b", "after: a\n");
    assert_eq!(
        text(&root),
        "lead: none\n\
         a: orphaned the card file has no worker record\n\
         b: waiting after a\n"
    );
}

#[test]
fn the_row_names_the_first_after_card_that_has_not_merged() {
    let root = tmp("several");
    card(&root, "old", "");
    record(&root, "old", "done");
    card(&root, "new", "");
    record(&root, "new", "queued");
    card(&root, "w", "after: old, new\n");
    assert!(
        text(&root).ends_with("\nw: waiting after new\n"),
        "{}",
        text(&root)
    );
}

#[test]
fn a_card_with_no_open_after_stays_orphaned() {
    let root = tmp("closed");
    card(&root, "old", "");
    record(&root, "old", "done");
    card(&root, "free", "after: old\n");
    card(&root, "stray", "");

    assert_eq!(
        text(&root),
        "lead: none\n\
         old: done\n\
         free: orphaned the card file has no worker record\n\
         stray: orphaned the card file has no worker record\n"
    );
    let all = rows(&root);
    assert_eq!(field(&all[1], "status"), "orphaned");
    assert_eq!(field(&all[2], "status"), "orphaned");
    assert_eq!(
        field(&all[2], "reason"),
        "the card file has no worker record"
    );
}

#[test]
fn recorded_rows_and_their_order_do_not_change() {
    let root = tmp("order");
    card(&root, "z", "after: y\n");
    record(&root, "z", "queued");
    card(&root, "y", "");
    record(&root, "y", "running");
    card(&root, "m", "after: y\n");
    card(&root, "a", "");

    let got = text(&root);
    assert_eq!(
        got,
        "lead: none\n\
         y: running\n\
         z: queued\n\
         a: orphaned the card file has no worker record\n\
         m: waiting after y\n",
    );
    let keys: Vec<String> = rows(&root)
        .iter()
        .map(|r| field(r, "key").to_string())
        .collect();
    assert_eq!(keys, ["y", "z", "a", "m"]);
}

#[test]
fn a_card_after_a_dead_end_card_stays_orphaned() {
    let root = tmp("dead-end");
    card(&root, "gone", "");
    record(&root, "gone", "cancelled");
    card(&root, "open", "");
    record(&root, "open", "running");
    card(&root, "w", "after: open, gone\n");
    assert!(
        text(&root).ends_with("\nw: orphaned the card file has no worker record\n"),
        "{}",
        text(&root)
    );
}

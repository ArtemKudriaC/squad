use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-pyq-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad/p").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn squad(root: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_TICK_SEC")
        .env_remove("SQUAD_FORGE_COMMAND");
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn card(root: &Path, key: &str, meta: &str) {
    put(
        root,
        &format!("cards/{key}.md"),
        &format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
    );
}

fn record_as_bin_squad_writes_it(root: &Path, key: &str, hold: &str, queued_at: &str) {
    let path = root.join(format!(".claude/squad/p/cards/{key}.md"));
    put(
        root,
        &format!("workers/{key}.json"),
        &format!(
            "{{\n \"failures\": 0,\n \"key\": \"{key}\",\n \"repo\": \"r\",\n \"card\": \"{}\",\n \"status\": \"queued\",\n \"prior_status\": null,\n \"prior_reason\": null,\n \"hold\": \"{hold}\",\n \"reason\": \"held by python\",\n \"title\": \"{key}\",\n \"queued_at\": \"{queued_at}\"\n}}",
            path.display()
        ),
    );
}

fn rows(root: &Path) -> Vec<Value> {
    let o = squad(root, &["status", "p", "--json"]);
    assert!(o.status.success(), "{o:?}");
    match parse(&out(&o)).unwrap().get("workers") {
        Some(Value::Arr(a)) => a.clone(),
        other => panic!("no workers list: {other:?}"),
    }
}

fn field<'a>(r: &'a Value, k: &str) -> &'a str {
    r.get(k).and_then(Value::as_str).unwrap_or("")
}

#[test]
fn tick_starts_a_card_queued_without_a_queue_file() {
    let root = tmp("start");
    card(&root, "k", "");
    record_as_bin_squad_writes_it(&root, "k", "slots", "2026-12-03T12:35:41Z");
    put(
        &root,
        "applied/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"true\"]\n",
    );
    assert!(!root.join(".claude/squad/p/queue.json").exists());

    let o = squad(&root, &["tick", "p"]);
    assert!(o.status.success(), "{o:?}");
    assert_eq!(out(&o), "started k\n");
    let rec = fs::read_to_string(root.join(".claude/squad/p/workers/k.json")).unwrap();
    assert_eq!(field(&parse(&rec).unwrap(), "status"), "running", "{rec}");
}

#[test]
fn cards_queued_without_a_queue_file_start_in_priority_order_and_an_after_hold_still_waits() {
    let root = tmp("order");
    card(&root, "lo", "");
    card(&root, "hi", "priority: 5\n");
    card(&root, "held", "after: gone\n");
    card(&root, "gone", "");
    record_as_bin_squad_writes_it(&root, "lo", "slots", "2026-12-03T10:00:00Z");
    record_as_bin_squad_writes_it(&root, "hi", "slots", "2026-12-03T11:00:00Z");
    record_as_bin_squad_writes_it(&root, "held", "after", "2026-12-03T09:00:00Z");
    record_as_bin_squad_writes_it(&root, "gone", "slots", "2026-12-03T12:00:00Z");
    put(
        &root,
        "applied/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  workers:\n    max: 1\n  worker:\n    command: [\"true\"]\n",
    );

    let lines = out(&squad(&root, &["tick", "p"]));
    let got: Vec<&str> = lines
        .lines()
        .map(|l| l.split(':').next().unwrap())
        .collect();
    assert_eq!(
        got,
        ["started hi", "waiting held", "waiting lo", "waiting gone"],
        "{lines}"
    );
    assert!(
        lines.contains("waiting held: after: after gone, "),
        "{lines}"
    );
}

#[test]
fn a_card_file_without_a_worker_record_shows_as_orphaned() {
    let root = tmp("orphan");
    card(&root, "stray", "");
    card(&root, "q", "");
    record_as_bin_squad_writes_it(&root, "q", "slots", "2026-12-03T10:00:00Z");
    put(&root, "cards/stray.events.jsonl", "");

    assert_eq!(
        out(&squad(&root, &["status", "p"])),
        "lead: none\n\
         q: queued held by python\n\
         stray: orphaned the card file has no worker record\n"
    );

    let all = rows(&root);
    assert_eq!(all.len(), 2, "{all:?}");
    let r = &all[1];
    assert_eq!(field(r, "key"), "stray");
    assert_eq!(field(r, "status"), "orphaned");
    assert_eq!(field(r, "reason"), "the card file has no worker record");
    assert_eq!(field(r, "title"), "stray");
    assert!(!root.join(".claude/squad/p/workers/stray.json").exists());
    assert_eq!(
        fs::read_to_string(root.join(".claude/squad/p/cards/stray.events.jsonl")).unwrap(),
        ""
    );
}

#[test]
fn status_on_only_a_stray_card_is_not_no_workers() {
    let root = tmp("only-stray");
    card(&root, "stray", "");
    assert_eq!(
        out(&squad(&root, &["status", "p"])),
        "lead: none\nstray: orphaned the card file has no worker record\n"
    );
}

#[test]
fn a_card_queued_without_a_queue_file_after_the_first_tick_is_picked_up_too() {
    let root = tmp("later");
    card(&root, "first", "after: never\n");
    card(&root, "never", "");
    record_as_bin_squad_writes_it(&root, "first", "after", "2026-12-03T10:00:00Z");
    record_as_bin_squad_writes_it(&root, "never", "after", "2026-12-03T10:00:00Z");
    card(&root, "never", "after: first\n");
    put(
        &root,
        "applied/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"true\"]\n",
    );
    let first = out(&squad(&root, &["tick", "p"]));
    assert!(!first.contains("started"), "{first}");
    assert!(root.join(".claude/squad/p/queue.json").exists());

    card(&root, "later", "");
    record_as_bin_squad_writes_it(&root, "later", "slots", "2026-12-04T10:00:00Z");
    let second = out(&squad(&root, &["tick", "p"]));
    assert!(second.lines().any(|l| l == "started later"), "{second}");
}

#[test]
fn a_queued_record_without_its_card_file_is_not_dropped_on_every_tick() {
    let root = tmp("no-card");
    record_as_bin_squad_writes_it(&root, "gone", "slots", "2026-12-03T10:00:00Z");
    assert_eq!(out(&squad(&root, &["tick", "p"])), "");
    assert_eq!(out(&squad(&root, &["tick", "p"])), "");
}

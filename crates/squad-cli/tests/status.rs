use squad_core::iso;
use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-status-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .output()
        .unwrap()
}

fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs_f64()
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad/p").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn card(root: &Path, key: &str) {
    put(
        root,
        &format!("cards/{key}.md"),
        &format!("---\ntitle: the {key} card\nrepo: r\n---\nbody\n"),
    );
}

fn entry(key: &str, priority: i64, queued_at: &str, kind: &str, text: &str) -> String {
    format!(
        r#"{{"project": "p", "key": "{key}", "priority": {priority}, "queued_at": "{queued_at}", "blocker": {{"kind": "{kind}", "text": "{text}"}}}}"#
    )
}

struct Project {
    root: PathBuf,
    started: String,
    progress: String,
}

fn project_with_every_section(name: &str) -> Project {
    let root = tmp(name);
    let t = now();
    let started = iso(t - 1800.0);
    let progress = iso(t - 60.0);
    for k in ["a", "q-old", "q-hi", "q-new", "w", "n", "d"] {
        card(&root, k);
    }
    put(
        &root,
        "workers/a.json",
        &format!(
            r#"{{"key": "a", "repo": "r", "status": "running", "started": "{started}", "task_id": "t1", "session": "s1"}}"#
        ),
    );
    put(
        &root,
        "leases/a.json",
        &format!(r#"{{"until": "{}", "at": "{progress}"}}"#, iso(t + 240.0)),
    );
    put(
        &root,
        "watch.json",
        &format!(r#"{{"a": {{"at": {}}}}}"#, t - 60.0),
    );
    for f in ["REQUEST.md", "NOTES.md", "REVIEW.md"] {
        let run = root.join("runs/t1");
        fs::create_dir_all(&run).unwrap();
        fs::write(run.join(f), "x").unwrap();
    }
    put(
        &root,
        "queue.json",
        &format!(
            "[{}, {}, {}, {}]",
            entry("q-old", 0, &iso(t - 3.0 * 3600.0), "slots", "3 workers run"),
            entry(
                "a",
                9,
                &iso(t - 9000.0),
                "slots",
                "a stale entry of a running card"
            ),
            entry(
                "q-new",
                0,
                &iso(t - 3600.0 - 30.0),
                "after",
                "after a, which has not merged (running)"
            ),
            entry(
                "q-hi",
                5,
                &iso(t - 600.0 - 30.0),
                "touches",
                "touches: crates/x overlaps crates of a in r"
            ),
        ),
    );
    put(
        &root,
        "workers/q-old.json",
        r#"{"key": "q-old", "repo": "r", "status": "queued", "hold": "slots", "reason": "a stale hold text"}"#,
    );
    put(
        &root,
        "workers/w.json",
        r#"{"key": "w", "repo": "r", "status": "waits_owner", "reason": "verdict all-met", "mr_url": "https://forge/mr/7", "risk": "medium", "finished": "2026-12-03T10:00:00Z"}"#,
    );
    put(
        &root,
        "workers/n.json",
        r#"{"key": "n", "repo": "r", "status": "needs_owner", "reason": "after w is needs_owner", "finished": "2026-12-03T11:00:00Z"}"#,
    );
    put(
        &root,
        "workers/d.json",
        r#"{"key": "d", "repo": "r", "status": "done", "mr_url": "https://forge/mr/3"}"#,
    );
    Project {
        root,
        started,
        progress,
    }
}

fn files(d: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(d).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.push((p.clone(), fs::read(&p).unwrap()));
        }
    }
    out.sort();
    out
}

fn text(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn status_lists_running_then_the_queue_in_start_order_then_the_owners_cards() {
    let pr = project_with_every_section("text");
    let out = text(&squad(&pr.root, &["status", "p"]));
    let want = format!(
        "running: a, step Review 4/7, started {}, last progress {}\n\
         queued 1: q-hi, waited 10m, touches: touches: crates/x overlaps crates of a in r\n\
         queued 2: q-old, waited 3h00m, over 2 hours, slots: 3 workers run\n\
         queued 3: q-new, waited 1h00m, after: after a, which has not merged (running)\n\
         waits_owner: w, verdict all-met, https://forge/mr/7\n\
         needs_owner: n, after w is needs_owner\n\
         done: d, https://forge/mr/3\n",
        pr.started, pr.progress
    );
    assert_eq!(out, want);
}

#[test]
fn json_gives_the_same_rows_with_pythons_field_names() {
    let pr = project_with_every_section("json");
    let v = parse(&text(&squad(&pr.root, &["status", "p", "--json"]))).unwrap();
    assert_eq!(v.get("project").and_then(Value::as_str), Some("p"));
    assert_eq!(v.get("waiting_on_owner"), Some(&Value::int(1)));
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("no workers list")
    };
    let s = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).map(String::from);
    let keys: Vec<_> = rows.iter().map(|r| s(r, "key").unwrap()).collect();
    assert_eq!(keys, ["a", "q-hi", "q-old", "q-new", "w", "n", "d"]);
    let python = [
        "key",
        "repo",
        "status",
        "session",
        "task_id",
        "mr_url",
        "risk",
        "reason",
        "proof",
        "title",
        "started",
        "last_progress",
        "step",
        "finished",
        "queued_at",
        "lease_until",
        "queue_id",
        "batch",
        "thread",
        "outcome",
    ];
    for r in rows {
        for k in python {
            assert!(r.get(k).is_some(), "{k} missing in {r:?}");
        }
    }
    let a = &rows[0];
    assert_eq!(s(a, "section").as_deref(), Some("running"));
    assert_eq!(s(a, "title").as_deref(), Some("the a card"));
    assert_eq!(s(a, "started"), Some(pr.started.clone()));
    assert_eq!(s(a, "last_progress"), Some(pr.progress.clone()));
    let step = a.get("step").unwrap();
    assert_eq!(s(step, "name").as_deref(), Some("Review"));
    assert_eq!(step.get("n"), Some(&Value::int(4)));
    assert_eq!(step.get("of"), Some(&Value::int(7)));
    assert!(s(a, "lease_until").is_some());

    let old = &rows[2];
    assert_eq!(s(old, "section").as_deref(), Some("queued"));
    assert_eq!(s(old, "status").as_deref(), Some("queued"));
    assert_eq!(old.get("position"), Some(&Value::int(2)));
    let b = old.get("blocker").unwrap();
    assert_eq!(s(b, "kind").as_deref(), Some("slots"));
    assert_eq!(s(b, "text").as_deref(), Some("3 workers run"));
    assert_eq!(s(old, "reason").as_deref(), Some("3 workers run"));
    assert_eq!(s(old, "waited").as_deref(), Some("3h00m"));
    let waited = old.get("waited_sec").and_then(Value::as_f64).unwrap();
    assert!((10800.0..10900.0).contains(&waited), "{waited}");
    assert_eq!(old.get("over_2h"), Some(&Value::Bool(true)));
    assert_eq!(rows[1].get("over_2h"), Some(&Value::Bool(false)));
    assert_eq!(rows[3].get("over_2h"), Some(&Value::Bool(false)));

    let w = &rows[4];
    assert_eq!(s(w, "section").as_deref(), Some("owner"));
    assert_eq!(s(w, "mr_url").as_deref(), Some("https://forge/mr/7"));
    assert_eq!(s(w, "reason").as_deref(), Some("verdict all-met"));
    assert_eq!(s(w, "risk").as_deref(), Some("medium"));
    assert_eq!(s(w, "queue_id").as_deref(), Some("r:mr-7"));
    assert_eq!(s(w, "outcome").as_deref(), Some("complete"));
    assert_eq!(s(w, "thread").as_deref(), Some("w"));
    assert_eq!(s(&rows[6], "outcome").as_deref(), Some("complete"));
    assert_eq!(s(&rows[5], "section").as_deref(), Some("owner"));
    assert_eq!(rows[5].get("mr_url"), Some(&Value::Null));
    assert_eq!(s(&rows[6], "section").as_deref(), Some("other"));
}

#[test]
fn status_writes_nothing() {
    let pr = project_with_every_section("readonly");
    let before = files(&pr.root);
    text(&squad(&pr.root, &["status", "p"]));
    text(&squad(&pr.root, &["status", "p", "--json"]));
    assert_eq!(files(&pr.root), before);
}

#[test]
fn an_empty_project_prints_one_line() {
    let root = tmp("empty");
    assert_eq!(
        text(&squad(&root, &["status", "p"])),
        "p: no card runs, waits in the queue or waits for the owner\n"
    );
    let v = parse(&text(&squad(&root, &["status", "p", "--json"]))).unwrap();
    assert_eq!(v.get("workers"), Some(&Value::Arr(Vec::new())));
    let none = tmp("none");
    fs::remove_dir_all(none.join(".claude/squad/p")).unwrap();
    assert_eq!(
        text(&squad(&none, &["status", "p"])),
        "p: no card runs, waits in the queue or waits for the owner\n"
    );
}

#[test]
fn a_running_card_without_a_run_or_progress_says_none() {
    let root = tmp("bare");
    card(&root, "a");
    put(
        &root,
        "workers/a.json",
        r#"{"key": "a", "repo": "r", "status": "running", "started": "2026-12-03T10:00:00Z"}"#,
    );
    assert_eq!(
        text(&squad(&root, &["status", "p"])),
        "running: a, step none, started 2026-12-03T10:00:00Z, last progress none\n"
    );
}

#[test]
fn status_refuses_a_bad_project_or_flag() {
    let root = tmp("usage");
    for args in [
        &["status"][..],
        &["status", "P!"],
        &["status", "p", "--yaml"],
        &["status", "p", "--json", "x"],
    ] {
        let o = squad(&root, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("usage"));
    }
}

#[test]
fn waiting_on_owner_counts_only_the_latest_worker_of_each_retry_line() {
    let root = tmp("lineage");
    put(
        &root,
        "workers/x.json",
        r#"{"key": "x", "status": "failed", "thread": "c", "started": "2026-12-03T10:00:00Z"}"#,
    );
    put(
        &root,
        "workers/x-r2.json",
        r#"{"key": "x-r2", "status": "running", "thread": "c", "started": "2026-12-03T11:00:00Z"}"#,
    );
    put(
        &root,
        "workers/y.json",
        r#"{"key": "y", "status": "stalled", "started": "2026-12-03T10:00:00Z"}"#,
    );
    put(
        &root,
        "workers/z.json",
        r#"{"key": "z", "status": "waits_owner", "waits_main": "main is red"}"#,
    );
    let v = parse(&text(&squad(&root, &["status", "p", "--json"]))).unwrap();
    assert_eq!(v.get("waiting_on_owner"), Some(&Value::int(1)));
}

#[test]
fn a_queued_row_keeps_its_records_status_and_a_key_once() {
    let root = tmp("requeued");
    card(&root, "f");
    put(
        &root,
        "workers/f.json",
        r#"{"key": "f", "repo": "r", "status": "failed", "reason": "the worker process ended without writing its result"}"#,
    );
    put(
        &root,
        "queue.json",
        &format!(
            "[{}, {}]",
            entry("f", 0, "2026-12-03T10:00:00Z", "slots", "3 workers run"),
            entry("f", 0, "2026-12-03T11:00:00Z", "new", "")
        ),
    );
    let v = parse(&text(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("no workers list")
    };
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get("status"), Some(&Value::str("failed")));
    assert_eq!(rows[0].get("section"), Some(&Value::str("queued")));
    assert_eq!(v.get("waiting_on_owner"), Some(&Value::int(1)));
    let out = text(&squad(&root, &["status", "p"]));
    assert!(out.starts_with("queued 1: f, waited "), "{out}");
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[test]
fn a_lease_without_a_start_time_is_not_shown() {
    let root = tmp("nostart");
    card(&root, "a");
    put(
        &root,
        "workers/a.json",
        r#"{"key": "a", "repo": "r", "status": "running"}"#,
    );
    put(
        &root,
        "leases/a.json",
        r#"{"until": "2026-12-03T10:05:00Z", "at": "2026-12-03T10:00:00Z"}"#,
    );
    let v = parse(&text(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("no workers list")
    };
    assert_eq!(rows[0].get("lease_until"), Some(&Value::Null));
}

#[test]
fn a_folder_in_the_run_is_no_step() {
    let root = tmp("folder");
    card(&root, "a");
    put(
        &root,
        "workers/a.json",
        r#"{"key": "a", "repo": "r", "status": "running", "task_id": "t2", "started": "2026-12-03T10:00:00Z"}"#,
    );
    fs::create_dir_all(root.join("runs/t2/SHIPPED.json")).unwrap();
    fs::write(root.join("runs/t2/REQUEST.md"), "x").unwrap();
    assert!(text(&squad(&root, &["status", "p"])).contains("step Claimed 1/7"));
}

#[test]
fn the_queue_skips_what_the_tick_drops() {
    let root = tmp("drops");
    card(&root, "a");
    card(&root, "blocked");
    put(
        &root,
        "cards/blocked.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T12:00:00Z\", \"type\": \"outcome\", \"outcome\": \"block\"}\n",
    );
    put(
        &root,
        "queue.json",
        &format!(
            "[{}, {}, {}]",
            entry("ghost", 5, "2026-12-03T10:00:00Z", "slots", "x"),
            entry("blocked", 4, "2026-12-03T10:00:00Z", "slots", "x"),
            entry("a", 0, "2026-12-03T10:00:00Z", "slots", "x")
        ),
    );
    let out = text(&squad(&root, &["status", "p"]));
    assert!(out.starts_with("queued 1: a, "), "{out}");
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[test]
fn a_continuing_card_names_its_first_cards_thread_and_its_outcome() {
    let root = tmp("thread");
    card(&root, "first");
    put(
        &root,
        "cards/next.md",
        "---\ntitle: next\nrepo: r\ncontinues: first\n---\nbody\n",
    );
    put(
        &root,
        "workers/next.json",
        r#"{"key": "next", "repo": "r", "status": "failed", "started": "2026-12-03T10:00:00Z", "task_id": "t"}"#,
    );
    put(
        &root,
        "cards/next.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T09:00:00Z\", \"type\": \"outcome\", \"outcome\": \"block\"}\n\
         {\"n\": 2, \"ts\": \"2026-12-03T11:00:00Z\", \"type\": \"outcome\", \"outcome\": \"release\"}\n",
    );
    let v = parse(&text(&squad(&root, &["status", "p", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("no workers list")
    };
    assert_eq!(rows[0].get("thread"), Some(&Value::str("first")));
    assert_eq!(rows[0].get("outcome"), Some(&Value::str("release")));
    assert_eq!(rows[0].get("queue_id"), Some(&Value::Null));
}

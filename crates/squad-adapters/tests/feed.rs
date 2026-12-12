use squad_adapters::yaml::node;
use squad_adapters::FileStore;
use squad_core::feed::{Ask, FEED};
use squad_core::json::{parse, Value};
use squad_core::Engine;
use squad_fakes::{FixedClock, MemFiles};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const T0: f64 = 1_764_806_400.0;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-feed-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("p")).unwrap();
    d
}

fn files(dir: &Path) -> Engine<FileStore, FixedClock> {
    Engine {
        store: FileStore::new(dir),
        clock: FixedClock(T0),
        yaml: node,
    }
}

fn ask(project: &str, question: &str) -> Ask {
    Ask {
        project: project.into(),
        question: question.into(),
        ..Ask::default()
    }
}

fn ids(e: &Engine<FileStore, FixedClock>) -> Vec<(String, Vec<String>)> {
    let Value::Arr(groups) = e.needs_you().unwrap() else {
        panic!("needs_you is no list")
    };
    groups
        .iter()
        .map(|g| {
            let Some(Value::Arr(items)) = g.get("items") else {
                panic!("a group has no items")
            };
            let ids = items
                .iter()
                .map(|i| i.get("id").unwrap().as_str().unwrap().to_string());
            (
                g.get("project").unwrap().as_str().unwrap().to_string(),
                ids.collect(),
            )
        })
        .collect()
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for f in fs::read_dir(&d).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() {
                todo.push(f);
            } else {
                out.insert(f.clone(), fs::read(&f).unwrap());
            }
        }
    }
    out
}

#[test]
fn ask_appends_one_line_with_every_field_under_the_feed_lock() {
    let e = Engine {
        store: MemFiles::new(),
        clock: FixedClock(T0),
        yaml: node,
    };
    e.store.put("p/SQUAD.md", "# squad: p\n");
    e.store.forget();
    let line = e
        .ask(&Ask {
            project: "p".into(),
            card: "c1".into(),
            session: "s-1".into(),
            question: " merge now or wait? ".into(),
            options: vec!["merge".into(), "wait".into()],
            default: "wait".into(),
            link: "https://forge/mr/1".into(),
            ..Ask::default()
        })
        .unwrap();
    let want = r#"{"id": "q1", "ts": "2025-12-04T00:00:00Z", "project": "p", "card": "c1", "session": "s-1", "question": "merge now or wait?", "options": ["merge", "wait"], "default": "wait", "link": "https://forge/mr/1", "status": "open"}"#;
    assert_eq!(e.store.text(FEED), format!("{want}\n"));
    assert_eq!(line, parse(want).unwrap());
    let seen = e.store.opened();
    let lock = seen.iter().position(|f| f == FEED).unwrap();
    assert!(
        seen[..lock].iter().all(|f| f != FEED) && seen[lock + 1..].contains(&FEED.to_string()),
        "the feed lock comes before the read and the append: {seen:?}"
    );
}

#[test]
fn ids_are_stable_a_new_ask_takes_the_next_number_and_old_lines_keep_their_bytes() {
    let dir = tmp("ids");
    fs::create_dir_all(dir.join("r")).unwrap();
    let e = files(&dir);
    assert_eq!(
        e.ask(&ask("p", "one")).unwrap().get("id"),
        Some(&Value::str("q1"))
    );
    assert_eq!(
        e.ask(&ask("r", "two")).unwrap().get("id"),
        Some(&Value::str("q2"))
    );
    let before = fs::read_to_string(dir.join(FEED)).unwrap();
    let closed = "{\"id\": \"q2\", \"ts\": \"2025-12-04T00:00:01Z\", \"status\": \"answered\"}\n";
    fs::write(dir.join(FEED), format!("{before}{closed}")).unwrap();
    assert_eq!(
        e.ask(&ask("p", "three")).unwrap().get("id"),
        Some(&Value::str("q3"))
    );
    let after = fs::read_to_string(dir.join(FEED)).unwrap();
    assert!(after.starts_with(&format!("{before}{closed}")), "{after}");
    assert_eq!(after.lines().count(), 4);
    assert_eq!(
        ids(&e),
        [("p".to_string(), vec!["q1".to_string(), "q3".to_string()])]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_torn_last_line_keeps_the_new_question_on_a_line_of_its_own() {
    let dir = tmp("torn");
    fs::write(
        dir.join(FEED),
        r#"{"id": "q1", "ts": "2025-12-04T00:00:00Z""#,
    )
    .unwrap();
    let e = files(&dir);
    e.ask(&ask("p", "after the crash")).unwrap();
    let text = fs::read_to_string(dir.join(FEED)).unwrap();
    let last = text.lines().last().unwrap();
    assert_eq!(
        parse(last).unwrap().get("question"),
        Some(&Value::str("after the crash"))
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn ask_refuses_an_unknown_project_or_an_empty_question_and_writes_nothing() {
    let dir = tmp("refuse");
    let e = files(&dir);
    assert!(e.ask(&ask("nope", "q")).is_err());
    assert!(e.ask(&ask("../p", "q")).is_err());
    assert!(e.ask(&ask("p", "  ")).is_err());
    assert!(!dir.join(FEED).exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn two_leads_writing_at_once_never_lose_a_line() {
    let dir = tmp("race");
    for p in ["a", "b", "c", "d"] {
        fs::create_dir_all(dir.join(p)).unwrap();
    }
    let leads: Vec<_> = ["a", "b", "c", "d"]
        .into_iter()
        .map(|p| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let e = files(&dir);
                for n in 0..40 {
                    e.ask(&ask(p, &format!("{p} question {n}"))).unwrap();
                }
            })
        })
        .collect();
    for l in leads {
        l.join().unwrap();
    }
    let text = fs::read_to_string(dir.join(FEED)).unwrap();
    let rows: Vec<Value> = text.lines().map(|l| parse(l).unwrap()).collect();
    assert_eq!(rows.len(), 160);
    let mut got: Vec<u64> = rows
        .iter()
        .map(|r| r.get("id").unwrap().as_str().unwrap()[1..].parse().unwrap())
        .collect();
    got.sort();
    assert_eq!(got, (1..=160).collect::<Vec<u64>>());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_owner_inbox_and_the_queue_dead_ends_map_onto_feed_items_and_no_file_changes() {
    let dir = tmp("map");
    let put = |rel: &str, text: &str| {
        let f = dir.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    };
    put("p/SQUAD.md", "# squad: p\n\nrepos: r\n");
    put(
        "p/threads/t-1.events.jsonl",
        "{\"n\": 1, \"ts\": \"2025-12-03T23:00:00Z\", \"thread\": \"t-1\", \"actor\": \"lead-p\", \"type\": \"message\", \"text\": \"@you which port?\", \"mentions\": [\"owner\"]}\n",
    );
    put(
        "p/queue.json",
        r#"[{"project": "p", "key": "held", "priority": 0, "queued_at": "2025-12-03T23:30:00Z", "blocker": {"kind": "waits_owner", "text": "after a, which has not merged (waits_owner)"}}, {"project": "p", "key": "old", "priority": 0, "queued_at": "2025-12-03T21:00:00Z", "blocker": {"kind": "after", "text": "after b"}}, {"project": "p", "key": "fresh", "priority": 0, "queued_at": "2025-12-03T23:50:00Z", "blocker": {"kind": "after", "text": "after c"}}]"#,
    );
    put(
        "p/inbox/20251203T230000-batch-1.md",
        "squad: batch 1 finished.\n",
    );
    put(
        "p/cards/a.md",
        "---\ntitle: a\nrepo: r\ncontinues: z\n---\nbody\n",
    );
    put("p/cards/z.md", "---\ntitle: z\nrepo: r\n---\nbody\n");
    put(
        "p/cards/a.events.jsonl",
        "{\"n\": 1, \"ts\": \"2025-12-03T22:00:00Z\", \"actor\": \"lead-p\", \"type\": \"message\", \"text\": \"hi\"}\n",
    );
    let before = snapshot(&dir);
    let e = files(&dir);
    let Value::Arr(groups) = e.needs_you().unwrap() else {
        panic!("no list")
    };
    assert_eq!(snapshot(&dir), before, "needs_you rewrote a file");
    let Some(Value::Arr(items)) = groups[0].get("items") else {
        panic!("no items")
    };
    let want = r#"[
        {"id": "queue:p/old", "ts": "2025-12-03T21:00:00Z", "project": "p", "card": "old", "session": "", "question": "waiting old: after: after b", "options": [], "default": "", "link": "", "status": "open"},
        {"id": "thread:p/t-1", "ts": "2025-12-03T23:00:00Z", "project": "p", "card": "", "session": "", "question": "mention: @you which port?", "options": [], "default": "", "link": "", "status": "open"},
        {"id": "queue:p/held", "ts": "2025-12-03T23:30:00Z", "project": "p", "card": "held", "session": "", "question": "waiting held: waits_owner: after a, which has not merged (waits_owner)", "options": [], "default": "", "link": "", "status": "open"}
    ]"#;
    assert_eq!(&Value::Arr(items.clone()), &parse(want).unwrap());
    fs::write(
        dir.join(FEED),
        "{\"id\": \"queue:p/old\", \"ts\": \"2025-12-04T00:00:00Z\", \"status\": \"resolved\"}\n",
    )
    .unwrap();
    assert_eq!(
        ids(&e),
        [(
            "p".to_string(),
            vec!["thread:p/t-1".to_string(), "queue:p/held".to_string()]
        )]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_feed_that_cannot_be_read_is_an_error_not_an_empty_list() {
    let dir = tmp("unreadable");
    fs::create_dir_all(dir.join(FEED)).unwrap();
    assert!(files(&dir).needs_you().is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_continuing_cards_ask_shows_unfolded_and_a_card_with_a_thread_ask_shows_once() {
    let dir = tmp("cont");
    let put = |rel: &str, text: &str| {
        let f = dir.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text).unwrap();
    };
    put("p/SQUAD.md", "# squad: p\n\nrepos: r\n");
    put("p/cards/z.md", "---\ntitle: z\nrepo: r\n---\nbody\n");
    put(
        "p/cards/b.md",
        "---\ntitle: b\nrepo: r\ncontinues: z\n---\nbody\n",
    );
    put(
        "p/cards/b.events.jsonl",
        "{\"n\": 1, \"ts\": \"2025-12-03T22:00:00Z\", \"actor\": \"lead-p\", \"type\": \"message\", \"text\": \"@you rebase b?\", \"mentions\": [\"owner\"]}\n",
    );
    put(
        "p/queue.json",
        r#"[{"project": "p", "key": "b", "priority": 0, "queued_at": "2025-12-03T23:30:00Z", "blocker": {"kind": "waits_owner", "text": "after z"}}]"#,
    );
    let before = snapshot(&dir);
    let e = files(&dir);
    assert_eq!(ids(&e), [("p".to_string(), vec!["thread:p/b".to_string()])]);
    assert_eq!(snapshot(&dir), before, "needs_you rewrote a file");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn an_answered_question_on_a_card_lets_its_queue_dead_end_show_again() {
    let dir = tmp("reopen");
    fs::write(
        dir.join("p/queue.json"),
        r#"[{"project": "p", "key": "held", "priority": 0, "queued_at": "2025-12-03T23:30:00Z", "blocker": {"kind": "waits_owner", "text": "after a"}}]"#,
    )
    .unwrap();
    let e = files(&dir);
    let mut q = ask("p", "merge a?");
    q.card = "held".into();
    e.ask(&q).unwrap();
    assert_eq!(ids(&e), [("p".to_string(), vec!["q1".to_string()])]);
    let had = fs::read_to_string(dir.join(FEED)).unwrap();
    fs::write(
        dir.join(FEED),
        format!("{had}{{\"id\": \"q1\", \"status\": \"answered\"}}\n"),
    )
    .unwrap();
    assert_eq!(
        ids(&e),
        [("p".to_string(), vec!["queue:p/held".to_string()])]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn needs_you_auto_closes_done_and_cancelled_cards() {
    let dir = tmp("terminal-auto-close");
    fs::create_dir_all(dir.join("p/workers")).unwrap();
    fs::create_dir_all(dir.join("p/cards")).unwrap();
    fs::write(
        dir.join("p/workers/c-done.json"),
        r#"{"key": "c-done", "status": "done"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("p/workers/c-cancel.json"),
        r#"{"key": "c-cancel", "status": "cancelled"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("p/workers/c-open.json"),
        r#"{"key": "c-open", "status": "running"}"#,
    )
    .unwrap();
    for k in ["c-done", "c-cancel", "c-open"] {
        fs::write(
            dir.join(format!("p/cards/{k}.events.jsonl")),
            format!(
                r#"{{"n": 1, "ts": "2026-12-06T10:00:00Z", "thread": "{k}", "actor": "worker-{k}", "type": "outcome", "outcome": "block", "text": "need input", "mentions": ["owner"]}}"#
            ) + "\n",
        )
        .unwrap();
    }
    let e = files(&dir);
    let mut q = ask("p", "stale question on done card");
    q.card = "c-done".into();
    e.ask(&q).unwrap();
    assert_eq!(
        ids(&e),
        [("p".to_string(), vec!["thread:p/c-open".to_string()])]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn merged_in_forge_state_event_never_creates_owner_mention() {
    let dir = tmp("merged-forge-no-mention");
    fs::create_dir_all(dir.join("p/cards")).unwrap();
    fs::write(
        dir.join("p/cards/c1.events.jsonl"),
        r#"{"n": 1, "ts": "2026-12-06T10:00:00Z", "thread": "c1", "actor": "squad", "type": "state", "text": "approved by the owner: merged in the forge", "mentions": ["owner"]}"#
            .to_string()
            + "\n",
    )
    .unwrap();
    let e = files(&dir);
    assert!(ids(&e).is_empty(), "got {:?}", ids(&e));
    let _ = fs::remove_dir_all(&dir);
}

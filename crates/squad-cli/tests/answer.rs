use squad_core::journal::jsonl_lines;
use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const AGENT_ENV: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
];
const NOW: &str = "2026-12-05T11:00:00Z";
const WORDS: &str = "take 9090,  not \"8080\" -- $HOME `x` ½ ✓\nsecond line\t ";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-answer-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    for p in ["a", "b"] {
        fs::create_dir_all(d.join(".claude/squad").join(p)).unwrap();
    }
    d
}

fn cmd(root: &Path, now: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args).env("SQUAD_ROOT", root).env("SQUAD_NOW", now);
    for k in AGENT_ENV {
        c.env_remove(k);
    }
    c
}

fn squad(root: &Path, now: &str, args: &[&str]) -> Output {
    cmd(root, now, args).output().unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn feed(root: &Path) -> Vec<u8> {
    fs::read(root.join(".claude/squad/needs-you.jsonl")).unwrap_or_default()
}

fn asked(root: &Path) {
    let first = [
        "ask",
        "a",
        "--card",
        "c1",
        "--session",
        "s-a",
        "which port?",
    ];
    ok(&squad(root, "2026-12-05T10:00:00Z", &first));
    ok(&squad(
        root,
        "2026-12-05T10:01:00Z",
        &["ask", "b", "--card", "c2", "ship it?"],
    ));
}

fn stub_lead_reads_its_inbox(root: &Path, p: &str) -> Vec<Vec<u8>> {
    let out = ok(&squad(root, NOW, &["inbox", p]));
    let dir = root.join(".claude/squad").join(p).join("inbox");
    out.lines()
        .filter_map(|l| l.strip_prefix("## "))
        .map(|f| fs::read(dir.join(f)).unwrap())
        .collect()
}

fn answered(id: &str, ts: &str, p: &str, card: &str, surface: &str, words: &str) -> Value {
    let mut v = Value::Obj(Vec::new());
    for (k, s) in [
        ("id", id),
        ("ts", ts),
        ("project", p),
        ("card", card),
        ("status", "answered"),
        ("surface", surface),
        ("answer", words),
    ] {
        v.set(k, Value::str(s));
    }
    v
}

#[test]
fn answer_delivers_the_owners_bytes_unchanged_to_the_lead_of_the_items_project() {
    let root = tmp("deliver");
    asked(&root);
    let out = ok(&squad(&root, NOW, &["answer", "q1", WORDS]));
    let v = parse(&out).unwrap();
    assert_eq!(v.get("id").and_then(Value::as_str), Some("q1"));
    assert_eq!(v.get("project").and_then(Value::as_str), Some("a"));
    assert_eq!(v.get("card").and_then(Value::as_str), Some("c1"));
    let got = stub_lead_reads_its_inbox(&root, "a");
    assert_eq!(got, vec![WORDS.as_bytes().to_vec()]);
    assert!(
        stub_lead_reads_its_inbox(&root, "b").is_empty(),
        "only the lead of the item's project gets it"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_item_becomes_answered_with_the_answers_ts_and_the_surface() {
    let root = tmp("answered");
    asked(&root);
    ok(&squad(&root, NOW, &["answer", "q1", WORDS]));
    let later = "2026-12-05T11:05:00Z";
    ok(&squad(
        &root,
        later,
        &["answer", "q2", "yes", "--via", "cockpit"],
    ));
    let lines = jsonl_lines(&feed(&root));
    assert_eq!(lines.len(), 4);
    assert_eq!(lines[2], answered("q1", NOW, "a", "c1", "cli", WORDS));
    assert_eq!(lines[3], answered("q2", later, "b", "c2", "cockpit", "yes"));
    assert_eq!(
        ok(&squad(&root, NOW, &["needs-you"])),
        "needs-you: nothing open\n"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_unknown_or_already_answered_id_fails_with_one_line_and_writes_nothing() {
    let root = tmp("refuse");
    asked(&root);
    ok(&squad(&root, NOW, &["answer", "q1", "first"]));
    let had = feed(&root);
    assert_eq!(
        stub_lead_reads_its_inbox(&root, "a"),
        vec![b"first".to_vec()]
    );
    for (id, err) in [
        ("q9", "squad: answer: no feed item q9\n"),
        ("q1", "squad: answer: q1 is already answered\n"),
    ] {
        let o = squad(&root, NOW, &["answer", id, "second"]);
        assert_eq!(o.status.code(), Some(1), "{id}");
        assert_eq!(String::from_utf8_lossy(&o.stderr), err);
        assert!(o.stdout.is_empty());
    }
    let bad = squad(&root, NOW, &["answer", "q2", "x", "--via", "slack"]);
    assert_eq!(bad.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&bad.stderr),
        "squad: answer: --via is cli, cockpit or chief\n"
    );
    let empty = squad(&root, NOW, &["answer", "q2", " \n"]);
    assert_eq!(empty.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&empty.stderr).lines().count(), 1);
    assert_eq!(feed(&root), had);
    assert!(stub_lead_reads_its_inbox(&root, "a").is_empty());
    assert!(stub_lead_reads_its_inbox(&root, "b").is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_answer_through_the_chiefs_process_reaches_the_lead_with_the_same_bytes() {
    let root = tmp("chief");
    fs::create_dir_all(root.join(".claude/squad/chief")).unwrap();
    asked(&root);
    let o = cmd(&root, NOW, &["answer", "q1", WORDS, "--via", "chief"])
        .env("CLAUDECODE", "1")
        .env("CLAUDE_CODE_SESSION_ID", "0f0f0f0f-chief-session")
        .env("SQUAD_PROJECT", "chief")
        .env("SQUAD_ROLE", "lead")
        .output()
        .unwrap();
    ok(&o);
    let got = stub_lead_reads_its_inbox(&root, "a");
    assert_eq!(got, vec![WORDS.as_bytes().to_vec()]);
    let last = jsonl_lines(&feed(&root)).pop().unwrap();
    assert_eq!(last, answered("q1", NOW, "a", "c1", "chief", WORDS));
    assert!(stub_lead_reads_its_inbox(&root, "chief").is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn answer_works_with_no_chief_and_no_daemon_running() {
    let root = tmp("nochief");
    asked(&root);
    assert!(!root.join(".claude/squad/chief").exists());
    ok(&squad(&root, NOW, &["answer", "q2", "no"]));
    assert_eq!(stub_lead_reads_its_inbox(&root, "b"), vec![b"no".to_vec()]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn an_answered_queue_item_opens_again_when_its_card_waits_again_later() {
    let root = tmp("requeue");
    let queue = |at: &str| {
        let q = format!(
            r#"[{{"project": "a", "key": "held", "priority": 0, "queued_at": "{at}", "blocker": {{"kind": "waits_owner", "text": "after x"}}}}]"#
        );
        fs::write(root.join(".claude/squad/a/queue.json"), q).unwrap();
    };
    queue("2026-12-05T09:00:00Z");
    ok(&squad(&root, NOW, &["answer", "queue:a/held", "merge x"]));
    assert_eq!(
        stub_lead_reads_its_inbox(&root, "a"),
        vec![b"merge x".to_vec()]
    );
    assert_eq!(
        ok(&squad(&root, NOW, &["needs-you"])),
        "needs-you: nothing open\n"
    );
    let again = squad(&root, NOW, &["answer", "queue:a/held", "twice"]);
    assert_eq!(
        String::from_utf8_lossy(&again.stderr),
        "squad: answer: queue:a/held is already answered\n"
    );
    queue("2026-12-05T12:00:00Z");
    let later = "2026-12-05T12:30:00Z";
    assert!(ok(&squad(&root, later, &["needs-you"])).contains("queue:a/held"));
    ok(&squad(
        &root,
        later,
        &["answer", "queue:a/held", "merge x again"],
    ));
    let got = stub_lead_reads_its_inbox(&root, "a");
    assert_eq!(got, vec![b"merge x again".to_vec()]);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn only_a_trailing_via_names_the_surface() {
    let root = tmp("via");
    asked(&root);
    ok(&squad(
        &root,
        NOW,
        &["answer", "q1", "--via", "cockpit", "now"],
    ));
    assert_eq!(
        stub_lead_reads_its_inbox(&root, "a"),
        vec![b"--via cockpit now".to_vec()]
    );
    let last = jsonl_lines(&feed(&root)).pop().unwrap();
    assert_eq!(last.get("surface").and_then(Value::as_str), Some("cli"));
    let _ = fs::remove_dir_all(&root);
}

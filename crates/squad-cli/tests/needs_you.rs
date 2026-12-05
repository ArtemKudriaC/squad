use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-needs-you-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad")).unwrap();
    d
}

fn squad(root: &Path, now: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("SQUAD_NOW", now)
        .output()
        .unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn feed(root: &Path) -> String {
    fs::read_to_string(root.join(".claude/squad/needs-you.jsonl")).unwrap_or_default()
}

#[test]
fn needs_you_lists_open_questions_by_project_oldest_first_and_closed_ones_stay_in_the_file() {
    let root = tmp("list");
    for p in ["a", "b"] {
        fs::create_dir_all(root.join(".claude/squad").join(p)).unwrap();
    }
    let t = |m: u32| format!("2026-12-05T10:{m:02}:00Z");
    ok(&squad(&root, &t(5), &["ask", "a", "late", "a", "question"]));
    ok(&squad(&root, &t(1), &["ask", "b", "first", "b"]));
    let line = ok(&squad(
        &root,
        &t(2),
        &[
            "ask",
            "a",
            "--card",
            "c7",
            "--session",
            "s-a",
            "pick",
            "a",
            "port",
            "--option",
            "8080",
            "--option",
            "9090",
            "--default",
            "8080",
            "--link",
            "https://forge/mr/7",
        ],
    ));
    assert_eq!(
        parse(&line).unwrap(),
        parse(r#"{"id": "q3", "ts": "2026-12-05T10:02:00Z", "project": "a", "card": "c7", "session": "s-a", "question": "pick a port", "options": ["8080", "9090"], "default": "8080", "link": "https://forge/mr/7", "status": "open"}"#).unwrap()
    );
    ok(&squad(&root, &t(3), &["ask", "b", "second", "b"]));
    ok(&squad(&root, &t(4), &["ask", "a", "answered", "one"]));
    let closes = "{\"id\": \"q5\", \"ts\": \"2026-12-05T10:06:00Z\", \"status\": \"answered\"}\n{\"id\": \"q4\", \"ts\": \"2026-12-05T10:07:00Z\", \"status\": \"resolved\"}\n";
    let had = feed(&root);
    fs::write(
        root.join(".claude/squad/needs-you.jsonl"),
        format!("{had}{closes}"),
    )
    .unwrap();

    let text = ok(&squad(&root, &t(9), &["needs-you"]));
    assert_eq!(
        text,
        "b\n  q2 2026-12-05T10:01:00Z first b\n\
         a\n  q3 2026-12-05T10:02:00Z c7: pick a port\n    options: 8080 | 9090 (default: 8080)\n    https://forge/mr/7\n  \
         q1 2026-12-05T10:05:00Z late a question\n"
    );
    let v = parse(&ok(&squad(&root, &t(9), &["needs-you", "--json"]))).unwrap();
    let Value::Arr(groups) = &v else {
        panic!("{v:?}")
    };
    let shape: Vec<(String, Vec<String>)> = groups
        .iter()
        .map(|g| {
            let Some(Value::Arr(items)) = g.get("items") else {
                panic!("{g:?}")
            };
            let ids = items
                .iter()
                .map(|i| i.get("id").unwrap().as_str().unwrap().to_string());
            (
                g.get("project").unwrap().as_str().unwrap().to_string(),
                ids.collect(),
            )
        })
        .collect();
    assert_eq!(
        shape,
        [
            ("b".to_string(), vec!["q2".to_string()]),
            ("a".to_string(), vec!["q3".to_string(), "q1".to_string()]),
        ]
    );
    let all = feed(&root);
    assert_eq!(all.lines().count(), 7);
    assert!(all.contains("\"id\": \"q4\", \"ts\": \"2026-12-05T10:03:00Z\""));
    assert!(all.contains("\"question\": \"answered one\""));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_feed_reads_with_no_chief_and_no_daemon() {
    let root = tmp("bare");
    assert_eq!(
        ok(&squad(&root, "2026-12-05T10:00:00Z", &["needs-you"])),
        "needs-you: nothing open\n"
    );
    assert_eq!(
        ok(&squad(
            &root,
            "2026-12-05T10:00:00Z",
            &["needs-you", "--json"]
        )),
        "[]\n"
    );
    fs::write(
        root.join(".claude/squad/needs-you.jsonl"),
        "{\"id\": \"q1\", \"ts\": \"2026-12-05T09:00:00Z\", \"project\": \"gone\", \"card\": \"\", \"session\": \"s\", \"question\": \"still there?\", \"options\": [], \"default\": \"\", \"link\": \"\", \"status\": \"open\"}\n",
    )
    .unwrap();
    assert_eq!(
        ok(&squad(&root, "2026-12-05T10:00:00Z", &["needs-you"])),
        "gone\n  q1 2026-12-05T09:00:00Z still there?\n"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ask_refuses_an_unknown_project_a_flag_without_a_value_and_a_missing_question() {
    let root = tmp("refuse");
    fs::create_dir_all(root.join(".claude/squad/p")).unwrap();
    let no = squad(&root, "2026-12-05T10:00:00Z", &["ask", "nope", "why?"]);
    assert_eq!(no.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&no.stderr),
        "squad: ask: no project nope or an empty question\n"
    );
    let flag = squad(
        &root,
        "2026-12-05T10:00:00Z",
        &["ask", "p", "why?", "--card"],
    );
    assert_eq!(flag.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&flag.stderr),
        "squad: --card needs a value\n"
    );
    let eaten = squad(
        &root,
        "2026-12-05T10:00:00Z",
        &["ask", "p", "why?", "--card", "--option", "a"],
    );
    assert_eq!(eaten.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&eaten.stderr),
        "squad: --card needs a value\n"
    );
    let bare = squad(&root, "2026-12-05T10:00:00Z", &["ask", "p"]);
    assert_eq!(bare.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&bare.stderr).starts_with("usage: squad ask <project> <question>")
    );
    assert_eq!(feed(&root), "");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn two_lead_processes_asking_at_once_never_lose_a_line() {
    let root = tmp("procs");
    for p in ["a", "b"] {
        fs::create_dir_all(root.join(".claude/squad").join(p)).unwrap();
    }
    let leads: Vec<_> = (0..10)
        .flat_map(|n| ["a", "b"].map(|p| (p, n)))
        .map(|(p, n)| {
            Command::new(env!("CARGO_BIN_EXE_squad"))
                .args(["ask", p, &format!("question {n}")])
                .env("SQUAD_ROOT", &root)
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        })
        .collect();
    for mut l in leads {
        assert!(l.wait().unwrap().success());
    }
    let text = feed(&root);
    let mut ids: Vec<u64> = text
        .lines()
        .map(|l| {
            parse(l).unwrap().get("id").unwrap().as_str().unwrap()[1..]
                .parse()
                .unwrap()
        })
        .collect();
    ids.sort();
    assert_eq!(ids, (1..=20).collect::<Vec<u64>>());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn options_without_a_default_print_no_default() {
    let root = tmp("nodefault");
    fs::create_dir_all(root.join(".claude/squad/p")).unwrap();
    let now = "2026-12-05T10:00:00Z";
    ok(&squad(
        &root,
        now,
        &["ask", "p", "which?", "--option", "x", "--option", "y"],
    ));
    assert_eq!(
        ok(&squad(&root, now, &["needs-you"])),
        "p\n  q1 2026-12-05T10:00:00Z which?\n    options: x | y\n"
    );
    let _ = fs::remove_dir_all(&root);
}

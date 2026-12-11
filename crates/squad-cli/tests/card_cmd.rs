use squad_core::json::{parse, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-card-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad_in(root: &Path, args: &[&str], stdin: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_NOW", "2026-12-03T12:00:00Z")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    c.wait_with_output().unwrap()
}

fn squad(root: &Path, args: &[&str]) -> Output {
    squad_in(root, args, "")
}

fn state(root: &Path, rel: &str) -> PathBuf {
    root.join(".claude/squad/p").join(rel)
}

fn ok(o: &Output) -> Value {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    parse(&String::from_utf8_lossy(&o.stdout)).unwrap()
}

fn err(o: &Output) -> String {
    assert_eq!(
        o.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get("fields")
        .and_then(|f| f.get(k))
        .and_then(Value::as_str)
        .unwrap_or("")
}

#[test]
fn new_writes_a_card_with_a_key_from_the_title_and_a_body_from_stdin() {
    let root = tmp("new");
    let o = squad_in(
        &root,
        &[
            "card",
            "new",
            "p",
            "--title",
            "Fix the Login, now!",
            "--repo",
            "app",
            "--effort",
            "high",
            "--jira",
            "APP-12",
            "--priority",
            "3",
            "--json",
        ],
        "Do the thing.\n",
    );
    let v = ok(&o);
    assert_eq!(
        v.get("key").and_then(Value::as_str),
        Some("fix-the-login-now")
    );
    assert_eq!(
        v.get("path").and_then(Value::as_str),
        Some("p/cards/fix-the-login-now.md")
    );
    assert_eq!(v.get("archived"), Some(&Value::Bool(false)));
    assert_eq!(
        v.get("body").and_then(Value::as_str),
        Some("Do the thing.\n")
    );
    assert_eq!(field(&v, "effort"), "high");
    assert_eq!(field(&v, "jira"), "APP-12");
    let md = fs::read_to_string(state(&root, "cards/fix-the-login-now.md")).unwrap();
    assert_eq!(
        md,
        "---\ntitle: Fix the Login, now!\nrepo: app\neffort: high\njira: APP-12\npriority: 3\n---\nDo the thing.\n"
    );
}

#[test]
fn new_takes_a_body_file_and_an_explicit_key() {
    let root = tmp("newfile");
    let f = root.join("body.md");
    fs::write(&f, "from a file").unwrap();
    let o = squad(
        &root,
        &[
            "card",
            "new",
            "p",
            "--title",
            "T",
            "--key",
            "my-key",
            "--after",
            "a,b",
            "--body-file",
            f.to_str().unwrap(),
            "--json",
        ],
    );
    let v = ok(&o);
    assert_eq!(v.get("body").and_then(Value::as_str), Some("from a file\n"));
    assert_eq!(field(&v, "after"), "a,b");
}

#[test]
fn new_refuses_what_cannot_be_a_card() {
    let root = tmp("newbad");
    ok(&squad(
        &root,
        &["card", "new", "p", "--title", "One", "--json"],
    ));
    for (args, why) in [
        (vec!["--title", "One"], "taken"),
        (vec!["--title", "Two", "--key", "Bad_Key"], "lower-case"),
        (
            vec!["--title", "Two", "--effort", "huge"],
            "one of low, medium, high, xhigh, max",
        ),
        (vec!["--title", "Two", "--priority", "x"], "whole number"),
        (vec!["--title", "Two", "--jira", "nope"], "issue key"),
        (vec!["--title", "Two", "--after", "Bad Key"], "card keys"),
        (vec!["--title", "!!!"], "pass --key"),
        (vec!["--title", " ", "--key", "k"], "needs a title"),
        (vec!["--repo", "r", "--key", "k"], "needs a title"),
    ] {
        let mut a = vec!["card", "new", "p"];
        a.extend(args);
        let e = err(&squad(&root, &a));
        assert!(e.contains(why), "{why}: {e}");
    }
    let e = err(&squad(&root, &["card", "new", "nope", "--title", "x"]));
    assert!(e.contains("no project nope"), "{e}");
    let left: Vec<String> = fs::read_dir(state(&root, "cards"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        left.iter().filter(|n| n.ends_with(".md")).count(),
        1,
        "{left:?}"
    );
    fs::write(state(&root, "workers/old.json"), "{\"status\": \"done\"}").unwrap_or_else(|_| {
        fs::create_dir_all(state(&root, "workers")).unwrap();
        fs::write(state(&root, "workers/old.json"), "{\"status\": \"done\"}").unwrap();
    });
    let e = err(&squad(
        &root,
        &["card", "new", "p", "--title", "Old", "--key", "old"],
    ));
    assert!(e.contains("is taken"), "{e}");
}

const RAW: &str = "---\n# a comment line\ntitle: Old title\nrepo: app\ncustom_key:   spaced  value \nafter: x\nrepo: dup\n---\nBody line\n---\nrule\n";

#[test]
fn edit_changes_only_the_given_fields_and_keeps_every_other_byte() {
    let root = tmp("edit");
    fs::create_dir_all(state(&root, "cards")).unwrap();
    fs::write(state(&root, "cards/c.md"), RAW).unwrap();
    let v = ok(&squad(
        &root,
        &[
            "card",
            "edit",
            "p",
            "c",
            "--title",
            "New title",
            "--effort",
            "max",
            "--after",
            "",
            "--json",
        ],
    ));
    assert_eq!(field(&v, "title"), "New title");
    assert_eq!(field(&v, "effort"), "max");
    let md = fs::read_to_string(state(&root, "cards/c.md")).unwrap();
    assert_eq!(
        md,
        "---\n# a comment line\ntitle: New title\nrepo: app\ncustom_key:   spaced  value \nrepo: dup\neffort: max\n---\nBody line\n---\nrule\n"
    );
    let v = ok(&squad_in(
        &root,
        &["card", "edit", "p", "c", "--body-file", "-", "--json"],
        "new body",
    ));
    assert_eq!(v.get("body").and_then(Value::as_str), Some("new body\n"));
    let md = fs::read_to_string(state(&root, "cards/c.md")).unwrap();
    assert!(
        md.starts_with("---\n# a comment line\ntitle: New title\n"),
        "{md}"
    );
    assert!(md.ends_with("---\nnew body\n"), "{md}");
}

#[test]
fn edit_refuses_a_missing_card_no_change_a_bad_value_and_a_blank_title() {
    let root = tmp("editbad");
    fs::create_dir_all(state(&root, "cards")).unwrap();
    fs::write(state(&root, "cards/c.md"), RAW).unwrap();
    assert!(err(&squad(
        &root,
        &["card", "edit", "p", "nope", "--title", "x"]
    ))
    .contains("no p/cards/nope.md"));
    assert!(err(&squad(&root, &["card", "edit", "p", "c"])).contains("nothing to change"));
    assert!(err(&squad(&root, &["card", "edit", "p", "c", "--effort", "x"])).contains("one of"));
    assert!(
        err(&squad(&root, &["card", "edit", "p", "c", "--title", ""])).contains("needs a title")
    );
    assert_eq!(fs::read_to_string(state(&root, "cards/c.md")).unwrap(), RAW);
}

#[test]
fn edit_archive_and_rm_refuse_a_card_whose_worker_is_running() {
    let root = tmp("running");
    fs::create_dir_all(state(&root, "cards")).unwrap();
    fs::create_dir_all(state(&root, "workers")).unwrap();
    fs::write(state(&root, "cards/c.md"), RAW).unwrap();
    fs::write(state(&root, "workers/c.json"), "{\"status\": \"running\"}").unwrap();
    for a in [
        vec!["edit", "p", "c", "--title", "x"],
        vec!["archive", "p", "c"],
        vec!["rm", "p", "c"],
    ] {
        let mut args = vec!["card"];
        args.extend(&a);
        let e = err(&squad(&root, &args));
        assert!(e.contains("worker that is running"), "{a:?}: {e}");
    }
    assert_eq!(fs::read_to_string(state(&root, "cards/c.md")).unwrap(), RAW);
    fs::write(state(&root, "workers/c.json"), "{\"status\": \"done\"}").unwrap();
    ok(&squad(
        &root,
        &["card", "edit", "p", "c", "--priority", "1", "--json"],
    ));
}

#[test]
fn archive_moves_the_card_out_of_the_queue_and_list_and_show_still_read_it() {
    let root = tmp("archive");
    ok(&squad(
        &root,
        &[
            "card", "new", "p", "--title", "Keep me", "--repo", "app", "--json",
        ],
    ));
    ok(&squad(
        &root,
        &[
            "card", "new", "p", "--title", "Live one", "--repo", "app", "--json",
        ],
    ));
    let v = ok(&squad(
        &root,
        &["card", "archive", "p", "keep-me", "--json"],
    ));
    assert_eq!(v.get("archived"), Some(&Value::Bool(true)));
    assert_eq!(
        v.get("path").and_then(Value::as_str),
        Some("p/cards/archive/keep-me.md")
    );
    assert!(!state(&root, "cards/keep-me.md").exists());
    let q = String::from_utf8_lossy(&squad(&root, &["queue", "--json"]).stdout).into_owned();
    assert!(!q.contains("keep-me"), "{q}");
    let keys = |args: &[&str]| -> Vec<(String, bool)> {
        let v = ok(&squad(&root, args));
        let Some(Value::Arr(cs)) = v.get("cards") else {
            panic!("{v:?}")
        };
        cs.iter()
            .map(|c| {
                (
                    c.get("key").and_then(Value::as_str).unwrap().to_string(),
                    c.get("archived") == Some(&Value::Bool(true)),
                )
            })
            .collect()
    };
    assert_eq!(
        keys(&["card", "list", "p", "--json"]),
        vec![("live-one".to_string(), false)]
    );
    assert_eq!(
        keys(&["card", "list", "p", "--archived", "--json"]),
        vec![("keep-me".to_string(), true)]
    );
    assert_eq!(keys(&["card", "list", "p", "--all", "--json"]).len(), 2);
    let shown = ok(&squad(&root, &["card", "show", "p", "keep-me", "--json"]));
    assert_eq!(shown.get("archived"), Some(&Value::Bool(true)));
    assert_eq!(field(&shown, "title"), "Keep me");
    assert!(err(&squad(
        &root,
        &["card", "edit", "p", "keep-me", "--title", "x"]
    ))
    .contains("it is archived"));
    assert!(err(&squad(&root, &["card", "new", "p", "--title", "Keep me"])).contains("is taken"));
    assert!(
        err(&squad(&root, &["card", "archive", "p", "keep-me"])).contains("no p/cards/keep-me.md")
    );
    let text =
        String::from_utf8_lossy(&squad(&root, &["card", "list", "p", "--all"]).stdout).into_owned();
    assert_eq!(text, "live-one: Live one\nkeep-me (archived): Keep me\n");
}

#[test]
fn rm_deletes_a_live_or_archived_card_and_refuses_a_missing_one() {
    let root = tmp("rm");
    ok(&squad(
        &root,
        &["card", "new", "p", "--title", "A", "--json"],
    ));
    ok(&squad(
        &root,
        &["card", "new", "p", "--title", "B", "--json"],
    ));
    ok(&squad(&root, &["card", "archive", "p", "b", "--json"]));
    let v = ok(&squad(&root, &["card", "rm", "p", "a", "--json"]));
    assert_eq!(v.get("removed"), Some(&Value::Bool(true)));
    assert!(!state(&root, "cards/a.md").exists());
    let v = ok(&squad(&root, &["card", "rm", "p", "b", "--json"]));
    assert_eq!(v.get("archived"), Some(&Value::Bool(true)));
    assert!(!state(&root, "cards/archive/b.md").exists());
    assert!(err(&squad(&root, &["card", "rm", "p", "b"])).contains("no card p/b"));
}

#[test]
fn usage_errors_exit_2() {
    let root = tmp("usage");
    for a in [
        vec!["card"],
        vec!["card", "new"],
        vec!["card", "edit", "p"],
        vec!["card", "new", "p", "--bogus", "1"],
        vec!["card", "new", "p", "--title"],
    ] {
        assert_eq!(squad(&root, &a).status.code(), Some(2), "{a:?}");
    }
}

#[test]
fn the_catalog_lists_the_card_command() {
    let root = tmp("catalog");
    let v = ok(&squad(&root, &["commands", "--json"]));
    let Value::Arr(list) = v else { panic!() };
    let names: Vec<&str> = list
        .iter()
        .filter_map(|c| c.get("name").and_then(Value::as_str))
        .collect();
    assert!(names.contains(&"card"), "{names:?}");
}

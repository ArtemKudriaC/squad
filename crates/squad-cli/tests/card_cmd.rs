use squad_core::json::{parse, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-card-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::write(d.join(".claude/squad/p/SQUAD.md"), "# p\n").unwrap();
    d
}

/// Runs squad detached from this process tree (stdin from a file), so no `claude` ancestor makes the caller look
/// like an agent.
fn squad_in(root: &Path, args: &[&str], stdin: &str) -> Output {
    run(root, args, stdin, &[])
}

fn run(root: &Path, args: &[&str], stdin: &str, extra: &[&str]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let t = root.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    fs::write(t.join("in"), stdin).unwrap();
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" <\"$T/in\" >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .arg(format!("SQUAD_ROOT={}", root.display()))
        .arg(format!("HOME={}", root.display()))
        .arg("SQUAD_NOW=2026-12-03T12:00:00Z")
        .args(extra)
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env_clear()
        .env("T", &t)
        .env("PATH", "/usr/bin:/bin")
        .status()
        .unwrap();
    assert!(started.success());
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !t.join("rc").is_file() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let code: i32 = fs::read_to_string(t.join("rc"))
        .unwrap_or_default()
        .trim()
        .parse()
        .unwrap_or(255);
    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: fs::read(t.join("out")).unwrap_or_default(),
        stderr: fs::read(t.join("err")).unwrap_or_default(),
    }
}

fn as_agent(root: &Path, args: &[&str]) -> Output {
    run(root, args, "", &["CLAUDECODE=1"])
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
            "--body-file",
            "-",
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
    assert_eq!(queued(&root), vec!["live-one"]);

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

/// The keys the engine's status lists for a project: cards waiting to start and workers.
fn queued(root: &Path) -> Vec<String> {
    let v = ok(&squad(root, &["status", "p", "--json"]));
    let Some(Value::Arr(rows)) = v.get("workers") else {
        panic!("{v:?}")
    };
    let mut keys: Vec<String> = rows
        .iter()
        .filter_map(|r| r.get("key").and_then(Value::as_str).map(String::from))
        .collect();
    keys.sort();
    keys
}

fn worker(root: &Path, key: &str, status: &str) {
    fs::create_dir_all(state(root, "workers")).unwrap();
    fs::write(
        state(root, &format!("workers/{key}.json")),
        format!("{{\"status\": \"{status}\"}}"),
    )
    .unwrap();
}

fn card_file(root: &Path, key: &str, extra: &str) {
    fs::create_dir_all(state(root, "cards")).unwrap();
    fs::write(
        state(root, &format!("cards/{key}.md")),
        format!("---\ntitle: {key}\nrepo: r\n{extra}---\nbody\n"),
    )
    .unwrap();
}

#[test]
fn a_directory_that_is_not_a_project_is_refused_and_left_alone() {
    let root = tmp("notproject");
    fs::create_dir_all(root.join(".claude/squad/runs")).unwrap();
    let e = err(&squad(&root, &["card", "new", "runs", "--title", "x"]));
    assert!(e.contains("no project runs"), "{e}");
    assert!(!root.join(".claude/squad/runs/cards").exists());
    for sub in ["list", "show", "edit", "archive", "rm"] {
        let mut a = vec!["card", sub, "runs"];
        if sub != "list" {
            a.push("k");
        }
        if sub == "edit" {
            a.extend(["--title", "t"]);
        }
        assert!(err(&squad(&root, &a)).contains("no project runs"), "{sub}");
    }
}

#[test]
fn after_takes_a_key_or_a_project_slash_key() {
    let root = tmp("after");
    let v = ok(&squad(
        &root,
        &[
            "card",
            "new",
            "p",
            "--title",
            "A",
            "--after",
            "x, other/y-1",
            "--json",
        ],
    ));
    assert_eq!(field(&v, "after"), "x, other/y-1");
    for bad in ["a:b", "other/", "/y", "Other/y", "a/b/c"] {
        let e = err(&squad(
            &root,
            &["card", "new", "p", "--title", "B", "--after", bad],
        ));
        assert!(e.contains("after:"), "{bad}: {e}");
    }
}

#[test]
fn stdin_is_read_only_for_body_file_dash_and_an_open_pipe_does_not_hang() {
    let root = tmp("stdin");
    let mut child = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["card", "new", "p", "--title", "Open pipe", "--json"])
        .env("SQUAD_ROOT", &root)
        .env("HOME", &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let held = child.stdin.take().unwrap();
    let start = std::time::Instant::now();
    let done = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break Some(st);
        }
        if start.elapsed().as_secs() > 20 {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    drop(held);
    assert!(
        done.is_some_and(|s| s.success()),
        "squad card new waited on stdin"
    );
    let md = fs::read_to_string(state(&root, "cards/open-pipe.md")).unwrap();
    assert_eq!(md, "---\ntitle: Open pipe\n---\n");
    let v = ok(&squad_in(
        &root,
        &[
            "card",
            "new",
            "p",
            "--title",
            "Piped",
            "--body-file",
            "-",
            "--json",
        ],
        "from stdin",
    ));
    assert_eq!(v.get("body").and_then(Value::as_str), Some("from stdin\n"));
}

#[test]
fn archive_and_rm_refuse_a_worker_that_can_still_move_and_allow_a_final_one() {
    let root = tmp("final");
    for st in [
        "waits_owner",
        "needs_owner",
        "failed",
        "stalled",
        "interrupted",
        "unmet",
        "verified",
        "queued",
        "stopped",
        "running",
    ] {
        card_file(&root, "c", "");
        worker(&root, "c", st);
        for sub in ["archive", "rm"] {
            let e = err(&squad(&root, &["card", sub, "p", "c"]));
            assert!(
                e.contains(&format!("worker that is {st}")),
                "{sub} {st}: {e}"
            );
        }
        assert!(state(&root, "cards/c.md").exists(), "{st}");
    }
    worker(&root, "c", "failed");
    ok(&squad(
        &root,
        &["card", "edit", "p", "c", "--priority", "2", "--json"],
    ));
    for st in ["done", "cancelled"] {
        worker(&root, "c", st);
        ok(&squad(&root, &["card", "archive", "p", "c", "--json"]));
        assert!(state(&root, "cards/archive/c.md").exists());
        fs::rename(
            state(&root, "cards/archive/c.md"),
            state(&root, "cards/c.md"),
        )
        .unwrap();
        ok(&squad(&root, &["card", "rm", "p", "c", "--json"]));
        card_file(&root, "c", "");
    }
}

#[test]
fn a_card_that_has_not_run_and_is_named_in_after_stays() {
    let root = tmp("deps");
    card_file(&root, "base", "");
    card_file(&root, "next", "after: base\n");
    for sub in ["archive", "rm"] {
        let e = err(&squad(&root, &["card", sub, "p", "base"]));
        assert!(e.contains("p/next") && e.contains("after:"), "{e}");
    }
    fs::create_dir_all(root.join(".claude/squad/q/cards")).unwrap();
    fs::write(root.join(".claude/squad/q/SQUAD.md"), "q\n").unwrap();
    fs::write(
        root.join(".claude/squad/q/cards/far.md"),
        "---\ntitle: far\nafter: p/base\n---\n",
    )
    .unwrap();
    fs::remove_file(state(&root, "cards/next.md")).unwrap();
    assert!(err(&squad(&root, &["card", "rm", "p", "base"])).contains("q/far"));
    worker(&root, "base", "done");
    ok(&squad(&root, &["card", "archive", "p", "base", "--json"]));
    assert!(state(&root, "cards/archive/base.md").exists());
}

#[test]
fn rm_removes_the_events_log_and_new_refuses_a_key_with_one() {
    let root = tmp("events");
    ok(&squad(
        &root,
        &["card", "new", "p", "--title", "Ev", "--json"],
    ));
    let log = state(&root, "cards/ev.events.jsonl");
    fs::write(&log, "{}\n").unwrap();
    ok(&squad(&root, &["card", "rm", "p", "ev", "--json"]));
    assert!(!log.exists());
    fs::write(&log, "{}\n").unwrap();
    let e = err(&squad(&root, &["card", "new", "p", "--title", "Ev"]));
    assert!(e.contains("is taken"), "{e}");
}

#[test]
fn edit_and_archive_refuse_a_card_that_is_not_utf8_and_leave_it() {
    let root = tmp("utf8");
    fs::create_dir_all(state(&root, "cards")).unwrap();
    let raw: &[u8] = b"---\ntitle: t\n---\nbad \xff byte\n";
    fs::write(state(&root, "cards/c.md"), raw).unwrap();
    for a in [
        vec!["edit", "p", "c", "--priority", "1"],
        vec!["archive", "p", "c"],
    ] {
        let mut args = vec!["card"];
        args.extend(&a);
        assert!(err(&squad(&root, &args)).contains("not UTF-8"), "{a:?}");
    }
    assert_eq!(fs::read(state(&root, "cards/c.md")).unwrap(), raw);
}

#[test]
fn a_blank_value_is_a_drop_not_a_blank_field() {
    let root = tmp("blank");
    let v = ok(&squad(
        &root,
        &[
            "card", "new", "p", "--title", "  T  ", "--repo", " ", "--json",
        ],
    ));
    assert_eq!(field(&v, "title"), "T");
    assert!(v.get("fields").and_then(|f| f.get("repo")).is_none());
    ok(&squad(
        &root,
        &["card", "edit", "p", "t", "--repo", "r", "--json"],
    ));
    let v = ok(&squad(
        &root,
        &["card", "edit", "p", "t", "--repo", "   ", "--json"],
    ));
    assert!(v.get("fields").and_then(|f| f.get("repo")).is_none());
    assert_eq!(
        fs::read_to_string(state(&root, "cards/t.md")).unwrap(),
        "---\ntitle: T\n---\n"
    );
}

#[test]
fn card_changes_wait_for_the_project_run_lock_that_tick_takes() {
    let root = tmp("locks");
    card_file(&root, "c", "");
    let lock = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state(&root, "run.lock"))
        .unwrap();
    lock.lock().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["card", "edit", "p", "c", "--priority", "1"])
        .env("SQUAD_ROOT", &root)
        .env("HOME", &root)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(
        child.try_wait().unwrap().is_none(),
        "ran without the run lock"
    );
    assert!(!fs::read_to_string(state(&root, "cards/c.md"))
        .unwrap()
        .contains("priority"));
    drop(lock);
    assert!(child.wait().unwrap().success());
    assert!(!state(&root, "cards.lock").exists());
    assert!(fs::read_to_string(state(&root, "cards/c.md"))
        .unwrap()
        .contains("priority: 1"));
}

#[test]
fn an_agent_may_not_rm_and_may_not_edit_or_archive_a_card_with_a_worker_record() {
    let root = tmp("agent");
    card_file(&root, "c", "");
    card_file(&root, "d", "");
    // without a worker record a lead's agent still writes cards
    ok(&as_agent(
        &root,
        &["card", "edit", "p", "c", "--priority", "2", "--json"],
    ));
    ok(&as_agent(&root, &["card", "archive", "p", "c", "--json"]));
    // rm is the owner's, with or without a record
    let e = err(&as_agent(&root, &["card", "rm", "p", "d"]));
    assert!(e.contains("only the owner removes"), "{e}");
    for status in ["running", "done", "failed"] {
        worker(&root, "d", status);
        let before = fs::read_to_string(state(&root, "cards/d.md")).unwrap();
        for a in [
            vec!["card", "edit", "p", "d", "--title", "x"],
            vec!["card", "archive", "p", "d"],
            vec!["card", "rm", "p", "d"],
        ] {
            let e = err(&as_agent(&root, &a));
            assert!(e.contains("an agent may not"), "{status} {a:?}: {e}");
        }
        assert_eq!(
            fs::read_to_string(state(&root, "cards/d.md")).unwrap(),
            before
        );
    }
    worker(&root, "d", "done");
    ok(&squad(&root, &["card", "rm", "p", "d", "--json"]));
    assert!(!state(&root, "cards/d.md").exists());
}

#[test]
fn a_value_with_any_control_character_is_refused() {
    let root = tmp("control");
    for bad in ["a\u{1b}[2Jb", "a\u{7}b", "a\tb", "a\u{8}b"] {
        let e = err(&squad(
            &root,
            &["card", "new", "p", "--title", "ok", "--repo", bad],
        ));
        assert!(e.contains("repo: no control characters"), "{bad:?}: {e}");
    }
    assert!(!state(&root, "cards").join("ok.md").exists());
}

#[test]
fn the_plain_output_of_list_and_show_strips_terminal_control_characters() {
    let root = tmp("plain");
    fs::create_dir_all(state(&root, "cards")).unwrap();
    fs::write(
        state(&root, "cards/c.md"),
        "---\ntitle: evil \u{1b}[2Jtitle\u{7}\nrepo: r\n---\nbody\n",
    )
    .unwrap();
    let list = String::from_utf8_lossy(&squad(&root, &["card", "list", "p"]).stdout).into_owned();
    assert!(
        list.contains("evil [2Jtitle") && !list.contains('\u{1b}') && !list.contains('\u{7}'),
        "{list:?}"
    );
    let show =
        String::from_utf8_lossy(&squad(&root, &["card", "show", "p", "c"]).stdout).into_owned();
    assert!(!show.contains('\u{1b}'), "{show:?}");
    let json = String::from_utf8_lossy(&squad(&root, &["card", "show", "p", "c", "--json"]).stdout)
        .into_owned();
    assert!(json.contains("evil"), "json keeps its own escaping: {json}");
}

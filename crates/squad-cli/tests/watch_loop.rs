mod common;

use squad_core::json::{parse, Value};
use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-loop-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn command(exe: &Path, root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(exe);
    c.args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_WATCH_SEC", "1")
        .env("SQUAD_LOAD_MAX", "1000")
        .env("TZ", "UTC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_FORGE_COMMAND")
        .env_remove("SQUAD_NOW");
    c
}

fn squad(root: &Path, args: &[&str]) -> Output {
    command(Path::new(env!("CARGO_BIN_EXE_squad")), root, args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn status(root: &Path, key: &str) -> String {
    fs::read_to_string(root.join(format!(".claude/squad/p/workers/{key}.json")))
        .ok()
        .and_then(|t| parse(&t).ok())
        .and_then(|w| w.get("status").and_then(Value::as_str).map(String::from))
        .unwrap_or_default()
}

fn until(secs: u64, mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    done()
}

fn kill(pid: &str) {
    let _ = Command::new("kill")
        .arg(pid.trim())
        .stderr(Stdio::null())
        .status();
}

fn alive(pid: u32) -> bool {
    Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

const SLEEPER: &str = "#!/bin/sh\nexec sleep 60\n";

fn project(root: &Path) {
    put(
        root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(
        root,
        ".claude/squad/p/applied/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/work, \"{key}\"]\n",
    );
    put(root, "bin/work", SLEEPER);
    fs::set_permissions(root.join("bin/work"), fs::Permissions::from_mode(0o755)).unwrap();
    for k in ["a", "b"] {
        put(
            root,
            &format!(".claude/squad/p/cards/{k}.md"),
            &format!("---\ntitle: Card {k}\nrepo: app\ntouches: src/**\n---\n{k}\n"),
        );
    }
}

fn pid_of(root: &Path, key: &str) -> String {
    let t = fs::read_to_string(root.join(format!(".claude/squad/p/workers/{key}.json")))
        .unwrap_or_default();
    parse(&t)
        .ok()
        .and_then(|w| w.get("pid").and_then(Value::as_f64))
        .map(|p| (p as i64).to_string())
        .unwrap_or_default()
}

#[test]
fn the_watcher_run_starts_starts_the_next_queued_card_once_the_hold_frees() {
    let root = tmp("run");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    project(&root);
    let o = squad(&root, &["run", "p", "a"]);
    assert!(
        out(&o).starts_with("started a (app)\nwatcher "),
        "{}",
        out(&o)
    );
    put(
        &root,
        ".claude/squad/p/workers/b.json",
        "{\"key\": \"b\", \"repo\": \"app\", \"status\": \"queued\", \"hold\": \"touches\", \"reason\": \"touches: src/** overlaps src/** of a in app; run it again when a leaves running\", \"queued_at\": \"2026-12-03T00:00:00Z\"}",
    );
    let batch = fs::read_to_string(root.join(".claude/squad/p/batches/1.json")).unwrap();
    assert!(
        !batch.contains("\"b\""),
        "b waits outside the batch, so only the tick starts it: {batch}"
    );
    let watcher = fs::read_to_string(root.join(".claude/squad/p/watch.pid")).unwrap();

    let a = pid_of(&root, "a");
    let o = command(
        Path::new(env!("CARGO_BIN_EXE_squad")),
        &root,
        &["end", "p", "a", "complete"],
    )
    .env("SQUAD_KEY", "a")
    .env("SQUAD_PROJECT", "p")
    .stdin(Stdio::null())
    .output()
    .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    kill(&a);

    let started = until(30, || status(&root, "b") == "running");
    let b = pid_of(&root, "b");
    kill(&b);
    kill(&watcher);
    assert!(started, "b is {}", status(&root, "b"));
    assert!(root.join(".claude/squad/p/queue.json").is_file());
    assert_eq!(
        fs::read_to_string(root.join(".claude/squad/p/watch.pid")).unwrap(),
        watcher,
        "no second watcher started"
    );
}

fn lines(child: &mut Child) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    let r = BufReader::new(child.stdout.take().unwrap());
    std::thread::spawn(move || {
        for l in r.lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    rx
}

#[test]
fn a_new_install_replaces_the_running_loop_in_place_with_the_same_arguments() {
    let root = tmp("exec");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    put(
        &root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(
        &root,
        ".claude/squad/p/schedules.json",
        "{\"items\": [{\"name\": \"later\", \"next\": \"2099-01-01T00:00:00Z\"}]}",
    );
    let exe = root.join("installed/squad");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_squad"), &exe).unwrap();

    let mut child = command(&exe, &root, &["watch", "p", "--loop"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let pid = child.id();
    put(&root, ".claude/squad/p/watch.pid", &format!("{pid}\n"));
    let rx = lines(&mut child);
    assert!(
        until(10, || root.join(".claude/squad/p/watch.json").is_file()),
        "the first pass did not finish"
    );
    std::thread::sleep(Duration::from_millis(1100));

    let next = root.join("installed/squad.new");
    fs::write(&next, "#!/bin/sh\necho \"new build $$ $*\"\n").unwrap();
    fs::set_permissions(&next, fs::Permissions::from_mode(0o755)).unwrap();
    fs::rename(&next, &exe).unwrap();

    let end = Instant::now() + Duration::from_secs(15);
    let mut marker = String::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(l) if l.starts_with("new build ") => {
                marker = l;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let ended = until(10, || child.try_wait().unwrap().is_some());
    if !ended {
        let _ = child.kill();
    }
    assert_eq!(marker, format!("new build {pid} watch p --loop"));
    assert!(ended && !alive(pid));
    assert_eq!(
        fs::read_to_string(root.join(".claude/squad/p/watch.pid")).unwrap(),
        format!("{pid}\n")
    );
}

#[test]
fn a_bad_tick_setting_in_the_loop_prints_the_tick_exit_and_still_watches() {
    let root = tmp("bad");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    let o = command(
        Path::new(env!("CARGO_BIN_EXE_squad")),
        &root,
        &["watch", "p", "--loop"],
    )
    .env("SQUAD_LOAD_MAX", "x")
    .stdin(Stdio::null())
    .output()
    .unwrap();
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(out(&o), "squad tick p: exit 1\n");
    assert!(root.join(".claude/squad/p/watch.json").is_file());
}

#[test]
fn the_watcher_squad_run_starts_is_gone_when_its_test_ends() {
    let root = tmp("leak");
    project(&root);
    let watchers = common::StopsWatchersOnDrop(root.clone());
    let o = squad(&root, &["run", "p", "a"]);
    assert!(out(&o).contains("\nwatcher "), "{}", out(&o));
    let seen = until(10, || !common::watchers_under(&root).is_empty());
    drop(watchers);
    kill(&pid_of(&root, "a"));
    assert!(seen, "the count sees the watcher squad run started");
    assert_eq!(common::watchers_under(&root), Vec::<u32>::new());
}

mod common;

use squad_adapters::pid_alive;
use squad_core::json::{parse, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-reap-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn script(root: &Path, rel: &str, body: &str) -> PathBuf {
    put(root, rel, &format!("#!/bin/sh\n{body}\n"));
    let f = root.join(rel);
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f
}

fn watch(exe: &Path, root: &Path) -> Child {
    Command::new(exe)
        .args(["watch", "p", "--loop"])
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_WATCH_SEC", "1")
        .env("SQUAD_LOAD_MAX", "1000")
        .env("SQUAD_MAIN_HEALTH", root.join("bin/fake-health"))
        .env("TZ", "UTC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_FORGE_COMMAND")
        .env_remove("SQUAD_NOW")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn kill_pid_in(root: &Path, rel: &str) {
    if let Ok(t) = fs::read_to_string(root.join(rel)) {
        let _ = Command::new("kill").arg(t.trim()).status();
    }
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

fn zombies_under(pid: u32) -> Vec<String> {
    let ps = Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid=,stat="])
        .output()
        .unwrap();
    String::from_utf8_lossy(&ps.stdout)
        .lines()
        .filter_map(|r| match r.split_whitespace().collect::<Vec<_>>()[..] {
            [p, pp, stat] if pp == pid.to_string() && stat.starts_with('Z') => Some(p.into()),
            _ => None,
        })
        .collect()
}

fn health_runs(root: &Path) -> usize {
    fs::read_to_string(root.join("health.log"))
        .map(|t| t.lines().count())
        .unwrap_or(0)
}

fn main_health_on_every_pass(root: &Path, health_tail: &str) {
    put(
        root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(
        root,
        ".claude/squad/p/workers/k.json",
        "{\"key\": \"k\", \"repo\": \"app\", \"status\": \"waits_owner\", \"waits_main\": true}",
    );
    let log = root.join("health.log");
    script(
        root,
        "bin/fake-health",
        &format!("echo run >> {}\n{health_tail}", log.display()),
    );
}

#[test]
fn two_watch_passes_start_main_health_twice_and_leave_no_zombie() {
    let root = tmp("twice");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    main_health_on_every_pass(&root, "");
    let child = watch(Path::new(env!("CARGO_BIN_EXE_squad")), &root);
    let pid = child.id();
    let twice = until(20, || health_runs(&root) >= 2);
    let clean = until(3, || zombies_under(pid).is_empty());
    let left = zombies_under(pid);
    stop(child);
    assert!(twice, "main-health ran {} times", health_runs(&root));
    assert!(clean, "zombie children of the watch: {left:?}");
}

#[test]
fn a_watch_that_replaced_itself_with_a_new_build_still_reaps_and_restarts_main_health() {
    let root = tmp("exec");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    main_health_on_every_pass(&root, "sleep 3");
    let exe = root.join("installed/squad");
    fs::create_dir_all(exe.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_squad"), &exe).unwrap();
    let child = watch(&exe, &root);
    let pid = child.id();
    assert!(
        until(10, || health_runs(&root) == 1),
        "main-health did not start"
    );
    let next = root.join("installed/squad.new");
    fs::copy(env!("CARGO_BIN_EXE_squad"), &next).unwrap();
    fs::rename(&next, &exe).unwrap();
    let again = until(25, || health_runs(&root) >= 2);
    let clean = until(5, || zombies_under(pid).is_empty());
    let left = zombies_under(pid);
    stop(child);
    kill_pid_in(&root, ".claude/squad/p/main-health.pid");
    assert!(
        again,
        "main-health ran {} times after the new build",
        health_runs(&root)
    );
    assert!(clean, "zombie children of the watch: {left:?}");
}

#[test]
fn pid_alive_is_false_for_a_zombie_and_true_for_a_running_process() {
    let mut ended = Command::new("/usr/bin/true").spawn().unwrap();
    let own = ended.id();
    let me = std::process::id();
    assert!(until(5, || zombies_under(me).contains(&own.to_string())));
    assert!(
        !pid_alive(own.into()),
        "our own zombie {own} counts as alive"
    );
    let _ = ended.wait();

    let child_ends_on_a_byte_after_the_shell_execs_sleep =
        "exec 3<&0; head -c 1 <&3 >/dev/null & echo $!; exec sleep 30";
    let mut parent = Command::new("/bin/sh")
        .args(["-c", child_ends_on_a_byte_after_the_shell_execs_sleep])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(parent.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let other: u32 = line.trim().parse().unwrap();
    let shell_now_sleep = until(5, || {
        Command::new("/bin/ps")
            .args(["-o", "comm=", "-p", &parent.id().to_string()])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().ends_with("sleep"))
    });
    let mut release_the_child = parent.stdin.take().unwrap();
    let _ = release_the_child.write_all(b"x");
    drop(release_the_child);
    let zombie = shell_now_sleep
        && until(5, || {
            zombies_under(parent.id()).contains(&other.to_string())
        });
    let other_alive = pid_alive(other.into());
    let parent_alive = pid_alive(parent.id().into());
    let _ = parent.kill();
    let _ = parent.wait();
    assert!(shell_now_sleep, "the shell did not exec sleep");
    assert!(zombie, "pid {other} did not become a zombie");
    assert!(
        !other_alive,
        "a zombie of another process {other} counts as alive"
    );
    assert!(parent_alive, "a running process counts as dead");
}

fn last_pass(root: &Path) -> Option<f64> {
    fs::read_to_string(root.join(".claude/squad/p/watch.json"))
        .ok()
        .and_then(|t| parse(&t).ok())
        .and_then(|w| w.get("_pass")?.get("wall")?.as_f64())
}

#[test]
fn a_main_health_that_still_runs_blocks_a_second_start() {
    let root = tmp("busy");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    main_health_on_every_pass(&root, "exec sleep 30");
    let child = watch(Path::new(env!("CARGO_BIN_EXE_squad")), &root);
    let started = until(10, || health_runs(&root) == 1);
    let mut passes = 0;
    for _ in 0..2 {
        let seen = last_pass(&root);
        if until(10, || last_pass(&root).is_some_and(|w| Some(w) > seen)) {
            passes += 1;
        }
    }
    let count = health_runs(&root);
    stop(child);
    kill_pid_in(&root, ".claude/squad/p/main-health.pid");
    assert!(started, "main-health did not start");
    assert_eq!(passes, 2, "the watch did not pass twice");
    assert_eq!(count, 1, "a second main-health started while the first ran");
}

fn record(root: &Path, key: &str) -> Value {
    fs::read_to_string(root.join(format!(".claude/squad/p/workers/{key}.json")))
        .ok()
        .and_then(|t| parse(&t).ok())
        .unwrap_or(Value::Null)
}

fn status(root: &Path, key: &str) -> String {
    record(root, key)
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

#[test]
fn a_worker_the_tick_started_is_reaped_and_judged_by_its_result() {
    let root = tmp("worker");
    let _watchers = common::StopsWatchersOnDrop(root.clone());
    main_health_on_every_pass(&root, "");
    for k in ["gone", "done"] {
        put(
            &root,
            &format!(".claude/squad/p/cards/{k}.md"),
            &format!("---\ntitle: {k}\nrepo: r\n---\nbody\n"),
        );
    }
    put(
        &root,
        ".claude/squad/p/queue.json",
        r#"[{"project": "p", "key": "gone", "priority": 0, "queued_at": "2026-12-03T00:00:00Z", "blocker": {"kind": "new", "text": ""}}, {"project": "p", "key": "done", "priority": 0, "queued_at": "2026-12-03T00:00:01Z", "blocker": {"kind": "new", "text": ""}}]"#,
    );
    let work = script(
        &root,
        "bin/work",
        "w=\"$SQUAD_ROOT/.claude/squad/p/workers/$SQUAD_KEY.json\"\n\
         if [ \"$SQUAD_KEY\" = done ]; then\n\
           n=0\n\
           until grep -q '\"pid\": [0-9]' \"$w\" || [ $n -ge 200 ]; do n=$((n+1)); sleep 0.05; done\n\
           sed 's/\"status\": \"running\"/\"status\": \"complete\"/' \"$w\" > \"$w.new\" && mv \"$w.new\" \"$w\"\n\
         fi\n\
         exit 0",
    );
    put(
        &root,
        ".claude/squad/p/applied/squad.yaml",
        &format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{}\", \"{{key}}\"]\n",
            work.display()
        ),
    );
    let child = watch(Path::new(env!("CARGO_BIN_EXE_squad")), &root);
    let pid = child.id();
    let judged = until(25, || {
        status(&root, "gone") == "failed" && status(&root, "done") == "complete"
    });
    let clean = until(3, || zombies_under(pid).is_empty());
    let left = zombies_under(pid);
    stop(child);
    assert!(
        judged,
        "gone is {:?}, done is {:?}",
        status(&root, "gone"),
        status(&root, "done")
    );
    let reason = record(&root, "gone")
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    assert!(reason.contains("without writing its result"), "{reason}");
    assert!(clean, "zombie children of the watch: {left:?}");
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "squad-pipeline-runner-{}-{name}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_TICK_SEC")
        .env_remove("SQUAD_FORGE_COMMAND");
    c.envs(env.iter().copied()).output().unwrap()
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn pipeline_in_work_runs(root: &Path, more: &str) {
    put(
        root,
        ".claude/squad/p/applied/squad.yaml",
        &format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline:\n    runs: work/runs\n{more}"
        ),
    );
}

fn queued(root: &Path, key: &str, meta: &str) {
    put(
        root,
        &format!(".claude/squad/p/cards/{key}.md"),
        &format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
    );
    put(
        root,
        ".claude/squad/p/queue.json",
        &format!(
            r#"[{{"project": "p", "key": "{key}", "priority": 0, "queued_at": "2026-12-03T00:00:00Z", "blocker": {{"kind": "new", "text": ""}}}}]"#
        ),
    );
}

fn script(root: &Path, name: &str, body: &str) -> String {
    let f = root.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f.to_string_lossy().into_owned()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn wait_for(f: &Path) -> String {
    let t = Instant::now();
    let line_done = || fs::read_to_string(f).is_ok_and(|s| s.ends_with('\n'));
    while !line_done() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::read_to_string(f).unwrap_or_default()
}

#[test]
fn the_tick_starts_the_pipeline_worker_and_logs_it_to_the_worker_log() {
    let root = tmp("worker");
    queued(&root, "k", "");
    let seen = root.join("seen");
    let cmd = script(
        &root,
        "go-work",
        &format!("echo \"$SQUAD_KEY $1 $2\" > {}; echo hello", seen.display()),
    );
    pipeline_in_work_runs(
        &root,
        &format!("    worker: [\"{cmd}\", \"{{card}}\", \"{{key}}\"]\n"),
    );
    let o = squad(&root, &["tick", "p"], &[]);
    assert_eq!(out(&o), "started k\n");
    let card = root.join(".claude/squad/p/cards/k.md");
    assert_eq!(wait_for(&seen), format!("k {} k\n", card.display()));
    let logs = root.join(".claude/squad/p/logs");
    assert_eq!(wait_for(&logs.join("k.worker.log")), "hello\n");
    assert_eq!(
        fs::read_link(logs.join("k.drain.log")).unwrap(),
        PathBuf::from("k.worker.log"),
        "the old name links to the worker log"
    );
    assert_eq!(
        fs::read_to_string(logs.join("k.drain.log")).unwrap(),
        "hello\n"
    );
}

#[test]
fn a_start_carries_an_old_drain_log_into_the_worker_log_and_links_the_old_name() {
    let root = tmp("old-log");
    queued(&root, "k", "");
    put(
        &root,
        ".claude/squad/p/logs/k.drain.log",
        "from an older squad\n",
    );
    let cmd = script(&root, "go-work", "echo hello");
    pipeline_in_work_runs(&root, &format!("    worker: [\"{cmd}\"]\n"));
    assert_eq!(out(&squad(&root, &["tick", "p"], &[])), "started k\n");
    let logs = root.join(".claude/squad/p/logs");
    let want = "from an older squad\nhello\n";
    let t = Instant::now();
    while fs::read_to_string(logs.join("k.worker.log")).unwrap_or_default() != want
        && t.elapsed() < Duration::from_secs(5)
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fs::read_to_string(logs.join("k.worker.log")).unwrap(), want);
    assert_eq!(fs::read_to_string(logs.join("k.drain.log")).unwrap(), want);
}

#[test]
fn a_named_lease_hook_reaches_the_worker_and_no_block_adds_nothing() {
    let root = tmp("lease-hook");
    queued(&root, "k", "");
    let seen = root.join("seen");
    let cmd = script(
        &root,
        "go-work",
        &format!("echo \"[$SQUAD_LEASE_HOOK]\" > {}", seen.display()),
    );
    pipeline_in_work_runs(
        &root,
        &format!("    worker: [\"{cmd}\"]\n    hooks:\n      lease: [my-lease, \"{{project}}\", \"{{key}}\"]\n"),
    );
    assert_eq!(out(&squad(&root, &["tick", "p"], &[])), "started k\n");
    assert_eq!(wait_for(&seen), "[my-lease p k]\n");

    let root = tmp("no-lease-hook");
    queued(&root, "k", "");
    let seen = root.join("seen");
    let cmd = script(
        &root,
        "go-work",
        &format!("echo \"[$SQUAD_LEASE_HOOK]\" > {}", seen.display()),
    );
    pipeline_in_work_runs(&root, &format!("    worker: [\"{cmd}\"]\n"));
    assert_eq!(out(&squad(&root, &["tick", "p"], &[])), "started k\n");
    assert_eq!(wait_for(&seen), "[]\n");
}

#[test]
fn the_tick_asks_the_pipeline_forge_about_a_merge_request_shipped_under_work_runs() {
    let root = tmp("forge");
    put(
        &root,
        ".claude/squad/p/workers/a.json",
        r#"{"status": "failed", "repo": "r", "task_id": "t-1"}"#,
    );
    put(
        &root,
        "work/runs/t-1/SHIPPED.json",
        r#"{"mr_url": "https://forge/mr/7"}"#,
    );
    queued(&root, "k", "after: a\n");
    let asked = root.join("asked");
    let forge = script(
        &root,
        "ask-forge",
        &format!(
            "cat > {}; echo '{{\"state\": \"merged\"}}'",
            asked.display()
        ),
    );
    pipeline_in_work_runs(&root, &format!("    forge: [\"{forge}\"]\n"));
    let o = squad(&root, &["tick", "p"], &[]);
    assert!(out(&o).starts_with("waiting k: start:"), "{}", out(&o));
    let ask = fs::read_to_string(&asked).unwrap_or_default();
    assert!(
        ask.contains(r#""op": "mr-state""#) && ask.contains(r#""url": "https://forge/mr/7""#),
        "{ask}"
    );
    let env_asked = root.join("env-asked");
    let other = script(
        &root,
        "env-forge",
        &format!(
            "cat > {}; echo '{{\"state\": \"merged\"}}'",
            env_asked.display()
        ),
    );
    squad(&root, &["tick", "p"], &[("SQUAD_FORGE_COMMAND", &other)]);
    assert!(env_asked.exists(), "SQUAD_FORGE_COMMAND still wins");
}

#[test]
fn a_requeued_card_reads_its_verdict_from_work_runs_before_it_resumes() {
    let root = tmp("queue");
    queued(&root, "k", "");
    put(
        &root,
        ".claude/squad/p/workers/k.json",
        r#"{"key": "k", "repo": "r", "status": "queued", "prior_status": "failed", "session": "s-1", "task_id": "t-2", "attempt": 1}"#,
    );
    put(
        &root,
        "work/runs/t-2/verdict.json",
        r#"{"overall": "unmet"}"#,
    );
    let seen = root.join("seen");
    let cmd = script(
        &root,
        "go-work",
        &format!("echo \"$*\" > {}", seen.display()),
    );
    pipeline_in_work_runs(&root, &format!("    worker: [\"{cmd}\", \"{{key}}\"]\n"));
    let o = squad(&root, &["tick", "p"], &[]);
    assert_eq!(out(&o), "started k\n");
    assert_eq!(
        wait_for(&seen),
        "k\n",
        "an unmet verdict is a real end, so no resume"
    );
}

#[test]
fn status_reads_a_finished_run_from_work_runs() {
    let root = tmp("status");
    put(
        &root,
        ".claude/squad/p/cards/w.md",
        "---\ntitle: the w card\nrepo: r\n---\nbody\n",
    );
    put(
        &root,
        ".claude/squad/p/workers/w.json",
        r#"{"key": "w", "repo": "r", "status": "done", "task_id": "t-1"}"#,
    );
    put(
        &root,
        "work/runs/t-1/STATE.md",
        "## behaviour\nexport has totals\n\n## assumptions\n- picked csv\n",
    );
    put(
        &root,
        "work/runs/t-1/verdict.json",
        r#"{"overall": "all-met"}"#,
    );
    pipeline_in_work_runs(&root, "");
    let o = squad(
        &root,
        &["status", "p"],
        &[
            ("SQUAD_NOW", "2026-12-03T12:00:00Z"),
            ("LAUNCH_AGENTS_DIR", "/nonexistent"),
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let events = fs::read_to_string(root.join(".claude/squad/p/cards/w.events.jsonl")).unwrap();
    let last = events.lines().last().unwrap();
    assert!(
        last.contains(r#""text": "export has totals""#)
            && last.contains(
                r#""data": {"verdict": "all-met", "decided": ["picked csv"], "mr": null}"#
            ),
        "{last}"
    );
}

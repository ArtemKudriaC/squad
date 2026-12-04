use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FIX: &str = "fix-main-r-abc1234";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-fixhold-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p/workers")).unwrap();
    let repo_inside_this_root = format!("{}/repo-r", d.file_name().unwrap().to_string_lossy());
    fs::create_dir_all(d.join("repos/r")).unwrap();
    fs::write(d.join("repos/r/PATH"), format!("{repo_inside_this_root}\n")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
        .env_remove("SQUAD_MACHINE");
    for k in ["SQUAD_TICK_SEC", "SQUAD_FORGE_COMMAND"] {
        c.env_remove(k);
    }
    c.output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn health(root: &Path, line: &str) {
    fs::create_dir_all(root.join("runs/.main-health")).unwrap();
    fs::write(root.join("runs/.main-health/r.jsonl"), format!("{line}\n")).unwrap();
}

fn worker(root: &Path, key: &str, json: &str) {
    fs::write(
        root.join(format!(".claude/squad/p/workers/{key}.json")),
        json,
    )
    .unwrap();
}

fn batched(root: &Path, key: &str) {
    let s = root.join(".claude/squad/p");
    fs::create_dir_all(s.join("cards")).unwrap();
    fs::create_dir_all(s.join("batches")).unwrap();
    fs::write(s.join("SQUAD.md"), "# squad: p\n\nrepos: r\n").unwrap();
    fs::write(
        s.join(format!("cards/{key}.md")),
        format!("---\ntitle: {key}\nrepo: r\ntests: T\nbehaviour: b\nuntouched: db/*\nevidence: default\nnot_verified: none\nwiki: none: q\n---\nbody\n"),
    )
    .unwrap();
    fs::write(
        s.join("batches/1.json"),
        format!(r#"{{"id": 1, "started": "2026-12-03T00:00:00Z", "keys": ["{key}"], "finished": null, "report": null}}"#),
    )
    .unwrap();
    worker(
        root,
        key,
        &format!(
            r#"{{"key": "{key}", "repo": "r", "status": "queued", "hold": "main", "reason": "main red at abc1234; {FIX} first"}}"#
        ),
    );
    let starter = script(root, "starter", "exit 0");
    fs::create_dir_all(s.join("applied")).unwrap();
    fs::write(
        s.join("applied/squad.yaml"),
        format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{starter}\"]\n"
        ),
    )
    .unwrap();
}

fn script(root: &Path, name: &str, body: &str) -> String {
    let f = root.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f.to_string_lossy().into_owned()
}

fn red_main_with_fix(status: &str) -> (PathBuf, String) {
    let root = tmp(status);
    health(
        &root,
        &format!(
            r#"{{"repo": "r", "sha": "abc1234abc1234", "red": true, "project": "p", "card": "{FIX}"}}"#
        ),
    );
    let live_pid = std::process::id();
    worker(
        &root,
        FIX,
        &format!(r#"{{"key": "{FIX}", "status": "{status}", "pid": {live_pid}}}"#),
    );
    batched(&root, "k");
    let o = out(&squad(&root, &["watch", "p"]));
    (root, o)
}

const STARTED: &str = "started k (r)\n";

#[test]
fn a_failed_or_needs_owner_fix_main_card_holds_no_card() {
    for s in ["failed", "needs_owner"] {
        assert_eq!(red_main_with_fix(s).1, STARTED, "{s}");
    }
}

#[test]
fn a_done_cancelled_or_stopped_fix_main_card_still_releases() {
    for s in ["done", "cancelled", "stopped"] {
        assert_eq!(red_main_with_fix(s).1, STARTED, "{s}");
    }
}

#[test]
fn a_queued_starting_or_running_fix_main_card_still_holds() {
    for s in ["queued", "starting", "running"] {
        let (root, o) = red_main_with_fix(s);
        assert_eq!(o, "", "{s}");
        let k = fs::read_to_string(root.join(".claude/squad/p/workers/k.json")).unwrap();
        assert!(
            k.contains(r#""status": "queued""#) && k.contains(r#""hold": "main""#),
            "{s}: {k}"
        );
    }
}

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn held_run(name: &str, row_sha: &str) -> (PathBuf, String) {
    let root = tmp(name);
    let repo = root.join("repo-r");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "c"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let sha = git(&repo, &["rev-parse", "HEAD"]);
    let row_sha = if row_sha.is_empty() { &sha } else { row_sha };
    health(
        &root,
        &format!(r#"{{"repo": "r", "sha": "{row_sha}", "red": false}}"#),
    );
    let runner = script(
        &root,
        "runner",
        "mkdir -p \"$2/runs/$4\" && echo '{\"mr_url\": \"https://forge/mr/9\"}' > \"$2/runs/$4/SHIPPED.json\"",
    );
    fs::create_dir_all(root.join(".claude/squad/p/applied")).unwrap();
    fs::write(
        root.join(".claude/squad/p/applied/squad.yaml"),
        format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{runner}\"]\n"
        ),
    )
    .unwrap();
    worker(
        &root,
        "h",
        r#"{"key": "h", "status": "waits_owner", "waits_main": "main is red", "repo": "r", "task_id": "t-9", "dispatch": "d0"}"#,
    );
    let o = out(&squad(&root, &["watch", "p"]));
    (root, o)
}

#[test]
fn a_green_row_for_the_current_sha_releases_a_held_run_to_ship() {
    let (root, o) = held_run("green-now", "");
    assert_eq!(
        o,
        "h: main is green again, shipped t-9 (https://forge/mr/9)\n"
    );
    let w = fs::read_to_string(root.join(".claude/squad/p/workers/h.json")).unwrap();
    assert!(!w.contains("waits_main"), "{w}");
}

#[test]
fn a_green_row_for_an_older_sha_releases_nothing() {
    let (root, o) = held_run("green-old", "0000000000000000000000000000000000000000");
    assert_eq!(o, "");
    let w = fs::read_to_string(root.join(".claude/squad/p/workers/h.json")).unwrap();
    assert!(w.contains("waits_main"), "{w}");
    assert!(!root.join("runs/t-9").exists());
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-tick-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_MACHINE");
    for k in ["SQUAD_TICK_SEC", "SQUAD_LOAD_MAX", "SQUAD_FORGE_COMMAND"] {
        c.env_remove(k);
    }
    c.envs(env.iter().copied()).output().unwrap()
}

fn queued(root: &Path, key: &str, meta: &str) {
    let s = root.join(".claude/squad/p");
    fs::create_dir_all(s.join("cards")).unwrap();
    fs::write(
        s.join(format!("cards/{key}.md")),
        format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
    )
    .unwrap();
    fs::write(
        s.join("queue.json"),
        format!(
            r#"[{{"project": "p", "key": "{key}", "priority": 0, "queued_at": "2026-12-03T00:00:00Z", "blocker": {{"kind": "new", "text": ""}}}}]"#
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

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn a_tick_on_an_empty_queue_prints_and_writes_nothing() {
    let root = tmp("empty");
    let o = squad(&root, &["tick", "p"], &[]);
    assert!(o.status.success());
    assert_eq!(out(&o), "");
    assert_eq!(
        fs::read_dir(root.join(".claude/squad/p")).unwrap().count(),
        0
    );
    assert!(!root.join(".claude/squad/slots.lock").exists());
}

#[test]
fn the_loop_interval_is_60_to_120_seconds() {
    let root = tmp("interval");
    for bad in ["59", "121", "x"] {
        let o = squad(&root, &["tick", "p", "--loop"], &[("SQUAD_TICK_SEC", bad)]);
        assert_eq!(o.status.code(), Some(1), "{bad}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("SQUAD_TICK_SEC"));
    }
    for bad in ["nan", "inf", "-1"] {
        let o = squad(&root, &["tick", "p"], &[("SQUAD_LOAD_MAX", bad)]);
        assert_eq!(o.status.code(), Some(1), "{bad}");
    }
    let o = squad(&root, &["tick", "p", "--every"], &[]);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn the_load_limit_has_an_env_override() {
    let root = tmp("load");
    queued(&root, "k", "");
    let o = squad(&root, &["tick", "p"], &[("SQUAD_LOAD_MAX", "0")]);
    assert!(
        out(&o).starts_with("waiting k: load: the 1-minute load average "),
        "{}",
        out(&o)
    );
}

#[test]
fn without_a_worker_command_the_card_stays_queued() {
    let root = tmp("no-command");
    queued(&root, "k", "");
    let o = squad(&root, &["tick", "p"], &[("SQUAD_LOAD_MAX", "1000")]);
    assert_eq!(
        out(&o),
        "waiting k: start: no worker command; set spec.worker.command in p/squad.yaml, then run squad apply p\n"
    );
}

#[test]
fn the_worker_command_gets_the_card_and_key() {
    let root = tmp("command");
    queued(&root, "k", "");
    let seen = root.join("seen");
    let cmd = script(
        &root,
        "worker",
        &format!(
            "echo \"$SQUAD_PROJECT $SQUAD_KEY $1 $2\" > {}",
            seen.display()
        ),
    );
    fs::create_dir_all(root.join(".claude/squad/p/applied")).unwrap();
    fs::write(
        root.join(".claude/squad/p/applied/squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{cmd}\", \"{{card}}\", \"{{key}}\"]\n"),
    )
    .unwrap();
    let o = squad(&root, &["tick", "p"], &[("SQUAD_LOAD_MAX", "1000")]);
    assert_eq!(out(&o), "started k\n");
    let t = Instant::now();
    let line_done = || fs::read_to_string(&seen).is_ok_and(|s| s.ends_with('\n'));
    while !line_done() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let card = root.join(".claude/squad/p/cards/k.md");
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        format!("p k {} k\n", card.display())
    );
}

#[test]
fn the_forge_adapter_and_the_shipped_record_count_a_merge() {
    let root = tmp("forge");
    let s = root.join(".claude/squad/p");
    fs::create_dir_all(s.join("workers")).unwrap();
    fs::write(
        s.join("workers/a.json"),
        r#"{"status": "failed", "repo": "r", "task_id": "t-1"}"#,
    )
    .unwrap();
    fs::create_dir_all(root.join("runs/t-1")).unwrap();
    fs::write(
        root.join("runs/t-1/SHIPPED.json"),
        r#"{"mr_url": "https://forge/mr/7"}"#,
    )
    .unwrap();
    queued(&root, "k", "after: a\n");
    let asked = root.join("asked");
    let forge = script(
        &root,
        "forge",
        &format!(
            "cat > {}; echo '{{\"state\": \"merged\"}}'",
            asked.display()
        ),
    );
    let o = squad(&root, &["tick", "p"], &[("SQUAD_LOAD_MAX", "1000")]);
    assert_eq!(
        out(&o),
        "waiting k: after: after a, which has not merged (failed)\n"
    );
    let o = squad(
        &root,
        &["tick", "p"],
        &[("SQUAD_LOAD_MAX", "1000"), ("SQUAD_FORGE_COMMAND", &forge)],
    );
    assert!(out(&o).starts_with("waiting k: start:"), "{}", out(&o));
    let ask = fs::read_to_string(&asked).unwrap();
    assert!(
        ask.contains(r#""op": "mr-state""#) && ask.contains(r#""url": "https://forge/mr/7""#),
        "{ask}"
    );
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-pass-edge-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn script(root: &Path, rel: &str, body: &str) -> String {
    put(root, rel, &format!("#!/bin/sh\n{body}\n"));
    let f = root.join(rel);
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f.to_string_lossy().into_owned()
}

fn command(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_WATCH_SEC", "1")
        .env("SQUAD_LOAD_MAX", "1000")
        .env("TZ", "UTC")
        .env_remove("SQUAD_PASS_TIMEOUT_SEC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_FORGE_COMMAND")
        .env_remove("SQUAD_NOW")
        .stdin(Stdio::null());
    c
}

fn applied(root: &Path, spec: &str) {
    put(
        root,
        ".claude/squad/p/squad.yaml",
        &format!("apiVersion: squad/v1\nkind: Squad\nspec:\n{spec}"),
    );
    let o = command(root, &["apply", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn alive(pid: &str) -> bool {
    Command::new("kill")
        .args(["-0", pid.trim()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_timeout_too_large_for_a_duration_falls_back_to_the_default() {
    let root = tmp("huge");
    let pass = script(&root, "bin/pass", "echo ran");
    applied(&root, &format!("  watch:\n    passCommand: [\"{pass}\"]\n"));
    let o = command(&root, &["watch", "p"])
        .env("SQUAD_PASS_TIMEOUT_SEC", "1e30")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(out(&o).lines().any(|l| l == "ran"), "{}", out(&o));
}

#[test]
fn a_timeout_also_stops_the_helpers_the_command_started() {
    let root = tmp("group");
    let helper = root.join("helper.pid");
    let pass = script(
        &root,
        "bin/pass",
        &format!("sleep 30 &\necho $! > {}\nwait", helper.display()),
    );
    applied(&root, &format!("  watch:\n    passCommand: [\"{pass}\"]\n"));
    let o = command(&root, &["watch", "p"])
        .env("SQUAD_PASS_TIMEOUT_SEC", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(o.success());
    let pid = fs::read_to_string(&helper).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while alive(&pid) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(&pid), "the helper {} still runs", pid.trim());
}

#[test]
fn an_empty_pass_command_is_no_pass_command() {
    let root = tmp("empty");
    put(
        &root,
        ".claude/squad/p/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  watch:\n    passCommand:\n",
    );
    let o = command(&root, &["validate", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = command(&root, &["apply", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = command(&root, &["watch", "p"]).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!out(&o).contains("pass command"), "{}", out(&o));
}

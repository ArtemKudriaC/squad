use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const NEW: &str = "1111111111111111111111111111111111111111";
const OLD: &str = "2222222222222222222222222222222222222222";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-update-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("bin")).unwrap();
    fs::create_dir_all(d.join("cargo")).unwrap();
    d
}

fn stub(root: &Path, name: &str, body: &str) {
    let f = root.join("bin").join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

/// git answers ls-remote with `head` (or fails when empty); cargo logs its argv and env.
fn setup(name: &str, head: &str, installed: Option<&str>) -> PathBuf {
    let root = tmp(name);
    let log = root.join("log");
    let git = if head.is_empty() {
        "exit 128".to_string()
    } else {
        format!(
            "echo \"git $*\" >> '{}'; printf '{head}\\tHEAD\\n'",
            log.display()
        )
    };
    stub(&root, "git", &git);
    stub(
        &root,
        "cargo",
        &format!(
            "echo \"cargo $* fetch-with-cli=$CARGO_NET_GIT_FETCH_WITH_CLI\" >> '{}'; echo building",
            log.display()
        ),
    );
    if let Some(sha) = installed {
        fs::write(
            root.join("cargo/.crates2.json"),
            format!("{{\"installs\":{{\"squad-cli 0.1.0 (git+https://example.org/squad#{sha})\":{{\"bins\":[\"squad\"]}}}}}}"),
        )
        .unwrap();
    }
    root
}

fn squad(root: &Path, args: &[&str], source_env: Option<&str>) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let t = root.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    let mut env = vec![
        format!("PATH={}", root.join("bin").display()),
        format!("CARGO_HOME={}", root.join("cargo").display()),
        format!("HOME={}", root.display()),
    ];
    env.extend(source_env.map(|s| format!("SQUAD_UPDATE_SOURCE={s}")));
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" </dev/null >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .args(env)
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

fn as_agent(root: &Path, args: &[&str], source_env: Option<&str>) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("PATH", root.join("bin"))
        .env("CARGO_HOME", root.join("cargo"))
        .env("HOME", root)
        .env("CLAUDECODE", "1")
        .env_remove("SQUAD_UPDATE_SOURCE");
    if let Some(s) = source_env {
        c.env("SQUAD_UPDATE_SOURCE", s);
    }
    c.output().unwrap()
}

fn log(root: &Path) -> String {
    fs::read_to_string(root.join("log")).unwrap_or_default()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn an_outdated_install_rebuilds_from_the_repository_with_the_system_git() {
    let root = setup("outdated", NEW, Some(OLD));
    let o = squad(&root, &["update"], None);
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(out(&o), "squad: updated to 1111111\n");
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("building"),
        "cargo's output goes to stderr"
    );
    assert!(
        l.contains("git ls-remote -- https://github.com/ArtemKudriaC/squad HEAD"),
        "{l}"
    );
    assert!(
        l.contains("cargo install --git=https://github.com/ArtemKudriaC/squad --locked --force squad-cli fetch-with-cli=true"),
        "{l}"
    );
}

#[test]
fn the_latest_install_runs_no_build() {
    let root = setup("current", NEW, Some(NEW));
    let o = squad(&root, &["update"], None);
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(out(&o), "squad: already at the latest, 1111111\n");
    assert!(!l.contains("cargo"), "{l}");
}

#[test]
fn a_path_install_counts_as_outdated_and_is_replaced() {
    let root = setup("path", NEW, None);
    let o = squad(&root, &["update", "--json"], None);
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(o.status.code(), Some(0));
    assert!(l.contains("cargo install"), "{l}");
    let Ok(Value::Obj(v)) = parse(&out(&o)) else {
        panic!("not json: {}", out(&o))
    };
    let get = |k: &str| v.iter().find(|(n, _)| n == k).map(|(_, x)| x.clone());
    assert_eq!(get("installed"), Some(Value::Null));
    assert_eq!(get("latest"), Some(Value::str(NEW)));
    assert_eq!(get("updated"), Some(Value::Bool(true)));
    assert_eq!(get("current"), Some(Value::Bool(true)));
}

#[test]
fn check_reports_without_building() {
    let root = setup("check", NEW, Some(OLD));
    let text = squad(&root, &["update", "--check"], None);
    let json = squad(&root, &["update", "--check", "--json"], None);
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        out(&text),
        "squad: 1111111 is available (installed: 2222222); run squad update\n"
    );
    assert!(!l.contains("cargo"), "{l}");
    assert_eq!(
        out(&json),
        format!("{{\"source\": \"https://github.com/ArtemKudriaC/squad\", \"installed\": \"{OLD}\", \"latest\": \"{NEW}\", \"current\": false, \"updated\": false}}\n")
    );
}

#[test]
fn source_flag_wins_over_the_env_and_the_env_over_the_default() {
    let root = setup("source", NEW, Some(OLD));
    squad(
        &root,
        &["update", "--check"],
        Some("git@example.org:me/squad.git"),
    );
    squad(
        &root,
        &[
            "update",
            "--check",
            "--source",
            "https://example.org/me/squad.git",
        ],
        Some("ignored"),
    );
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert!(
        l.contains("git ls-remote -- git@example.org:me/squad.git HEAD"),
        "{l}"
    );
    assert!(
        l.contains("git ls-remote -- https://example.org/me/squad.git HEAD"),
        "{l}"
    );
    assert!(!l.contains("ignored"), "{l}");
}

#[test]
fn the_default_falls_back_to_ssh_when_https_answers_nothing() {
    let root = setup("fallback", NEW, Some(OLD));
    stub(
        &root,
        "git",
        &format!(
            "echo \"git $*\" >> '{}'; case \"$3\" in https*) exit 128;; esac; printf '{NEW}\\tHEAD\\n'",
            root.join("log").display()
        ),
    );
    let o = squad(&root, &["update"], None);
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        l.contains("git ls-remote -- git@github.com:ArtemKudriaC/squad.git HEAD"),
        "{l}"
    );
    assert!(
        l.contains(
            "cargo install --git=ssh://git@github.com/ArtemKudriaC/squad.git --locked --force squad-cli"
        ),
        "{l}"
    );
}

#[test]
fn an_unreachable_repository_fails_and_a_bad_flag_is_usage() {
    let root = setup("unreachable", "", Some(OLD));
    let o = squad(&root, &["update"], None);
    let bad = squad(&root, &["update", "--now"], None);
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("found no commit"));
    assert!(!l.contains("cargo"), "{l}");
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn a_source_that_looks_like_an_option_or_a_local_path_never_reaches_git() {
    let root = setup("inject", NEW, Some(OLD));
    let pwned = root.join("pwned");
    let hostile = format!("--upload-pack=touch {}", pwned.display());
    let bad = [
        hostile.as_str(),
        "--upload-pack=x",
        "-oProxyCommand=x",
        "ext::sh -c touch% /x",
        "file:///tmp/x",
        "git@example.org:me/squad.git#branch",
        "git@example.org:me/squad.git?x=1",
        "/tmp/x.git",
        "../x",
        "https://exa mple.org/x",
        "https://example.org/x\ny",
        "https://",
        "git@host:-x",
        "",
    ];
    for source in bad {
        for args in [
            vec!["update", "--check", "--source", source],
            vec!["update", "--source", source],
        ] {
            if source.is_empty() {
                continue;
            }
            let o = squad(&root, &args, None);
            assert_eq!(
                o.status.code(),
                Some(1),
                "{source}: {}",
                String::from_utf8_lossy(&o.stderr)
            );
        }
        if !source.is_empty() {
            let o = squad(&root, &["update", "--check"], Some(source));
            assert_eq!(o.status.code(), Some(1), "env {source}");
        }
    }
    let l = log(&root);
    let made = pwned.exists();
    let _ = fs::remove_dir_all(&root);
    assert!(!made, "the hostile option ran");
    assert!(l.is_empty(), "git or cargo ran for a refused source: {l}");
}

#[test]
fn cargo_gets_a_git_at_host_source_as_an_ssh_url() {
    let root = setup("scp", NEW, Some(OLD));
    let o = squad(
        &root,
        &["update", "--source", "git@example.org:me/squad.git"],
        None,
    );
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
    assert!(
        l.contains("git ls-remote -- git@example.org:me/squad.git HEAD"),
        "{l}"
    );
    assert!(
        l.contains("cargo install --git=ssh://git@example.org/me/squad.git --locked"),
        "{l}"
    );
}

#[test]
fn git_is_told_the_source_comes_after_the_end_of_options() {
    let root = setup("dashdash", NEW, Some(OLD));
    squad(
        &root,
        &["update", "--source", "ssh://git@example.org/me/squad.git"],
        None,
    );
    let l = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert!(
        l.contains("git ls-remote -- ssh://git@example.org/me/squad.git HEAD"),
        "{l}"
    );
    assert!(
        l.contains("cargo install --git=ssh://git@example.org/me/squad.git --locked"),
        "{l}"
    );
}

#[test]
fn an_agent_may_only_check_the_default_source() {
    let root = setup("agent", NEW, Some(OLD));
    let ok = as_agent(&root, &["update", "--check"], None);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let before = log(&root);
    for (args, env) in [
        (vec!["update"], None),
        (
            vec!["update", "--check", "--source", "https://example.org/x"],
            None,
        ),
        (vec!["update", "--check"], Some("https://example.org/x")),
    ] {
        let o = as_agent(&root, &args, env);
        assert_eq!(o.status.code(), Some(1), "{args:?} {env:?}");
        assert!(String::from_utf8_lossy(&o.stderr).contains("an agent may only"));
    }
    let after = log(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(before, after, "a refused call ran nothing");
    assert!(!after.contains("cargo"), "{after}");
}

#[test]
fn a_default_source_that_failed_is_silent_when_another_one_answered() {
    let root = setup("quiet", NEW, Some(OLD));
    stub(
        &root,
        "git",
        &format!(
            "case \"$3\" in https*) echo 'fatal: could not read Username' >&2; exit 128;; esac; echo \"git $*\" >> '{}'; printf '{NEW}\\tHEAD\\n'",
            root.join("log").display()
        ),
    );
    let o = squad(&root, &["update", "--check"], None);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    stub(
        &root,
        "git",
        "echo 'fatal: could not read Username' >&2; exit 128",
    );
    let all = squad(&root, &["update", "--check"], None);
    let all_err = String::from_utf8_lossy(&all.stderr).into_owned();
    let _ = fs::remove_dir_all(&root);
    assert_eq!(o.status.code(), Some(0), "{err}");
    assert_eq!(err, "", "{err}");
    assert_eq!(all.status.code(), Some(1));
    assert!(
        all_err.contains("could not read Username") && all_err.contains("found no commit"),
        "{all_err}"
    );
}

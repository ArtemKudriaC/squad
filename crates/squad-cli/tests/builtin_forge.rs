//! The built-in pipeline opens the request with the forge CLI the origin names, as `squad ship` does.
use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const URL: &str = "https://forge.example/fx/7";
const NO_GLAB: &str = "ship stopped: origin is a GitLab repo but glab is not on PATH; install glab, then run the card again";

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    bin: PathBuf,
}

fn sh(dir: &Path, cmd: &str) {
    let o = Command::new("/bin/sh")
        .args(["-c", cmd])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{cmd}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn script(dir: &Path, name: &str, body: &str) {
    let f = dir.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn real(tool: &str) -> PathBuf {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())
}

/// A repo whose origin reads `origin`, served from a local bare repo, with a stub for each CLI in `clis`.
fn fixture(name: &str, origin: &str, clis: &[&str], extra_git: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-bforge-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin) = (dir.join("fx"), dir.join("bin"));
    for d in [&root, &bin, &dir.join("home"), &dir.join("log")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh"] {
        std::os::unix::fs::symlink(real(tool), bin.join(tool)).unwrap();
    }
    script(&bin, "claude", "echo done > done.txt");
    for cli in clis {
        script(
            &bin,
            cli,
            &format!("echo \"$*\" >> \"$FAKE_LOG/{cli}\"\necho {URL}"),
        );
    }
    let state = root.join(".claude/squad/fx");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::write(
        state.join("squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: fx\nspec:\n  pipeline: builtin\n  repos: [fx]\n  test:\n    command: [sh, -c, \"test -f done.txt\"]\n  worker:\n    jail: off\n",
    )
    .unwrap();
    fs::write(
        state.join("cards/add-done.md"),
        "---\ntitle: Add done.txt\nrepo: fx\n---\nAdd a file done.txt at the repo root.\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "fixture\n").unwrap();
    sh(&dir, "git init -q --bare -b main origin.git");
    sh(
        &root,
        &format!(
            "git init -q -b main && git config user.email fx@example.test && git config user.name fx {extra_git} \
             && git add -A && git commit -qm init && git remote add origin '{origin}' \
             && git config url.\"$PWD/../origin.git\".insteadOf '{origin}' \
             && git push -q origin main && git remote set-head origin main"
        ),
    );
    Fx { dir, root, bin }
}

fn squad(fx: &Fx, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(&fx.root)
        .env_clear()
        .env("PATH", &fx.bin)
        .env("HOME", fx.dir.join("home"))
        .env("SQUAD_ROOT", &fx.root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env("FAKE_LOG", fx.dir.join("log"))
        .output()
        .unwrap()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn run_card(fx: &Fx) -> Value {
    for args in [&["apply", "fx"][..], &["run", "fx", "add-done"]] {
        let o = squad(fx, args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    let wf = fx.root.join(".claude/squad/fx/workers/add-done.json");
    let read = || parse(&fs::read_to_string(&wf).unwrap_or_default()).unwrap_or(Value::Null);
    let t = Instant::now();
    while s(&read(), "status") == "running" && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Ok(pid) = fs::read_to_string(fx.root.join(".claude/squad/fx/watch.pid")) {
        let _ = Command::new("/bin/kill").arg(pid.trim()).status();
    }
    read()
}

fn called(fx: &Fx, cli: &str) -> String {
    fs::read_to_string(fx.dir.join("log").join(cli)).unwrap_or_default()
}

fn opens_with(name: &str, origin: &str, clis: &[&str], extra_git: &str, used: &str, create: &str) {
    let fx = fixture(name, origin, clis, extra_git);
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "mr_url"), URL);
    assert!(
        called(&fx, used).starts_with(create),
        "{}",
        called(&fx, used)
    );
    for other in clis.iter().filter(|c| **c != used) {
        assert_eq!(called(&fx, other), "", "{other} must not be called");
    }
}

#[test]
fn a_gitlab_origin_opens_a_merge_request_with_glab_though_gh_comes_first() {
    opens_with(
        "gl",
        "git@gitlab.com:group/repo.git",
        &["gh", "glab"],
        "",
        "glab",
        "mr create",
    );
}

#[test]
fn an_ssh_alias_with_gitlab_in_its_name_opens_a_merge_request_with_glab() {
    opens_with(
        "alias",
        "gitlab-acme:group/repo.git",
        &["gh", "glab"],
        "",
        "glab",
        "mr create",
    );
}

#[test]
fn a_host_alias_named_by_the_repo_forge_setting_uses_glab() {
    opens_with(
        "cfg",
        "work:group/repo.git",
        &["gh", "glab"],
        "&& git config squad.forge gitlab",
        "glab",
        "mr create",
    );
}

#[test]
fn a_github_origin_opens_a_pull_request_with_gh() {
    opens_with(
        "gh",
        "git@github.com:group/repo.git",
        &["gh", "glab"],
        "",
        "gh",
        "pr create",
    );
}

#[test]
fn an_unknown_host_falls_back_to_the_cli_on_path() {
    opens_with(
        "unknown",
        "git@git.example:group/repo.git",
        &["glab"],
        "",
        "glab",
        "mr create",
    );
}

#[test]
fn the_cli_the_origin_names_missing_ends_verified_naming_it_even_when_the_other_is_there() {
    let fx = fixture("missing", "git@gitlab.com:group/repo.git", &["gh"], "");
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert_eq!(s(&w, "reason"), NO_GLAB);
    assert_eq!(called(&fx, "gh"), "");
}

#[test]
fn merge_by_rules_on_a_gitlab_origin_uses_glab_for_the_whole_flow() {
    let fx = fixture(
        "merge",
        "git@gitlab.com:group/repo.git",
        &["gh", "glab"],
        "",
    );
    let state = fx.root.join(".claude/squad/fx");
    let yaml = fs::read_to_string(state.join("squad.yaml")).unwrap();
    fs::write(
        state.join("squad.yaml"),
        format!("{yaml}  ship:\n    merge: rules\n"),
    )
    .unwrap();
    fs::create_dir_all(state.join("repos")).unwrap();
    fs::write(
        state.join("repos/fx.yaml"),
        "merge:\n  owners: [group]\n  max_risk: low\n  ci_timeout_s: 1\n",
    )
    .unwrap();
    let w = run_card(&fx);
    assert_eq!(s(&w, "mr_url"), URL, "{w:?}");
    assert_eq!(called(&fx, "gh"), "", "gh must not be called");
    assert!(
        called(&fx, "glab").starts_with("mr create"),
        "{}",
        called(&fx, "glab")
    );
    assert!(
        called(&fx, "glab").contains("api --hostname gitlab.com"),
        "the merge step reads CI with glab"
    );
}

use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const PR_URL: &str = "https://forge.example/fx/pull/9";
const STEPS: &str = "verify:\n  - name: lint\n    run: pwd >> \"$FAKE_LOG/steps\"; test -f done.txt\n  - name: unit\n    run: pwd >> \"$FAKE_LOG/steps\"; test -f fixed.txt\n";

struct Fx {
    dir: PathBuf,
    brain: PathBuf,
    repo: PathBuf,
    bin: PathBuf,
}

fn sh(dir: &Path, cmd: &str) -> String {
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
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn script(dir: &Path, name: &str, body: &str) {
    let f = dir.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn commit_all(dir: &Path, origin: &Path) {
    let url = origin.display();
    sh(
        dir,
        &format!(
            "git init -q -b main && git config user.email fx@example.test && git config user.name fx \
             && git add -A && git commit -qm init && git remote add origin {url} && git push -q origin main \
             && git remote set-head origin main"
        ),
    );
}

fn fixture(name: &str, brain_name: &str, worktree: &str, repo: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-sibling-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (brain, repo_dir, bin) = (dir.join(brain_name), dir.join("zami-back"), dir.join("bin"));
    for d in [&brain, &repo_dir, &bin, &dir.join("home"), &dir.join("log")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh", "bash", "caffeinate"] {
        let found = sh(&dir, &format!("command -v {tool} || true"));
        if !found.is_empty() {
            std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
        }
    }
    script(
        &bin,
        "claude",
        "echo \"CALL $*\" >> \"$FAKE_LOG/calls\"\npwd >> \"$FAKE_LOG/claude\"\ncase \"$*\" in *--resume*) echo ok > fixed.txt;; *) echo done > done.txt;; esac",
    );
    script(
        &bin,
        "gh",
        &format!("pwd >> \"$FAKE_LOG/gh\"\necho {PR_URL}"),
    );
    let state = brain.join(".claude/squad/zami");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::create_dir_all(state.join("repos")).unwrap();
    fs::write(state.join("repos/zami-back.yaml"), STEPS).unwrap();
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: zami\nspec:\n  pipeline: builtin\n  repos: [{repo}]\n  test:\n    steps: repo\n    fixRounds: 2\n{worktree}  worker:\n    jail: off\n"),
    )
    .unwrap();
    fs::write(
        state.join("cards/add-done.md"),
        format!("---\ntitle: Add done.txt\nrepo: {repo}\n---\nAdd done.txt.\n"),
    )
    .unwrap();
    fs::write(brain.join("README.md"), "brain\n").unwrap();
    fs::write(repo_dir.join("README.md"), "back\n").unwrap();
    sh(
        &dir,
        "git init -q --bare brain.git && git init -q --bare back.git",
    );
    commit_all(&brain, &dir.join("brain.git"));
    if repo_dir != brain {
        commit_all(&repo_dir, &dir.join("back.git"));
    }
    Fx {
        dir,
        brain,
        repo: repo_dir,
        bin,
    }
}

fn squad(fx: &Fx, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(&fx.brain)
        .env_clear()
        .env("PATH", &fx.bin)
        .env("HOME", fx.dir.join("home"))
        .env("SQUAD_ROOT", &fx.brain)
        .env("SQUAD_LOAD_MAX", "1000")
        .env("FAKE_LOG", fx.dir.join("log"))
        .output()
        .unwrap()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn run_card(fx: &Fx) -> Value {
    let o = squad(fx, &["apply", "zami"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let o = squad(fx, &["run", "zami", "add-done"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let wf = fx.brain.join(".claude/squad/zami/workers/add-done.json");
    let read = || parse(&fs::read_to_string(&wf).unwrap_or_default()).unwrap_or(Value::Null);
    let t = Instant::now();
    while s(&read(), "status") == "running" && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Ok(pid) = fs::read_to_string(fx.brain.join(".claude/squad/zami/watch.pid")) {
        let _ = Command::new("/bin/kill").arg(pid.trim()).status();
    }
    read()
}

fn log(fx: &Fx, name: &str) -> String {
    fs::read_to_string(fx.dir.join("log").join(name)).unwrap_or_default()
}

fn real(p: &Path) -> String {
    fs::canonicalize(p).unwrap().display().to_string()
}

#[test]
fn a_card_in_a_sibling_repo_branches_checks_and_ships_there_with_fix_rounds() {
    let fx = fixture("sibling", "brain", "  worktree: repo\n", "zami-back");
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "mr_url"), PR_URL);
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(1.0));
    let task = s(&w, "task_id");
    let branch = format!("squad/{task}");

    assert_eq!(sh(&fx.repo, &format!("git show {branch}:done.txt")), "done");
    sh(
        &fx.dir,
        &format!("git --git-dir back.git show {branch}:fixed.txt"),
    );
    assert_eq!(sh(&fx.brain, "git branch --list 'squad/*'"), "");
    assert_eq!(
        sh(&fx.brain, "git rev-parse HEAD"),
        sh(&fx.brain, "git rev-parse origin/main")
    );

    let wt = real(&fx.brain.join("runs").join(&task)) + "/worktree";
    for name in ["claude", "steps", "gh"] {
        let seen = log(&fx, name);
        assert!(!seen.is_empty(), "no {name} log");
        assert!(
            seen.lines().all(|l| l == wt),
            "{name} ran in {seen:?}, not {wt}"
        );
    }
    let run = fx.brain.join("runs").join(&task);
    for f in ["verdict.json", "SHIPPED.json"] {
        assert!(run.join(f).is_file(), "{f} is not under the brain");
    }
    assert!(!fx.repo.join("runs").exists());
    let shipped = parse(&fs::read_to_string(run.join("SHIPPED.json")).unwrap()).unwrap();
    assert_eq!(s(&shipped, "branch"), branch);
}

#[test]
fn a_card_naming_a_repo_with_no_sibling_checkout_fails_naming_it_and_where_squad_looked() {
    let fx = fixture("missing", "brain", "  worktree: repo\n", "nowhere");
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    let why = s(&w, "reason");
    assert!(why.contains("repo nowhere: no git checkout at"), "{why}");
    assert!(why.contains("sibling folder of"), "{why}");
    assert_eq!(sh(&fx.brain, "git branch --list 'squad/*'"), "");
    assert_eq!(log(&fx, "claude"), "");
}

#[test]
fn a_repo_that_is_the_root_folder_stays_in_the_root() {
    let fx = fixture("root", "zami-back", "  worktree: repo\n", "zami-back");
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let branch = format!("squad/{}", s(&w, "task_id"));
    assert_eq!(
        sh(&fx.brain, &format!("git show {branch}:done.txt")),
        "done"
    );
}

#[test]
fn without_the_switch_a_sibling_repo_name_still_works_in_the_root() {
    let fx = fixture("off", "brain", "", "zami-back");
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let branch = format!("squad/{}", s(&w, "task_id"));
    assert_eq!(
        sh(&fx.brain, &format!("git show {branch}:done.txt")),
        "done"
    );
    assert_eq!(sh(&fx.repo, "git branch --list 'squad/*'"), "");
}

#[test]
fn validate_refuses_a_worktree_value_other_than_root_or_repo() {
    let fx = fixture("bad", "brain", "  worktree: sibling\n", "zami-back");
    let o = squad(&fx, &["validate", "zami"]);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        text.contains("spec.worktree is sibling, not root or repo"),
        "{text}"
    );
}

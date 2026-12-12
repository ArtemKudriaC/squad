use squad_core::json::{parse, Value};
use squad_core::schema::{self, Overall};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const PASSES: &str = r#"[sh, -c, "test -f done.txt"]"#;
const FAILS: &str = r#"[sh, -c, "echo early line; echo the last line; exit 3"]"#;
const PR_URL: &str = "https://forge.example/fx/pull/7";

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    bin: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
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

fn fixture_with_path_of(name: &str, test: &str, fakes: &[&str]) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-builtin-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin) = (dir.join("fx"), dir.join("bin"));
    for d in [&root, &bin, &dir.join("home"), &dir.join("log")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh"] {
        std::os::unix::fs::symlink(real(tool), bin.join(tool)).unwrap();
    }
    if fakes.contains(&"claude") {
        script(
            &bin,
            "claude",
            "echo \"$*\" > \"$FAKE_LOG/claude\"\npwd >> \"$FAKE_LOG/claude\"\necho done > done.txt",
        );
    }
    if fakes.contains(&"gh") {
        script(
            &bin,
            "gh",
            &format!(
                "echo \"$*\" >> \"$FAKE_LOG/gh\"\necho 'Creating pull request'\necho {PR_URL}"
            ),
        );
    }
    let state = root.join(".claude/squad/fx");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: fx\nspec:\n  pipeline: builtin\n  repos: [fx]\n  test:\n    command: {test}\n  worker:\n    jail: off\n"),
    )
    .unwrap();
    fs::write(
        state.join("cards/add-done.md"),
        "---\ntitle: Add done.txt at the repo root\nrepo: fx\n---\nAdd a file done.txt at the repo root.\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "fixture\n").unwrap();
    sh(&dir, "git init -q --bare origin.git");
    sh(
        &root,
        "git init -q -b main && git config user.email fx@example.test && git config user.name fx \
         && git add -A && git commit -qm init && git remote add origin \"$PWD/../origin.git\" && git push -q origin main",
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

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn run_card_and_stop_the_watcher(fx: &Fx) -> Value {
    ok(&squad(fx, &["apply", "fx"]));
    let out = ok(&squad(fx, &["run", "fx", "add-done"]));
    assert!(out.starts_with("started add-done (fx)"), "{out}");
    let wf = fx.root.join(".claude/squad/fx/workers/add-done.json");
    let read = || parse(&fs::read_to_string(&wf).unwrap_or_default()).unwrap_or(Value::Null);
    let settle = || {
        let t = Instant::now();
        while s(&read(), "status") == "running" && t.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    settle();
    if let Ok(pid) = fs::read_to_string(fx.root.join(".claude/squad/fx/watch.pid")) {
        let pid = pid.trim();
        let _ = Command::new("/bin/kill").arg(pid).status();
        let t = Instant::now();
        while Command::new("/bin/kill")
            .args(["-0", pid])
            .output()
            .is_ok_and(|o| o.status.success())
            && t.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
        settle();
    }
    read()
}

fn run_json(fx: &Fx, w: &Value, file: &str) -> Value {
    let f = fx.root.join("runs").join(s(w, "task_id")).join(file);
    parse(&fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))).unwrap()
}

fn log(fx: &Fx, name: &str) -> String {
    fs::read_to_string(fx.dir.join("log").join(name)).unwrap_or_default()
}

fn worker_log(fx: &Fx) -> String {
    fs::read_to_string(fx.root.join(".claude/squad/fx/logs/add-done.worker.log"))
        .unwrap_or_default()
}

fn paths(dir: &Path, out: &mut Vec<String>, base: &Path) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        out.push(p.strip_prefix(base).unwrap().to_string_lossy().into_owned());
        if p.is_dir() && !p.is_symlink() {
            paths(&p, out, base);
        }
    }
}

#[test]
fn a_bare_repo_runs_a_card_to_a_pull_request() {
    let fx = fixture_with_path_of("pr", PASSES, &["claude", "gh"]);
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(s(&w, "mr_url"), PR_URL);

    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Met), "{verdict:?}");
    assert_eq!(s(&verdict, "task_id"), s(&w, "task_id"));
    let shipped = run_json(&fx, &w, "SHIPPED.json");
    assert_eq!(schema::shipped_mr_url(&shipped), Ok(PR_URL.to_string()));

    let claude = log(&fx, "claude");
    assert!(
        claude.contains("Add a file done.txt at the repo root."),
        "{claude}"
    );
    let worktree = claude.lines().last().unwrap_or("");
    assert_ne!(
        Path::new(worktree),
        fx.root.as_path(),
        "the worker runs in a worktree"
    );
    assert!(
        !fx.root.join("done.txt").exists(),
        "the worker wrote into the main checkout"
    );
    let gh = log(&fx, "gh");
    assert!(gh.starts_with("pr create --head "), "{gh}");
    assert!(gh.contains("Add done.txt at the repo root"), "{gh}");

    let branch = s(&shipped, "branch");
    let pushed = Command::new(real("git"))
        .args([
            "--git-dir",
            "origin.git",
            "show",
            &format!("{branch}:done.txt"),
        ])
        .current_dir(&fx.dir)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&pushed.stdout),
        "done\n",
        "branch {branch} not pushed"
    );

    let mut all = Vec::new();
    paths(&fx.root, &mut all, &fx.root);
    for p in &all {
        let parts: Vec<&str> = p.split('/').collect();
        assert!(!parts.contains(&"bin"), "a bin/ path: {p}");
        assert!(!p.contains(".claude/skills"), "a skills path: {p}");
        assert!(
            !(parts[0] == "runs" && p.ends_with("/STATE.md")),
            "a STATE.md: {p}"
        );
    }
}

#[test]
fn a_failing_test_command_ends_the_card_unmet_with_its_last_lines_in_the_verdict() {
    let fx = fixture_with_path_of("unmet", FAILS, &["claude", "gh"]);
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(s(&w, "reason"), "verdict unmet: test");
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Unmet));
    let Some(Value::Arr(criteria)) = verdict.get("criteria") else {
        panic!("{verdict:?}")
    };
    let test = criteria.iter().find(|c| s(c, "name") == "test").unwrap();
    assert_eq!(s(test, "status"), "UNMET");
    let why = s(test, "why");
    assert!(why.contains("exited 3"), "{why}");
    assert!(why.ends_with("early line\nthe last line"), "{why}");
    assert_eq!(log(&fx, "gh"), "", "an unmet card opened a pull request");
    let run = fx.root.join("runs").join(s(&w, "task_id"));
    assert!(!run.join("worktree").exists(), "the worktree stayed");
    assert!(run.join("test.log").is_file());
    let kept = Command::new(real("git"))
        .args(["show", &format!("squad/{}:done.txt", s(&w, "task_id"))])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&kept.stdout),
        "done\n",
        "the work is not on its branch"
    );
}

const NOISY: &str = r#"[sh, -c, "test -f fixed.txt || { i=0; while [ $i -lt 200 ]; do i=$((i+1)); echo \"noise $i\"; done; exit 1; }"]"#;

fn fix_rounds_fixture(name: &str, test: &str, rounds: &str) -> Fx {
    let fx = fixture_with_path_of(name, test, &["gh"]);
    // the first call writes done.txt; a resumed call (the fix round) writes fixed.txt and logs its message
    script(
        &fx.bin,
        "claude",
        "echo \"CALL $*\" >> \"$FAKE_LOG/calls\"\ncase \"$*\" in *--resume*) echo ok > fixed.txt;; *) echo done > done.txt;; esac",
    );
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f).unwrap();
    let yaml = yaml.replace("  worker:", &format!("    fixRounds: {rounds}\n  worker:"));
    fs::write(&f, yaml).unwrap();
    fx
}

#[test]
fn a_fix_round_resumes_the_session_with_only_the_failing_tail_and_the_card_passes() {
    let fx = fix_rounds_fixture("fix-one", NOISY, "2");
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(1.0));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Met), "{verdict:?}");
    assert_eq!(verdict.get("fix_rounds").and_then(Value::as_f64), Some(1.0));
    let calls = log(&fx, "calls");
    assert_eq!(calls.matches("CALL ").count(), 2, "{calls}");
    let resumed = calls.split("CALL ").nth(2).unwrap();
    let session = s(&w, "agent_session");
    assert!(
        resumed.contains(&format!("--resume {session}")),
        "{resumed}"
    );
    assert!(resumed.contains("The repo's tests failed"), "{resumed}");
    assert!(resumed.contains("noise 200"), "{resumed}");
    assert!(resumed.contains("noise 121\n"), "{resumed}");
    assert!(!resumed.contains("noise 120\n"), "the whole log was sent");
    assert!(
        !calls
            .split("CALL ")
            .nth(1)
            .unwrap()
            .contains("tests failed"),
        "the first call holds the card only"
    );
}

#[test]
fn a_test_still_red_after_the_fix_rounds_ends_unmet_with_the_rounds_used() {
    let fx = fix_rounds_fixture("fix-two", FAILS, "2");
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(2.0));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Unmet));
    assert_eq!(verdict.get("fix_rounds").and_then(Value::as_f64), Some(2.0));
    assert_eq!(log(&fx, "calls").matches("CALL ").count(), 3);
    assert_eq!(log(&fx, "gh"), "");
}

#[test]
fn fix_rounds_zero_keeps_one_run_and_no_fix_rounds_field() {
    let fx = fix_rounds_fixture("fix-zero", FAILS, "0");
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}\n{}", worker_log(&fx));
    assert!(w.get("fix_rounds").is_none(), "{w:?}");
    assert!(run_json(&fx, &w, "verdict.json")
        .get("fix_rounds")
        .is_none());
    assert_eq!(log(&fx, "calls").matches("CALL ").count(), 1);
}

#[test]
fn validate_refuses_fix_rounds_above_two_with_its_line() {
    let fx = fix_rounds_fixture("fix-three", PASSES, "2");
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f)
        .unwrap()
        .replace("fixRounds: 2", "fixRounds: 3");
    fs::write(&f, yaml).unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.ends_with("squad.yaml:10: spec.test.fixRounds is 3, not a whole number from 0 to 2\n"),
        "{err}"
    );
}

fn steps_fixture(name: &str, repo_file: Option<&str>) -> Fx {
    let fx = fix_rounds_fixture(name, PASSES, "2");
    for tool in ["bash", "caffeinate"] {
        let found = real(tool);
        if found.is_absolute() {
            std::os::unix::fs::symlink(found, fx.bin.join(tool)).unwrap();
        }
    }
    let state = fx.root.join(".claude/squad/fx");
    let f = state.join("squad.yaml");
    let yaml = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        yaml.replace(&format!("    command: {PASSES}\n"), "    steps: repo\n"),
    )
    .unwrap();
    if let Some(text) = repo_file {
        fs::create_dir_all(state.join("repos")).unwrap();
        fs::write(state.join("repos/fx.yaml"), text).unwrap();
    }
    fx
}

const TWO_STEPS: &str = "verify:\n  - name: lint\n    run: echo GREEN-LINT-OUTPUT; test -f done.txt\n  - name: unit\n    run: test -f fixed.txt || { echo UNIT-FAIL-TAIL; exit 1; }\n";
const GREEN_STEPS: &str = "verify:\n  - name: lint\n    run: echo GREEN-LINT-OUTPUT; test -f done.txt\n  - name: unit\n    run: test -f done.txt\n";

fn criteria(v: &Value) -> Vec<Value> {
    match v.get("criteria") {
        Some(Value::Arr(all)) => all.clone(),
        _ => panic!("no criteria: {v:?}"),
    }
}

fn criterion_of(v: &Value, name: &str) -> Value {
    criteria(v)
        .iter()
        .find(|c| s(c, "name") == name)
        .unwrap_or_else(|| panic!("no criterion {name}: {v:?}"))
        .clone()
}

#[test]
fn steps_repo_runs_every_step_and_opens_a_pull_request_when_all_are_green() {
    let fx = steps_fixture("steps-green", Some(GREEN_STEPS));
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Met), "{verdict:?}");
    for name in ["change", "lint", "unit"] {
        assert_eq!(s(&criterion_of(&verdict, name), "status"), "MET", "{name}");
    }
    assert_eq!(criteria(&verdict).len(), 3);
    assert_eq!(log(&fx, "calls").matches("CALL ").count(), 1);
    assert!(log(&fx, "gh").contains("pr create"));
}

#[test]
fn a_red_step_goes_back_to_the_worker_by_name_with_its_tail_and_not_the_green_steps_output() {
    let fx = steps_fixture("steps-fix", Some(TWO_STEPS));
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(1.0));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Met), "{verdict:?}");
    assert_eq!(s(&criterion_of(&verdict, "unit"), "status"), "MET");
    let calls = log(&fx, "calls");
    assert_eq!(calls.matches("CALL ").count(), 2, "{calls}");
    let resumed = calls.split("CALL ").nth(2).unwrap();
    assert!(resumed.contains("Step `unit`"), "{resumed}");
    assert!(resumed.contains("UNIT-FAIL-TAIL"), "{resumed}");
    assert!(!resumed.contains("lint"), "{resumed}");
    assert!(!resumed.contains("GREEN-LINT-OUTPUT"), "{resumed}");
}

#[test]
fn a_step_still_red_after_the_rounds_is_unmet_with_its_tail_as_why() {
    let fx = steps_fixture(
        "steps-red",
        Some("verify:\n  - name: unit\n    run: echo STILL-RED; exit 4\n"),
    );
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}\n{}", worker_log(&fx));
    let verdict = run_json(&fx, &w, "verdict.json");
    let unit = criterion_of(&verdict, "unit");
    assert_eq!(s(&unit, "status"), "UNMET");
    assert!(s(&unit, "why").contains("STILL-RED"), "{unit:?}");
    assert_eq!(log(&fx, "gh"), "");
}

#[test]
fn a_protected_path_touched_by_the_worker_is_unmet() {
    let fx = steps_fixture(
        "steps-protected",
        Some("verify:\n  - name: lint\n    run: test -f done.txt\nprotected:\n  - done.txt\n"),
    );
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}\n{}", worker_log(&fx));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(s(&criterion_of(&verdict, "lint"), "status"), "MET");
    let gate = criterion_of(&verdict, "gate:protected");
    assert_eq!(s(&gate, "status"), "UNMET");
    assert!(s(&gate, "why").contains("done.txt"), "{gate:?}");
}

#[test]
fn steps_repo_with_no_repo_file_is_met_with_unverified_naming_the_file() {
    let fx = steps_fixture("steps-missing", None);
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::MetWithUnverified));
    let c = criterion_of(&verdict, "verify");
    assert_eq!(s(&c, "status"), "not-verified");
    assert!(
        s(&c, "why").contains(".claude/squad/fx/repos/fx.yaml"),
        "{c:?}"
    );
}

#[test]
fn without_the_steps_key_the_repo_file_is_ignored() {
    let fx = steps_fixture(
        "steps-off",
        Some("verify:\n  - name: lint\n    run: exit 1\n"),
    );
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        yaml.replace("    steps: repo\n", &format!("    command: {PASSES}\n")),
    )
    .unwrap();
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(s(&criterion_of(&verdict, "test"), "status"), "MET");
}

#[test]
fn validate_refuses_steps_with_a_command_and_a_word_other_than_repo() {
    let fx = steps_fixture("steps-validate", None);
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        yaml.replace(
            "    steps: repo\n",
            &format!("    steps: repo\n    command: {PASSES}\n"),
        ),
    )
    .unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.ends_with("squad.yaml:10: spec.test.steps: repo and spec.test.command are two ways to test; set one\n"),
        "{err}"
    );
    fs::write(&f, yaml.replace("steps: repo", "steps: all")).unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert!(
        String::from_utf8_lossy(&o.stderr)
            .ends_with("squad.yaml:9: spec.test.steps is all, not repo\n"),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn git_out(dir: &Path, args: &[&str]) -> String {
    let o = Command::new(real("git"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn the_pull_request_holds_the_workers_change_on_the_default_branch_and_no_test_output() {
    let fx = fixture_with_path_of(
        "base",
        r#"[sh, -c, "test -f done.txt && echo junk > coverage.out"]"#,
        &["claude", "gh"],
    );
    sh(
        &fx.root,
        "git remote set-head origin main && git checkout -q -b feature \
         && echo wip > feature.txt && git add feature.txt && git commit -qm wip",
    );
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let branch = s(&run_json(&fx, &w, "SHIPPED.json"), "branch");
    let files = git_out(
        &fx.dir,
        &["--git-dir", "origin.git", "ls-tree", "--name-only", &branch],
    );
    assert!(files.lines().any(|f| f == "done.txt"), "{files}");
    assert!(
        !files.lines().any(|f| f == "feature.txt"),
        "the local feature commit shipped: {files}"
    );
    assert!(
        !files.lines().any(|f| f == "coverage.out"),
        "test output shipped: {files}"
    );
    assert!(!fx
        .root
        .join("runs")
        .join(s(&w, "task_id"))
        .join("worktree")
        .exists());
}

#[test]
fn no_gh_or_glab_on_path_stops_at_ship_with_one_message() {
    let fx = fixture_with_path_of("no-forge", PASSES, &["claude"]);
    let w = run_card_and_stop_the_watcher(&fx);
    let msg = "ship stopped: neither gh nor glab is on PATH; install one, then run the card again";
    assert_eq!(s(&w, "status"), "verified", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(s(&w, "reason"), msg);
    assert_eq!(s(&w, "mr_url"), "");
    assert_eq!(
        worker_log(&fx).matches("ship stopped").count(),
        1,
        "{}",
        worker_log(&fx)
    );
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(schema::verdict(&verdict), Ok(Overall::Met));
}

#[test]
fn a_worker_that_changes_nothing_opens_no_pull_request() {
    let fx = fixture_with_path_of("no-change", r#"[sh, -c, "true"]"#, &["gh"]);
    script(&fx.bin, "claude", "exit 0");
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}\n{}", worker_log(&fx));
    assert_eq!(s(&w, "reason"), "verdict unmet: change");
    assert_eq!(log(&fx, "gh"), "");
}

#[test]
fn pipeline_takes_builtin_or_a_block_and_refuses_another_word() {
    let fx = fixture_with_path_of("parse", PASSES, &[]);
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    ok(&squad(&fx, &["validate", "fx"]));
    fs::write(
        &f,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline: \"builtin\"\n",
    )
    .unwrap();
    ok(&squad(&fx, &["validate", "fx"]));
    fs::write(
        &f,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline: built-in\n",
    )
    .unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.ends_with("squad.yaml:4: spec.pipeline is built-in, not builtin or a block of keys\n"),
        "{err}"
    );
}

fn setup_home(name: &str) -> PathBuf {
    let home =
        std::env::temp_dir().join(format!("squad-builtin-setup-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    for d in [
        "blog/.git",
        "core/.git",
        "core/.claude/squad/core",
        "kept/.git",
        "kept/.claude/squad/kept",
    ] {
        fs::create_dir_all(home.join(d)).unwrap();
    }
    fs::write(home.join("kept/.claude/squad/kept/squad.yaml"), "mine\n").unwrap();
    script(&home, "fake-ctl", "exit 0");
    fs::write(
        home.join("a"),
        "name: mac\nprojects: blog=~/blog core=~/core kept=~/kept\njobs: none\n",
    )
    .unwrap();
    home
}

fn setup(home: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["setup", "--answers", "a"])
        .current_dir(home)
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_ROOT")
        .env("SQUAD_SERVICE_MANAGER", "launchd")
        .env("SQUAD_SERVICE_COMMAND", home.join("fake-ctl"))
        .output()
        .unwrap()
}

#[test]
fn setup_offers_pipeline_builtin_to_a_checkout_with_no_squad_state() {
    let home = setup_home("offer");
    let out = ok(&setup(&home));
    let file = home.join("blog/.claude/squad/blog/squad.yaml");
    let line = format!(
        "wrote {}: pipeline: builtin runs each card's worker, the repo's tests and a pull request; set spec.test.command, then run `squad apply blog`",
        file.display()
    );
    assert!(out.lines().any(|l| l == line), "{out}");
    assert!(fs::read_to_string(&file)
        .unwrap()
        .contains("  pipeline: builtin\n"));
    assert!(
        !home.join("core/.claude/squad/core/squad.yaml").exists(),
        "a project with squad state got a squad.yaml"
    );
    assert_eq!(
        fs::read_to_string(home.join("kept/.claude/squad/kept/squad.yaml")).unwrap(),
        "mine\n"
    );

    let v = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["validate", "blog"])
        .env("SQUAD_ROOT", home.join("blog"))
        .output()
        .unwrap();
    assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stderr));

    assert!(
        !ok(&setup(&home)).contains("pipeline: builtin"),
        "a second setup offered it again"
    );
}

#[test]
fn the_builtin_example_in_the_config_doc_validates() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml builtin\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("docs/config.md has a ```yaml builtin block");
    let home = setup_home("doc");
    fs::create_dir_all(home.join("blog/.claude/squad/blog")).unwrap();
    fs::write(home.join("blog/.claude/squad/blog/squad.yaml"), block).unwrap();
    let v = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["validate", "blog"])
        .env("SQUAD_ROOT", home.join("blog"))
        .output()
        .unwrap();
    assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stderr));
}

#[test]
fn the_builtin_steps_example_in_the_config_doc_validates() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml builtin-steps\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("docs/config.md has a ```yaml builtin-steps block");
    let home = setup_home("doc-steps");
    fs::create_dir_all(home.join("blog/.claude/squad/blog")).unwrap();
    fs::write(home.join("blog/.claude/squad/blog/squad.yaml"), block).unwrap();
    let v = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["validate", "blog"])
        .env("SQUAD_ROOT", home.join("blog"))
        .output()
        .unwrap();
    assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stderr));
}

#[test]
fn a_failed_commit_keeps_the_worktree_and_writes_no_verdict() {
    let fx = fixture_with_path_of("hook", PASSES, &["claude", "gh"]);
    script(
        &fx.root.join(".git/hooks"),
        "pre-commit",
        "echo hook says no >&2; exit 1",
    );
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}\n{}", worker_log(&fx));
    assert!(
        s(&w, "reason").starts_with("git commit failed; the change stays in "),
        "{w:?}"
    );
    let run = fx.root.join("runs").join(s(&w, "task_id"));
    assert_eq!(
        fs::read_to_string(run.join("worktree/done.txt")).unwrap(),
        "done\n"
    );
    assert!(!run.join("verdict.json").exists());
}

#[test]
fn a_run_with_no_commit_leaves_no_branch() {
    let fx = fixture_with_path_of("no-branch", r#"[sh, -c, "true"]"#, &["gh"]);
    script(&fx.bin, "claude", "exit 0");
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
    assert_eq!(git_out(&fx.root, &["branch", "--list", "squad/*"]), "");
}

#[test]
fn with_the_jail_off_the_worker_log_says_the_agent_runs_unjailed() {
    let fx = fixture_with_path_of("jail-off", PASSES, &["claude", "gh"]);
    let w = run_card_and_stop_the_watcher(&fx);
    let wl = worker_log(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{wl}");
    assert!(
        wl.contains("squad work: add-done: spec.worker.jail is off; the agent runs unjailed"),
        "{wl}"
    );
    assert!(!wl.contains("jailed by"), "{wl}");
}

#[test]
fn with_the_jail_on_the_worker_log_names_the_jail_that_starts_the_agent() {
    let fx = fixture_with_path_of("jail-on", PASSES, &["claude", "gh"]);
    let tool = match cfg!(target_os = "macos") {
        true => "sandbox-exec",
        false => "bwrap",
    };
    script(
        &fx.bin,
        tool,
        "echo \"$*\" >> \"$FAKE_LOG/jail\"\nif [ \"$1\" = -p ]; then shift 2; else while [ \"$1\" != -- ]; do shift; done; shift; fi\nexec \"$@\"",
    );
    let yaml = fx.root.join(".claude/squad/fx/squad.yaml");
    let text = fs::read_to_string(&yaml).unwrap();
    fs::write(&yaml, text.replace("  worker:\n    jail: off\n", "")).unwrap();
    let w = run_card_and_stop_the_watcher(&fx);
    let wl = worker_log(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{wl}");
    assert!(
        wl.contains(&format!(
            "squad work: add-done: the agent runs jailed by {tool}"
        )),
        "{wl}"
    );
    assert!(!wl.contains("unjailed"), "{wl}");
    let started = log(&fx, "jail");
    assert!(started.contains("claude -p "), "{started}");
}

fn block(text: &str) -> String {
    format!("Done.\\nSQUAD SUMMARY BEGIN\\n{text}\\nSQUAD SUMMARY END")
}

/// A fixture whose claude prints a JSON result; a resumed call (a fix round) prints `again` when given.
fn sections_fixture(name: &str, test: &str, first: &str, again: Option<&str>) -> Fx {
    let fx = fixture_with_path_of(name, test, &["gh"]);
    let out = |r: &str| format!("printf '%s\\n' '{{\"result\":\"{r}\"}}'");
    let on_resume = again.map_or(out("no block"), out);
    script(
        &fx.bin,
        "claude",
        &format!(
            "echo \"CALL $*\" >> \"$FAKE_LOG/calls\"\ncase \"$*\" in *--resume*) echo ok > fixed.txt; {on_resume};; *) echo done > done.txt; {};; esac",
            out(first)
        ),
    );
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        yaml.replace("  worker:", "  ship:\n    body: sections\n  worker:"),
    )
    .unwrap();
    fx
}

fn heads(body: &str) -> Vec<&str> {
    body.lines().filter(|l| l.starts_with("## ")).collect()
}

#[test]
fn sections_body_has_the_four_headings_in_order_with_the_workers_block_first() {
    let first = block("The page had no done marker. Now it has one. You can rely on it.");
    let fx = sections_fixture("sec-all", PASSES, &first, None);
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let gh = log(&fx, "gh");
    let body = gh.split("--body ").nth(1).unwrap();
    assert_eq!(
        heads(body),
        ["## What and why", "## How to check", "## Details"],
        "{body}"
    );
    assert!(
        body.starts_with(
            "## What and why\n\nThe page had no done marker. Now it has one. You can rely on it.\n\n## How to check"
        ),
        "{body}"
    );
    assert!(
        body.contains("- Run `sh -c test -f done.txt`: expected exit 0 (squad ran it: passed)"),
        "{body}"
    );
    assert!(
        body.contains(&format!("- Task: `{}`", s(&w, "task_id"))),
        "{body}"
    );
    assert!(body.contains("- Card: `fx/add-done`"), "{body}");
    assert!(body.contains("- Fix rounds used: 0"), "{body}");
    assert!(body.contains("done.txt | 1 +"), "{body}");
    let prompt = log(&fx, "calls");
    assert!(prompt.contains("SQUAD SUMMARY BEGIN"), "{prompt}");
}

#[test]
fn the_last_turns_block_wins_over_the_first() {
    let (a, b) = (block("First run summary."), block("Fix round summary."));
    let fx = sections_fixture("sec-fix", NOISY, &a, Some(&b));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        yaml.replace("    command:", "    fixRounds: 1\n    command:"),
    )
    .unwrap();
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let body = log(&fx, "gh");
    assert!(body.contains("Fix round summary."), "{body}");
    assert!(!body.contains("First run summary."), "{body}");
    assert!(body.contains("- Fix rounds used: 1"), "{body}");
}

#[test]
fn no_block_falls_back_to_the_card_title_and_behaviour() {
    let fx = sections_fixture("sec-none", PASSES, "I added the file.", None);
    let card = fx.root.join(".claude/squad/fx/cards/add-done.md");
    let text = fs::read_to_string(&card).unwrap();
    fs::write(
        &card,
        text.replace(
            "repo: fx\n",
            "repo: fx\nbehaviour: A file done.txt exists at the root\n",
        ),
    )
    .unwrap();
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let body = log(&fx, "gh");
    assert!(
        body.contains("## What and why\n\nAdd done.txt at the repo root. A file done.txt exists at the root.\n\n## How to check"),
        "{body}"
    );
    assert!(!body.contains("## Risks"), "nothing unverified: {body}");
}

#[test]
fn unverified_items_become_risk_lines_and_none_leaves_the_heading_out() {
    let fx = sections_fixture("sec-risk", "[]", &block("Added the file."), None);
    let card = fx.root.join(".claude/squad/fx/cards/add-done.md");
    let text = fs::read_to_string(&card).unwrap();
    fs::write(
        &card,
        text.replace("repo: fx\n", "repo: fx\nnot_verified: the phone layout\n"),
    )
    .unwrap();
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let body = log(&fx, "gh");
    assert_eq!(
        heads(body.split("--body ").nth(1).unwrap()),
        [
            "## What and why",
            "## How to check",
            "## Risks / what to watch",
            "## Details"
        ],
        "{body}"
    );
    assert!(
        body.contains("- Not verified, test: no spec.test.command in squad.yaml"),
        "{body}"
    );
    assert!(
        body.contains("- Not verified, named on the card: the phone layout"),
        "{body}"
    );
    assert!(body.contains("squad ran no check"), "{body}");
}

#[test]
fn without_the_option_the_body_is_the_card_text_and_one_line() {
    let fx = fixture_with_path_of("sec-off", PASSES, &["claude", "gh"]);
    let w = run_card_and_stop_the_watcher(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}\n{}", worker_log(&fx));
    let gh = log(&fx, "gh");
    assert!(
        gh.ends_with("--body Add a file done.txt at the repo root.\n\nOpened by squad's built-in pipeline after `sh -c test -f done.txt` passed.\n"),
        "{gh}"
    );
    assert!(!log(&fx, "claude").contains("SQUAD SUMMARY"));
}

#[test]
fn validate_refuses_another_ship_body_value_with_its_line() {
    let fx = sections_fixture("sec-bad", PASSES, "x", None);
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let yaml = fs::read_to_string(&f)
        .unwrap()
        .replace("body: sections", "body: long");
    fs::write(&f, yaml).unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.ends_with("squad.yaml:11: spec.ship.body is long, not default or sections\n"),
        "{err}"
    );
}

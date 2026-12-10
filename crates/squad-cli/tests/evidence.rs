use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct Fx {
    root: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

const CHECK: &str = "command: sh check.sh\nfiles: check.sh\n";

fn fixture(name: &str, verify: &str, check: &str) -> Fx {
    let root = std::env::temp_dir().join(format!("squad-evidence-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    fs::write(root.join("a.txt"), "a\n").unwrap();
    fs::write(root.join(".gitignore"), ".claude/\nruns/\n").unwrap();
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    let state = root.join(".claude/squad/app");
    fs::create_dir_all(state.join("applied")).unwrap();
    fs::write(
        state.join("applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app]\n",
    )
    .unwrap();
    if !verify.is_empty() {
        fs::create_dir_all(state.join("repos")).unwrap();
        fs::write(state.join("repos/app.yaml"), verify).unwrap();
    }
    let run = root.join("runs/t-1");
    fs::create_dir_all(&run).unwrap();
    let wt = run.join("worktree");
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "squad/t-1",
            &wt.to_string_lossy(),
            "HEAD",
        ],
    );
    fs::write(wt.join("b.txt"), "hi\n").unwrap();
    fs::write(wt.join("check.sh"), "test -f b.txt\n").unwrap();
    fs::write(
        run.join("STATE.md"),
        format!("## done_condition\n\nb.txt says hi.\n\n## check\n\n{check}\n## approach\n\nx\n"),
    )
    .unwrap();
    fs::create_dir_all(root.join("runs/.contracts/t-1")).unwrap();
    fs::write(
        root.join("runs/.contracts/t-1/0001-adversarial-review-a.md"),
        "open: none\n",
    )
    .unwrap();
    Fx { root }
}

fn squad(fx: &Fx, cmd: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .arg(cmd)
        .args(args)
        .env("SQUAD_ROOT", &fx.root)
        .output()
        .unwrap()
}

fn evidence(fx: &Fx) -> Value {
    let out = squad(fx, "evidence", &["app", "t-1"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    parse(&fs::read_to_string(fx.root.join("runs/t-1/evidence.json")).unwrap()).unwrap()
}

fn verdict(fx: &Fx) -> (String, Value) {
    let out = squad(fx, "verdict", &["app", "t-1"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = parse(&fs::read_to_string(fx.root.join("runs/t-1/verdict.json")).unwrap()).unwrap();
    (String::from_utf8_lossy(&out.stdout).trim().to_string(), v)
}

fn criterion(v: &Value, name: &str) -> (String, String) {
    let Some(Value::Arr(cs)) = v.get("criteria") else {
        panic!("{v:?}")
    };
    let c = cs
        .iter()
        .find(|c| c.get("name").and_then(Value::as_str) == Some(name))
        .unwrap_or_else(|| panic!("no {name} in {v:?}"));
    let s = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    (s("status"), s("why"))
}

fn steps(ev: &Value) -> Vec<Value> {
    match ev.get("steps") {
        Some(Value::Arr(a)) => a.clone(),
        _ => panic!("{ev:?}"),
    }
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

fn text(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

const GREEN: &str = "verify:\n  - name: build\n    run: test -f a.txt && echo built\n    timeout_s: 30\n  - name: test\n    run: grep -q hi b.txt\n";

#[test]
fn a_green_run_writes_evidence_that_squad_verdict_judges_all_met() {
    let fx = fixture("green", GREEN, CHECK);
    let ev = evidence(&fx);
    let st = steps(&ev);
    assert_eq!(st.len(), 2, "{ev:?}");
    for (s, label) in st.iter().zip(["build", "test"]) {
        assert_eq!(text(s, "label"), label);
        assert_eq!(num(s, "exit"), Some(0.0), "{s:?}");
        assert_eq!(text(s, "status"), "ok");
        assert!(num(s, "secs").is_some_and(|n| n >= 0.0), "{s:?}");
        let log = fx.root.join("runs/t-1").join(text(s, "log"));
        assert!(log.is_file(), "{s:?}");
    }
    let build_log = fx.root.join("runs/t-1").join(text(&st[0], "log"));
    assert_eq!(fs::read_to_string(build_log).unwrap(), "built\n");
    let check = ev.get("check").unwrap();
    assert_eq!(num(check, "tree_exit"), Some(0.0), "{check:?}");
    assert_eq!(num(check, "head_exit"), Some(1.0), "{check:?}");
    assert_eq!(text(&ev, "repo"), "app");
    assert!(!fx.root.join("runs/t-1/base").exists());

    let md = fs::read_to_string(fx.root.join("runs/t-1/EVIDENCE.md")).unwrap();
    assert_eq!(
        md.lines().filter(|l| l.starts_with("- build:")).count(),
        1,
        "{md}"
    );
    assert_eq!(
        md.lines().filter(|l| l.starts_with("- test:")).count(),
        1,
        "{md}"
    );

    let (overall, v) = verdict(&fx);
    assert_eq!(overall, "all-met", "{v:?}");
    assert_eq!(criterion(&v, "check").0, "MET");
    let md = fs::read_to_string(fx.root.join("runs/t-1/EVIDENCE.md")).unwrap();
    assert!(md.contains("## Verdict (squad verdict)"), "{md}");
}

#[test]
fn a_red_step_makes_the_verdict_unmet_naming_that_step() {
    let verify =
        "verify:\n  - name: build\n    run: 'true'\n  - name: lint\n    run: echo bad; exit 3\n";
    let fx = fixture("red", verify, CHECK);
    let ev = evidence(&fx);
    let lint = &steps(&ev)[1];
    assert_eq!(num(lint, "exit"), Some(3.0), "{lint:?}");
    assert_eq!(text(lint, "status"), "failed");
    let (overall, v) = verdict(&fx);
    assert_eq!(overall, "unmet");
    let (status, why) = criterion(&v, "verify");
    assert_eq!(status, "UNMET");
    assert!(why.contains("lint") && !why.contains("build"), "{why}");
}

#[test]
fn a_check_green_on_the_base_fails_the_check_criterion() {
    let fx = fixture("vacuous", GREEN, "command: test -f a.txt\n");
    let ev = evidence(&fx);
    assert_eq!(num(ev.get("check").unwrap(), "head_exit"), Some(0.0));
    let (overall, v) = verdict(&fx);
    assert_eq!(overall, "unmet");
    assert_eq!(criterion(&v, "check").0, "UNMET");
}

#[test]
fn a_check_red_on_the_worktree_fails_the_check_criterion() {
    let fx = fixture("redtree", GREEN, "command: grep -q nope b.txt\n");
    let ev = evidence(&fx);
    assert_eq!(num(ev.get("check").unwrap(), "tree_exit"), Some(1.0));
    let (overall, v) = verdict(&fx);
    assert_eq!(overall, "unmet");
    assert_eq!(criterion(&v, "check").0, "UNMET");
}

#[test]
fn a_step_past_its_timeout_is_killed_and_recorded_as_timed_out() {
    let verify =
        "verify:\n  - name: slow\n    run: echo $$ > ../slow.pid; sleep 30\n    timeout_s: 1\n";
    let fx = fixture("slow", verify, CHECK);
    let t0 = Instant::now();
    let ev = evidence(&fx);
    assert!(t0.elapsed() < Duration::from_secs(20), "{:?}", t0.elapsed());
    let slow = &steps(&ev)[0];
    assert_eq!(num(slow, "exit"), Some(124.0), "{slow:?}");
    assert_eq!(text(slow, "status"), "timed out");
    assert_eq!(slow.get("timed_out"), Some(&Value::Bool(true)));
    let pid = fs::read_to_string(fx.root.join("runs/t-1/slow.pid")).unwrap();
    let alive = || {
        Command::new("kill")
            .args(["-0", pid.trim()])
            .output()
            .unwrap()
            .status
            .success()
    };
    let end = Instant::now() + Duration::from_secs(3);
    while alive() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(), "step process {pid} still runs");
    let md = fs::read_to_string(fx.root.join("runs/t-1/EVIDENCE.md")).unwrap();
    assert!(
        md.lines()
            .any(|l| l.starts_with("- slow:") && l.contains("timed out")),
        "{md}"
    );
    let (overall, v) = verdict(&fx);
    assert_eq!(overall, "unmet");
    assert!(criterion(&v, "verify").1.contains("slow"));
}

#[test]
fn a_missing_repo_file_or_an_empty_verify_list_exits_1_naming_the_file() {
    let fx = fixture("missing", "", CHECK);
    let out = squad(&fx, "evidence", &["app", "t-1"]);
    assert_eq!(out.status.code(), Some(1));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains(".claude/squad/app/repos/app.yaml"), "{err}");
    assert!(!fx.root.join("runs/t-1/evidence.json").exists());

    for (name, body) in [("empty", "verify: []\n"), ("none", "other: 1\n")] {
        let fx = fixture(name, body, CHECK);
        let out = squad(&fx, "evidence", &["app", "t-1"]);
        assert_eq!(out.status.code(), Some(1), "{body}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(".claude/squad/app/repos/app.yaml"), "{err}");
    }
}

#[test]
fn each_step_runs_with_the_display_kept_awake_on_macos_only() {
    let verify = "verify:\n  - name: awake\n    run: echo $0 > ../shell.txt\n";
    let fx = fixture("awake", verify, CHECK);
    let bin = fx.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let stub = bin.join("caffeinate");
    fs::write(
        &stub,
        "#!/bin/sh\necho \"$@\" >> \"$(dirname \"$0\")/caffeinate.log\"\nshift 3\nexec \"$@\"\n",
    )
    .unwrap();
    let mut perm = fs::metadata(&stub).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    fs::set_permissions(&stub, perm).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["evidence", "app", "t-1"])
        .env("SQUAD_ROOT", &fx.root)
        .env("PATH", path)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(fx.root.join("runs/t-1/shell.txt")).unwrap(),
        "bash\n"
    );
    let calls = fs::read_to_string(bin.join("caffeinate.log")).unwrap_or_default();
    match cfg!(target_os = "macos") {
        true => {
            let first = calls.lines().next().unwrap_or("");
            assert!(
                first.starts_with("-d -i -u bash -o pipefail -c echo"),
                "{calls}"
            );
        }
        false => assert_eq!(calls, "", "{calls}"),
    }
}

#[test]
fn the_repo_flag_picks_the_repo_file_and_bad_arguments_exit_2() {
    let fx = fixture("flag", GREEN, CHECK);
    let state = fx.root.join(".claude/squad/app/repos");
    fs::rename(state.join("app.yaml"), state.join("web.yaml")).unwrap();
    let out = squad(&fx, "evidence", &["app", "t-1", "--repo", "web"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let ev = parse(&fs::read_to_string(fx.root.join("runs/t-1/evidence.json")).unwrap()).unwrap();
    assert_eq!(text(&ev, "repo"), "web");
    for bad in [
        &["app"][..],
        &["app", "../t-1"],
        &["app", "t-1", "--repo"],
        &["app", "t-1", "--repo", "a/b"],
    ] {
        assert_eq!(
            squad(&fx, "evidence", bad).status.code(),
            Some(2),
            "{bad:?}"
        );
    }
}

#[test]
fn the_docs_repo_file_example_parses_to_its_steps() {
    let doc = include_str!("../../../docs/config.md");
    let yaml = doc
        .split("```yaml repo\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let steps = squad_core::config::verify_steps(squad_adapters::yaml::node, yaml).unwrap();
    let got: Vec<(&str, &str, u64)> = steps
        .iter()
        .map(|s| (s.name.as_str(), s.run.as_str(), s.timeout_s))
        .collect();
    assert_eq!(
        got,
        [
            ("fmt", "cargo fmt --check", 300),
            ("test", "cargo test --workspace", 900)
        ]
    );
}

#[test]
fn a_crlf_state_file_still_names_its_check_and_a_check_file_outside_the_tree_is_refused() {
    let fx = fixture("crlf", GREEN, "command: sh check.sh\nfiles: ../x.sh\n");
    let state = fx.root.join("runs/t-1/STATE.md");
    let crlf = fs::read_to_string(&state).unwrap().replace('\n', "\r\n");
    fs::write(&state, crlf).unwrap();
    let ev = evidence(&fx);
    let check = ev.get("check").unwrap();
    assert_eq!(text(check, "command"), "sh check.sh");
    assert_eq!(num(check, "tree_exit"), Some(0.0));
    assert_eq!(check.get("head_exit"), Some(&Value::Null));
    assert!(
        text(check, "head_error").contains("outside the worktree"),
        "{check:?}"
    );
    assert_eq!(text(&ev, "done_condition"), "b.txt says hi.");
    assert!(!fx.root.join("runs/t-1/base").exists());
    let (overall, v) = verdict(&fx);
    assert_eq!(overall, "unmet");
    assert_eq!(criterion(&v, "check").0, "UNMET");
}

use squad_adapters::agent::{limit_hit, limit_until, LIMIT_EXIT};
use squad_adapters::builtin;
use squad_core::config::{agent, parse, Agent};
use squad_core::json::{parse as json, Value};
use squad_core::{epoch, iso};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());

const STUB: &str = r#"#!/bin/sh
printf '%s\0' "$@" > "$STUB_LOG/args"
pwd > "$STUB_LOG/cwd"
export -p > "$STUB_LOG/env"
case "$STUB_MODE" in
  limit) echo "You've hit your session limit · resets 3pm (UTC)"; exit 1 ;;
  slow) sleep 30 ;;
  wip) echo wip > wip.txt; sleep 30 ;;
  quote) echo "the docs say you hit your session limit"; exit 0 ;;
  dies) echo "bad flag" >&2; exit 2 ;;
esac
echo done > done.txt
echo '{"type":"result","is_error":false,"num_turns":4,"usage":{"input_tokens":120,"output_tokens":45,"cache_read_input_tokens":800,"cache_creation_input_tokens":30}}'
"#;

struct Fx {
    root: PathBuf,
    log: PathBuf,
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

fn real_dir(tool: &str) -> String {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    p.parent().unwrap().to_string_lossy().into_owned()
}

fn fixture(name: &str, agent: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-agent-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin, log) = (dir.join("app"), dir.join("bin"), dir.join("log"));
    for d in [&root, &bin, &log] {
        fs::create_dir_all(d).unwrap();
    }
    let stub = bin.join("claude");
    fs::write(&stub, STUB).unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let state = root.join(".claude/squad/app");
    for d in ["cards", "workers", "applied"] {
        fs::create_dir_all(state.join(d)).unwrap();
    }
    let yaml = format!(
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  pipeline: builtin\n  repos: [app]\n  test:\n    command: [sh, -c, \"test -f done.txt && echo tested > ../tested.txt\"]\n  worker:\n    jail: off\n{agent}"
    );
    fs::write(state.join("squad.yaml"), &yaml).unwrap();
    fs::write(state.join("applied/squad.yaml"), &yaml).unwrap();
    fs::write(
        state.join("cards/add-file.md"),
        "---\ntitle: Add done.txt\nrepo: app\n---\nAdd a file done.txt at the repo root.\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "sample\n").unwrap();
    fs::write(root.join(".gitignore"), ".claude/\nruns/\n").unwrap();
    sh(
        &root,
        "git init -q -b main && git config user.email a@example.test && git config user.name a \
         && git add -A && git commit -qm init",
    );
    let path = format!("{}:{}:{}", bin.display(), real_dir("git"), real_dir("sh"));
    std::env::set_var("PATH", path);
    std::env::set_var("STUB_LOG", &log);
    std::env::remove_var("SQUAD_DISPATCH");
    for k in ["SQUAD_LIMIT_SEC", "SQUAD_MODEL", "SQUAD_EFFORT"] {
        std::env::remove_var(k);
    }
    Fx { root, log }
}

fn running(fx: &Fx) {
    let f = fx.root.join(".claude/squad/app/workers/add-file.json");
    let mut v = fs::read_to_string(&f)
        .ok()
        .and_then(|t| json(&t).ok())
        .unwrap_or(Value::Obj(Vec::new()));
    v.set("status", Value::str("running"));
    fs::write(f, squad_core::json::dumps(&v, Some(1))).unwrap();
}

fn record(fx: &Fx) -> Value {
    json(&fs::read_to_string(fx.root.join(".claude/squad/app/workers/add-file.json")).unwrap())
        .unwrap()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(-1.0)
}

fn args(fx: &Fx) -> Vec<String> {
    fs::read_to_string(fx.log.join("args"))
        .unwrap_or_default()
        .split('\0')
        .map(String::from)
        .collect()
}

fn after<'a>(a: &'a [String], flag: &str) -> Option<&'a str> {
    a.iter()
        .position(|x| x == flag)
        .and_then(|i| a.get(i + 1))
        .map(String::as_str)
}

fn run_dir(fx: &Fx, w: &Value) -> PathBuf {
    fx.root.join("runs").join(s(w, "task_id"))
}

const AGENT: &str = "  agent:\n    permissionMode: plan\n    settings: worker-settings.json\n    timeoutMinutes: 5\n    dropEnv: [OWNER_TOKEN, OWNER_KEY]\n";

#[test]
fn squad_work_starts_claude_in_the_run_worktree_with_the_configured_mode_settings_and_env() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("start", AGENT);
    std::env::set_var("OWNER_TOKEN", "t1");
    std::env::set_var("OWNER_KEY", "k1");
    std::env::set_var("PLAIN_SETTING", "kept");
    std::env::set_var("STUB_MODE", "");
    running(&fx);
    let code = builtin::work(&fx.root, "app", "add-file");
    std::env::remove_var("OWNER_TOKEN");
    std::env::remove_var("OWNER_KEY");
    assert_eq!(code, ExitCode::SUCCESS);

    let a = args(&fx);
    assert!(
        after(&a, "-p")
            .unwrap_or("")
            .contains("Add a file done.txt at the repo root."),
        "{a:?}"
    );
    let sid = after(&a, "--session-id").unwrap_or("").to_string();
    assert_eq!(sid.len(), 36, "{a:?}");
    assert_eq!(sid.matches('-').count(), 4, "{sid}");
    assert!(!a.contains(&"--resume".to_string()), "{a:?}");
    assert_eq!(after(&a, "--permission-mode"), Some("plan"), "{a:?}");
    assert_eq!(
        after(&a, "--settings"),
        Some("worker-settings.json"),
        "{a:?}"
    );

    let w = record(&fx);
    let run = run_dir(&fx, &w);
    let cwd = fs::read_to_string(fx.log.join("cwd")).unwrap();
    assert!(
        cwd.trim()
            .ends_with(&format!("/app/runs/{}/worktree", s(&w, "task_id"))),
        "claude ran outside the run worktree: {cwd}"
    );
    assert!(
        !fx.root.join("done.txt").exists(),
        "the worker wrote into the main checkout"
    );

    let env = fs::read_to_string(fx.log.join("env")).unwrap();
    assert!(!env.contains("OWNER_TOKEN"), "{env}");
    assert!(!env.contains("OWNER_KEY"), "{env}");
    assert!(env.contains("PLAIN_SETTING"), "{env}");

    assert_eq!(s(&w, "agent_session"), sid, "{w:?}");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert!(
        run.join("tested.txt").is_file(),
        "the test command did not run in the worktree"
    );
    let verdict = json(&fs::read_to_string(run.join("verdict.json")).unwrap()).unwrap();
    assert_eq!(s(&verdict, "overall"), "met", "{verdict:?}");
    assert_eq!(s(&verdict, "task_id"), s(&w, "task_id"));

    let cost = json(&fs::read_to_string(run.join("cost.json")).unwrap()).unwrap();
    assert_eq!(n(&cost, "tokens_in"), 120.0, "{cost:?}");
    assert_eq!(n(&cost, "tokens_out"), 45.0, "{cost:?}");
    assert_eq!(n(&cost, "cache_read"), 800.0, "{cost:?}");
    assert_eq!(n(&cost, "cache_write"), 30.0, "{cost:?}");
    assert!(n(&cost, "minutes") >= 0.0, "{cost:?}");
    assert_eq!(w.get("cost"), Some(&cost), "{w:?}");
}

#[test]
fn a_second_attempt_of_the_same_card_resumes_its_session_in_the_same_worktree() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("resume", "  agent:\n    timeoutMinutes: 0.01\n");
    std::env::set_var("STUB_MODE", "slow");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let first = record(&fx);
    assert_eq!(s(&first, "status"), "failed", "{first:?}");
    let sid = after(&args(&fx), "--session-id").unwrap_or("").to_string();
    assert_eq!(s(&first, "agent_session"), sid);
    let cwd = fs::read_to_string(fx.log.join("cwd")).unwrap();

    std::env::set_var("STUB_MODE", "");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let a = args(&fx);
    assert_eq!(after(&a, "--resume"), Some(sid.as_str()), "{a:?}");
    assert!(!a.contains(&"--session-id".to_string()), "{a:?}");
    assert_eq!(fs::read_to_string(fx.log.join("cwd")).unwrap(), cwd);
    let w = record(&fx);
    assert_eq!(s(&w, "task_id"), s(&first, "task_id"));
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
}

#[test]
fn a_run_past_the_configured_minutes_is_stopped_and_the_card_fails_with_that_reason() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("timeout", "  agent:\n    timeoutMinutes: 0.01\n");
    std::env::set_var("STUB_MODE", "slow");
    running(&fx);
    let t0 = std::time::Instant::now();
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    assert!(
        t0.elapsed().as_secs() < 20,
        "the worker waited for the slow agent"
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    assert_eq!(
        s(&w, "reason"),
        "claude ran past its 0.01-minute limit (spec.agent.timeoutMinutes) and was stopped",
        "{w:?}"
    );
    let a = args(&fx);
    assert_eq!(after(&a, "--permission-mode"), Some("acceptEdits"), "{a:?}");
    assert_eq!(after(&a, "--settings"), None, "{a:?}");
}

#[test]
fn a_usage_limit_before_any_work_holds_the_card_until_the_reset_with_the_waiting_exit_code() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("limit", AGENT);
    std::env::set_var("STUB_MODE", "limit");
    running(&fx);
    let before = squad_adapters::wall_now();
    let code = builtin::work(&fx.root, "app", "add-file");
    assert_eq!(code, ExitCode::from(LIMIT_EXIT));
    assert_eq!(LIMIT_EXIT, 75);
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "queued", "{w:?}");
    assert_eq!(s(&w, "hold"), "limit", "{w:?}");
    let until = s(&w, "until");
    let at = epoch(&until).unwrap_or(0.0);
    assert!(
        at >= before + 600.0 && at <= before + 86_400.0 + 61.0,
        "{until}"
    );
    assert!(s(&w, "reason").contains(&until), "{w:?}");
    assert_eq!(w.get("agent_session"), Some(&Value::Null), "{w:?}");
    assert!(
        !run_dir(&fx, &w).join("verdict.json").exists(),
        "a held card got a verdict"
    );
}

#[test]
fn the_limit_text_is_recognised_and_its_reset_time_read() {
    assert!(limit_hit(
        "Claude: You've hit your session limit · resets 3pm"
    ));
    assert!(limit_hit("you hit your weekly-opus limit"));
    assert!(!limit_hit("the test hit its time limit"));
    assert!(!limit_hit("all good"));

    let utc = |_: &str| 0;
    let berlin = |z: &str| if z == "Europe/Berlin" { 3600 } else { 0 };
    let now = epoch("2026-12-10T10:00:00Z").unwrap();
    let at = |text: &str, attempt: u32, off: &dyn Fn(&str) -> i64| {
        iso(limit_until(text, now, attempt, 600.0, off))
    };

    assert_eq!(at("resets 3pm (UTC)", 1, &utc), "2026-12-10T15:01:00Z");
    assert_eq!(
        at("resets 3:30pm (Europe/Berlin)", 1, &berlin),
        "2026-12-10T14:31:00Z"
    );
    assert_eq!(at("resets 9am", 1, &utc), "2026-12-11T09:01:00Z");
    assert_eq!(at("resets 12am (UTC)", 1, &utc), "2026-12-11T00:01:00Z");
    assert_eq!(
        at("resets Dec 12, 4pm (UTC)", 1, &utc),
        "2026-12-12T16:01:00Z"
    );
    assert_eq!(
        at("resets Dec 20 at 8am (UTC)", 1, &utc),
        "2026-12-20T08:01:00Z"
    );
    assert_eq!(at("resets 10:05am (UTC)", 1, &utc), "2026-12-10T10:10:00Z");
    assert_eq!(at("no time here", 1, &utc), "2026-12-10T10:10:00Z");
    assert_eq!(at("no time here", 3, &utc), "2026-12-10T10:40:00Z");
    assert_eq!(at("no time here", 20, &utc), "2026-12-10T15:20:00Z");
    assert_eq!(
        at("resets Mar 30, 1pm (UTC)", 1, &utc),
        "2026-12-10T10:10:00Z"
    );
}

#[test]
fn spec_agent_parses_with_defaults_and_refuses_bad_values() {
    let base = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app]\n";
    let node = squad_adapters::yaml::node;
    assert!(parse(node, &format!("{base}{AGENT}")).is_ok());
    assert_eq!(
        agent(node, base).unwrap(),
        Agent {
            permission_mode: "acceptEdits".into(),
            settings: String::new(),
            timeout_minutes: 120.0,
            drop_env: Vec::new(),
            test_first: false,
            env: Vec::new(),
        }
    );
    let a = agent(node, &format!("{base}{AGENT}")).unwrap();
    assert_eq!(a.permission_mode, "plan");
    assert_eq!(a.settings, "worker-settings.json");
    assert_eq!(a.timeout_minutes, 5.0);
    assert_eq!(a.drop_env, ["OWNER_TOKEN", "OWNER_KEY"]);

    for (bad, why) in [
        (
            "    timeoutMinutes: 0\n",
            "spec.agent.timeoutMinutes is 0, not a number above 0",
        ),
        (
            "    timeoutMinutes: soon\n",
            "spec.agent.timeoutMinutes is soon, not a number above 0",
        ),
        ("    model: x\n", "unknown key spec.agent.model"),
        (
            "    testFirst: yes\n",
            "spec.agent.testFirst is yes, not true or false",
        ),
        (
            "    dropEnv: [OK, not-a-name]\n",
            "spec.agent.dropEnv: not-a-name is not an environment variable name",
        ),
    ] {
        let err = parse(node, &format!("{base}  agent:\n{bad}")).unwrap_err();
        assert!(err.to_string().contains(why), "{bad}: {err}");
    }
}

#[test]
fn a_usage_limit_on_a_resumed_worktree_with_earlier_edits_still_holds_the_card() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("limit-resumed", "  agent:\n    timeoutMinutes: 0.01\n");
    std::env::set_var("STUB_MODE", "wip");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    assert_eq!(s(&record(&fx), "status"), "failed");
    std::env::set_var("STUB_MODE", "limit");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::from(LIMIT_EXIT)
    );
    assert!(after(&args(&fx), "--resume").is_some(), "{:?}", args(&fx));
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "queued", "{w:?}");
    assert_eq!(s(&w, "hold"), "limit", "{w:?}");
}

#[test]
fn limit_words_in_a_run_that_exited_0_are_not_a_hold() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("quote", "");
    std::env::set_var("STUB_MODE", "quote");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
    assert_eq!(s(&w, "hold"), "", "{w:?}");
}

#[test]
fn a_claude_that_exits_non_zero_fails_the_card_and_the_next_attempt_starts_a_new_session() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture(
        "dies",
        "  agent:\n    timeoutMinutes: 100000000000000000000000000000\n",
    );
    std::env::set_var("STUB_MODE", "dies");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    assert_eq!(s(&w, "reason"), "claude exited 2", "{w:?}");
    assert_eq!(w.get("agent_session"), Some(&Value::Null), "{w:?}");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::env::set_var("STUB_MODE", "");
    running(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let a = args(&fx);
    assert!(after(&a, "--session-id").is_some(), "{a:?}");
    assert!(!a.contains(&"--resume".to_string()), "{a:?}");
    assert_eq!(s(&record(&fx), "status"), "verified");
}

#[test]
fn the_docs_agent_example_is_a_tagged_block_that_parses() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml agent\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("docs/config.md has a ```yaml agent block");
    let text = format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\n{block}");
    let a = agent(squad_adapters::yaml::node, &text).unwrap();
    assert_eq!(a.permission_mode, "acceptEdits");
    assert_eq!(a.timeout_minutes, 120.0);
    assert_eq!(a.drop_env, ["DEPLOY_TOKEN", "CLOUD_KEY"]);
}

#[test]
fn a_hold_is_never_shorter_than_asked_when_the_reset_is_under_the_minimum_away() {
    let now = epoch("2026-12-10T14:55:00Z").unwrap() + 0.5;
    let until = limit_until("resets 3pm (UTC)", now, 1, 600.0, &|_: &str| 0);
    assert!(epoch(&iso(until)).unwrap() >= now + 600.0, "{}", iso(until));
}

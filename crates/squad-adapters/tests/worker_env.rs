use squad_adapters::builtin;
use squad_core::config::parse;
use squad_core::json::{parse as json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());

const VALUE: &str = "fake-gemini-value-0001";

const STUB: &str = r#"#!/bin/sh
printf '%s' "$GEMINI_API_KEY" > "$STUB_LOG/key"
export -p > "$STUB_LOG/env"
case "$STUB_MODE" in
  print) echo "the key is $GEMINI_API_KEY"; echo "again $GEMINI_API_KEY" >&2 ;;
esac
case "$*" in *--resume*) echo ok > fixed.txt ;; esac
case "$STUB_MODE" in
  leak) echo "$GEMINI_API_KEY" > done.txt ;;
  bin) printf '\\000%s\\000' "$GEMINI_API_KEY" > done.txt ;;
  *) echo done > done.txt ;;
esac
echo '{"type":"result","is_error":false,"usage":{"input_tokens":1,"output_tokens":1}}'
"#;

const SECURITY: &str = r#"#!/bin/sh
echo "$*" >> "$STUB_LOG/security"
case "$*" in
  *squad-app-gemini*) test -n "$KEYCHAIN_VALUE" && echo "$KEYCHAIN_VALUE" ;;
  *) exit 44 ;;
esac
"#;

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    log: PathBuf,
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

fn real_dir(tool: &str) -> String {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    p.parent().unwrap().to_string_lossy().into_owned()
}

fn script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

const SECRETS: &str =
    "  secrets:\n    GEMINI: [env:APP_GEMINI_API_KEY, keychain:squad-app-gemini]\n";
const AGENT_ENV: &str = "  agent:\n    env:\n      GEMINI_API_KEY: GEMINI\n";

fn fixture(name: &str, yaml_tail: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-wenv-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin, log) = (dir.join("app"), dir.join("bin"), dir.join("log"));
    for d in [&root, &bin, &log] {
        fs::create_dir_all(d).unwrap();
    }
    script(&bin.join("claude"), STUB);
    script(&bin.join("security"), SECURITY);
    let state = root.join(".claude/squad/app");
    for d in ["cards", "workers", "applied"] {
        fs::create_dir_all(state.join(d)).unwrap();
    }
    let yaml = format!(
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  pipeline: builtin\n  repos: [app]\n  test:\n    command: [sh, -c, \"test -f done.txt\"]\n  worker:\n    jail: off\n{yaml_tail}"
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
    for k in [
        "SQUAD_DISPATCH",
        "SQUAD_MODEL",
        "SQUAD_EFFORT",
        "APP_GEMINI_API_KEY",
        "KEYCHAIN_VALUE",
    ] {
        std::env::remove_var(k);
    }
    Fx { dir, root, log }
}

fn running(fx: &Fx) {
    let f = fx.root.join(".claude/squad/app/workers/add-file.json");
    let mut v = Value::Obj(Vec::new());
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

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        match p.is_dir() && !p.is_symlink() {
            true => files(&p, out),
            false => out.push(p),
        }
    }
}

fn work(fx: &Fx, mode: &str) -> Value {
    std::env::set_var("STUB_MODE", mode);
    running(fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    record(fx)
}

fn claude_log(fx: &Fx, w: &Value) -> String {
    fs::read_to_string(
        fx.root
            .join("runs")
            .join(s(w, "task_id"))
            .join("claude.log"),
    )
    .unwrap()
}

fn events(fx: &Fx) -> String {
    fs::read_to_string(
        fx.root
            .join(".claude/squad/app/cards/add-file.events.jsonl"),
    )
    .unwrap_or_default()
}

fn nothing_squad_wrote_holds(fx: &Fx, value: &str) {
    let mut all = Vec::new();
    files(&fx.root, &mut all);
    for f in all {
        let text = fs::read(&f).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        assert!(!text.contains(value), "{} holds the secret", f.display());
    }
}

#[test]
fn the_worker_sees_the_secret_from_the_keychain_and_no_file_squad_wrote_holds_it() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("keychain", &format!("{SECRETS}{AGENT_ENV}"));
    std::env::set_var("KEYCHAIN_VALUE", VALUE);
    let w = work(&fx, "print");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert_eq!(fs::read_to_string(fx.log.join("key")).unwrap(), VALUE);
    assert!(fs::read_to_string(fx.log.join("security"))
        .unwrap()
        .contains("find-generic-password -s squad-app-gemini -w"),);
    assert_eq!(
        std::env::var("GEMINI_API_KEY").ok(),
        None,
        "the secret leaked into squad's own environment"
    );
    let log = claude_log(&fx, &w);
    assert!(log.contains("the key is [secret removed]"), "{log}");
    assert!(log.contains("again [secret removed]"), "{log}");
    assert!(!log.contains(VALUE), "{log}");
    nothing_squad_wrote_holds(&fx, VALUE);
    assert!(!events(&fx).contains("did not resolve"));
}

#[test]
fn the_first_reference_that_resolves_wins() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("envfirst", &format!("{SECRETS}{AGENT_ENV}"));
    std::env::set_var("APP_GEMINI_API_KEY", "fake-from-the-env-0002");
    std::env::set_var("KEYCHAIN_VALUE", VALUE);
    let w = work(&fx, "");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert_eq!(
        fs::read_to_string(fx.log.join("key")).unwrap(),
        "fake-from-the-env-0002"
    );
    std::env::remove_var("APP_GEMINI_API_KEY");
}

#[test]
fn a_secret_that_does_not_resolve_starts_the_worker_without_it_and_says_so_once() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("missing", &format!("{SECRETS}{AGENT_ENV}"));
    let w = work(&fx, "");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert_eq!(fs::read_to_string(fx.log.join("key")).unwrap(), "");
    let env = fs::read_to_string(fx.log.join("env")).unwrap();
    assert!(!env.contains("GEMINI_API_KEY="), "{env}");
    let line = "secret GEMINI for GEMINI_API_KEY did not resolve: add it with security add-generic-password -s squad-app-gemini -a app -w";
    let log = claude_log(&fx, &w);
    assert_eq!(log.matches(line).count(), 1, "{log}");
    assert_eq!(events(&fx).matches(line).count(), 1, "{}", events(&fx));
}

#[test]
fn an_env_only_secret_that_is_unset_says_which_variable_to_set() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let tail = "  secrets:\n    GEMINI: env:APP_GEMINI_API_KEY\n".to_string() + AGENT_ENV;
    let fx = fixture("envonly", &tail);
    let w = work(&fx, "");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    let log = claude_log(&fx, &w);
    assert!(
        log.contains("secret GEMINI for GEMINI_API_KEY did not resolve: set APP_GEMINI_API_KEY in the environment squad runs in"),
        "{log}"
    );
}

#[test]
fn a_secret_shorter_than_eight_characters_is_not_injected() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("short", &format!("{SECRETS}{AGENT_ENV}"));
    std::env::set_var("KEYCHAIN_VALUE", "short");
    let w = work(&fx, "print");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert_eq!(fs::read_to_string(fx.log.join("key")).unwrap(), "");
    let line = "secret GEMINI for GEMINI_API_KEY is shorter than 8 characters, so it is not passed to the worker";
    assert_eq!(claude_log(&fx, &w).matches(line).count(), 1);
    assert_eq!(events(&fx).matches(line).count(), 1);
}

#[test]
fn spec_agent_env_is_checked_with_its_line() {
    let base = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app]\n";
    let node = squad_adapters::yaml::node;
    let ok = format!("{base}{SECRETS}{AGENT_ENV}");
    assert!(parse(node, &ok).is_ok());
    let after = format!("{base}{AGENT_ENV}{SECRETS}");
    assert!(parse(node, &after).is_ok(), "secrets may follow agent");
    let a = squad_core::config::agent(node, &ok).unwrap();
    assert_eq!(
        a.env,
        [("GEMINI_API_KEY".to_string(), "GEMINI".to_string())]
    );

    for (tail, line, why) in [
        (
            AGENT_ENV.to_string(),
            9,
            "spec.agent.env.GEMINI_API_KEY is GEMINI, not a name in spec.secrets",
        ),
        (
            format!("{SECRETS}  agent:\n    env:\n      gemini_key: GEMINI\n"),
            11,
            "spec.agent.env.gemini_key: gemini_key is not an environment variable name ([A-Z_][A-Z0-9_]*)",
        ),
        (
            format!("{SECRETS}  agent:\n    env:\n      1KEY: GEMINI\n"),
            11,
            "spec.agent.env.1KEY: 1KEY is not an environment variable name ([A-Z_][A-Z0-9_]*)",
        ),
        (
            format!("{SECRETS}  agent:\n    env:\n      GEMINI_API_KEY: some-literal-value\n"),
            11,
            "spec.agent.env.GEMINI_API_KEY is some-literal-value, not a name in spec.secrets",
        ),
        (
            format!("{SECRETS}  agent:\n    env:\n      GEMINI_API_KEY:\n"),
            11,
            "spec.agent.env.GEMINI_API_KEY is , not a name in spec.secrets",
        ),
        (
            format!("{SECRETS}  agent:\n    dropEnv: [GEMINI_API_KEY]\n    env:\n      GEMINI_API_KEY: GEMINI\n"),
            12,
            "spec.agent.env.GEMINI_API_KEY is also in spec.agent.dropEnv",
        ),
    ] {
        let err = parse(node, &format!("{base}{tail}")).unwrap_err();
        assert_eq!((err.line, err.msg.as_str()), (line, why), "{tail}");
    }
}

#[test]
fn a_secret_in_the_staged_change_fails_the_card_before_any_commit() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("leak", &format!("{SECRETS}{AGENT_ENV}"));
    std::env::set_var("KEYCHAIN_VALUE", VALUE);
    let w = work(&fx, "leak");
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    assert_eq!(
        s(&w, "reason"),
        "the worker wrote a secret (GEMINI_API_KEY) into the change"
    );
    let run = fx.root.join("runs").join(s(&w, "task_id"));
    assert!(!run.join("verdict.json").exists());
    assert!(!run.join("SHIPPED.json").exists());
    let ahead = Command::new("git")
        .args([
            "log",
            "--oneline",
            &format!("main..squad/{}", s(&w, "task_id")),
        ])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&ahead.stdout).trim(),
        "",
        "a commit was made"
    );
    assert!(!events(&fx).contains(VALUE));
    let text = serde_text(&w);
    assert!(!text.contains(VALUE));
}

fn serde_text(v: &Value) -> String {
    squad_core::json::dumps(v, None)
}

#[test]
fn the_unresolved_note_is_written_once_for_an_attempt_that_runs_a_fix_round() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("fixround", &format!("{SECRETS}{AGENT_ENV}"));
    for f in ["squad.yaml", "applied/squad.yaml"] {
        let file = fx.root.join(".claude/squad/app").join(f);
        let yaml = fs::read_to_string(&file).unwrap().replace(
            "command: [sh, -c, \"test -f done.txt\"]",
            "command: [sh, -c, \"test -f fixed.txt\"]\n    fixRounds: 1",
        );
        fs::write(&file, yaml).unwrap();
    }
    let w = work(&fx, "");
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(1.0));
    let line = "secret GEMINI for GEMINI_API_KEY did not resolve";
    assert_eq!(events(&fx).matches(line).count(), 1, "{}", events(&fx));
}

#[test]
fn spec_agent_settings_that_is_not_json_is_refused_at_validate_time() {
    let base = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app]\n";
    let node = squad_adapters::yaml::node;
    let good = format!("{base}  agent:\n    settings: '{{\"a\": 1}}'\n");
    assert!(parse(node, &good).is_ok());
    let path = format!("{base}  agent:\n    settings: .claude/worker.json\n");
    assert!(parse(node, &path).is_ok());
    let bad = format!("{base}  agent:\n    settings: '{{\"a\": '\n");
    let err = parse(node, &bad).unwrap_err();
    assert_eq!(
        (err.line, err.msg.as_str()),
        (
            8,
            "spec.agent.settings starts with { but is not a JSON object"
        )
    );
}

#[test]
fn a_secret_inside_a_binary_file_fails_the_card_too() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("binleak", &format!("{SECRETS}{AGENT_ENV}"));
    std::env::set_var("KEYCHAIN_VALUE", VALUE);
    let w = work(&fx, "bin");
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    assert_eq!(
        s(&w, "reason"),
        "the worker wrote a secret (GEMINI_API_KEY) into the change"
    );
}

#[test]
fn a_failed_secret_check_fails_the_card_closed() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("failclosed", &format!("{SECRETS}{AGENT_ENV}"));
    let real = format!("{}/git", real_dir("git"));
    script(
        &fx.dir.join("bin/git"),
        &format!(
            "#!/bin/sh\ncase \"$*\" in *\"diff --cached\"*) echo boom >&2; exit 5 ;; esac\nexec {real} \"$@\"\n"
        ),
    );
    std::env::set_var("KEYCHAIN_VALUE", VALUE);
    let w = work(&fx, "");
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    let why = s(&w, "reason");
    assert!(
        why.starts_with("could not check the change for secrets: exited 5"),
        "{why}"
    );
    assert!(why.contains("boom"), "{why}");
    let run = fx.root.join("runs").join(s(&w, "task_id"));
    assert!(!run.join("verdict.json").exists());
}

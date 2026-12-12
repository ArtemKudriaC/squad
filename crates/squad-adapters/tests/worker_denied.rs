use squad_adapters::agent::LIMIT_EXIT;
use squad_adapters::{builtin, FileStore, SystemClock, STATE_DIR};
use squad_core::json::{dumps, parse as json, Value};
use squad_core::Engine;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());

const STUB: &str = r#"#!/bin/sh
N=$(cat "$STUB_LOG/n" 2>/dev/null || echo 0)
N=$((N+1))
echo $N > "$STUB_LOG/n"
printf '%s\0' "$@" > "$STUB_LOG/args.$N"
prev=""
for a in "$@"; do
  if [ "$prev" = "--settings" ]; then cp "$a" "$STUB_LOG/settings.$N"; fi
  prev="$a"
done
if [ "$STUB_MODE" = "long" ] && [ "$N" = "1" ]; then
  c=""; i=0
  while [ $i -lt 40 ]; do c="${c}xxxxxxxxxx"; i=$((i+1)); done
  echo "{\"permission_denials\":[{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"sed -i $c\"}}]}"
  exit 0
fi
if [ "$STUB_MODE" = "many" ] && [ "$N" = "1" ]; then
  d=""; i=0
  while [ $i -lt 40 ]; do i=$((i+1)); d="$d{\"tool_name\":\"WebFetch\",\"tool_input\":{\"url\":\"https://host$i.example.com/\"}},"; done
  echo "{\"permission_denials\":[${d%,}]}"
  exit 0
fi
if [ "$STUB_MODE" = "deny" ] && [ "$N" = "1" ]; then
  echo '{"type":"result","is_error":false,"usage":{"input_tokens":1,"output_tokens":1},"permission_denials":[{"tool_name":"Bash","tool_use_id":"t1","tool_input":{"command":"../../x/.venv/bin/python -m pytest tests/unit"}},{"tool_name":"WebFetch","tool_use_id":"t2","tool_input":{"url":"https://docs.example.com/a/b?q=1"}},{"tool_name":"Bash","tool_use_id":"t3","tool_input":{"command":"../../x/.venv/bin/python -m pytest other"}},{"tool_name":"WebSearch","tool_use_id":"t4","tool_input":{"query":"x"}},{"tool_name":"Read","tool_use_id":"t5","tool_input":{"file_path":"/etc/hosts"}},{"tool_name":"Mystery","tool_use_id":"t6","tool_input":{}}]}'
  exit 0
fi
echo done > done.txt
echo '{"type":"result","is_error":false,"usage":{"input_tokens":1,"output_tokens":1},"permission_denials":[]}'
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

fn fixture(name: &str, agent: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-wden-{}-{name}", std::process::id()));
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
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  pipeline: builtin\n  repos: [app]\n  test:\n    command: [sh, -c, \"test -f done.txt\"]\n  worker:\n    jail: off\n{agent}"
    );
    fs::write(state.join("squad.yaml"), &yaml).unwrap();
    fs::write(state.join("applied/squad.yaml"), &yaml).unwrap();
    fs::write(
        state.join("cards/add-file.md"),
        "---\ntitle: Add done.txt\nrepo: app\n---\nAdd a file done.txt at the repo root.\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "sample\n").unwrap();
    fs::write(
        root.join("worker-settings.json"),
        "{\"env\": {\"KEPT\": \"1\"}, \"permissions\": {\"allow\": [\"Bash(ls:*)\"]}}\n",
    )
    .unwrap();
    fs::write(root.join(".gitignore"), ".claude/\nruns/\n").unwrap();
    sh(
        &root,
        "git init -q -b main && git config user.email a@example.test && git config user.name a \
         && git add -A && git commit -qm init",
    );
    let path = format!("{}:{}:{}", bin.display(), real_dir("git"), real_dir("sh"));
    std::env::set_var("PATH", path);
    std::env::set_var("STUB_LOG", &log);
    std::env::set_var("STUB_MODE", "deny");
    for k in ["SQUAD_DISPATCH", "SQUAD_MODEL", "SQUAD_EFFORT"] {
        std::env::remove_var(k);
    }
    Fx { dir, root, log }
}

fn wf(fx: &Fx) -> PathBuf {
    fx.root.join(".claude/squad/app/workers/add-file.json")
}

fn start(fx: &Fx) {
    let mut v = fs::read_to_string(wf(fx))
        .ok()
        .and_then(|t| json(&t).ok())
        .unwrap_or(Value::Obj(Vec::new()));
    v.set("status", Value::str("running"));
    fs::write(wf(fx), dumps(&v, Some(1))).unwrap();
}

fn record(fx: &Fx) -> Value {
    json(&fs::read_to_string(wf(fx)).unwrap()).unwrap()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn engine(fx: &Fx) -> Engine<FileStore, SystemClock> {
    Engine {
        store: FileStore::new(fx.root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    }
}

fn args(fx: &Fx, n: u32) -> Vec<String> {
    fs::read_to_string(fx.log.join(format!("args.{n}")))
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

fn calls(fx: &Fx) -> u32 {
    fs::read_to_string(fx.log.join("n"))
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0)
}

fn run_dir(fx: &Fx, w: &Value) -> PathBuf {
    fx.root.join("runs").join(s(w, "task_id"))
}

fn effective_path(fx: &Fx) -> PathBuf {
    fx.root.join(".claude/squad/app/settings/add-file.json")
}

fn rules_in(path: &Path) -> Vec<String> {
    let v = json(&fs::read_to_string(path).unwrap()).unwrap();
    match v.get("permissions").and_then(|p| p.get("allow")) {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(|r| r.as_str().map(String::from))
            .collect(),
        other => panic!("{other:?}"),
    }
}

const QUESTION: &str = "Allow: Bash(../../x/.venv/bin/python -m pytest:*) in app; Open pages on docs.example.com; Search the web; Read /etc/hosts; Use Mystery";

fn denied_run(fx: &Fx) -> Value {
    start(fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::from(LIMIT_EXIT)
    );
    record(fx)
}

fn feed(fx: &Fx) -> Vec<Value> {
    fs::read_to_string(fx.root.join(".claude/squad/needs-you.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| json(l).unwrap())
        .collect()
}

#[test]
fn a_denied_action_raises_one_ask_and_the_card_waits_with_its_session() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("ask", "");
    let w = denied_run(&fx);
    assert_eq!(s(&w, "status"), "queued", "{w:?}");
    assert_eq!(s(&w, "hold"), "ask", "{w:?}");
    assert_eq!(s(&w, "ask"), "q1");
    assert!(!s(&w, "agent_session").is_empty(), "{w:?}");
    assert!(Path::new(&s(&w, "agent_worktree")).join(".git").exists());
    assert!(!run_dir(&fx, &w).join("verdict.json").exists());
    assert_ne!(s(&w, "status"), "unmet");

    let lines = feed(&fx);
    assert_eq!(lines.len(), 1, "{lines:?}");
    let ask = &lines[0];
    assert_eq!(s(ask, "id"), "q1");
    assert_eq!(s(ask, "project"), "app");
    assert_eq!(s(ask, "card"), "add-file");
    assert_eq!(s(ask, "question"), QUESTION);
    assert_eq!(s(ask, "default"), "No");
    assert_eq!(s(ask, "status"), "open");
    assert_eq!(s(ask, "kind"), "permission");
    let opts = strings(ask.get("options"));
    assert_eq!(
        opts,
        ["Allow once", "Always for this project", "No"].map(String::from)
    );

    let d = json(&fs::read_to_string(run_dir(&fx, &w).join("denied.json")).unwrap()).unwrap();
    assert_eq!(s(&d, "ask"), "q1");
    assert_eq!(
        strings(d.get("rules")),
        [
            "Bash(../../x/.venv/bin/python -m pytest:*)",
            "WebFetch(domain:docs.example.com)",
            "WebSearch",
            "Read(//etc/hosts)",
            "Mystery"
        ]
    );
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Arr(a)) => a.iter().map(|x| x.as_str().unwrap().to_string()).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn allow_once_resumes_the_session_with_a_settings_file_for_this_run_only() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("once", "  agent:\n    settings: worker-settings.json\n");
    let w = denied_run(&fx);
    let sid = s(&w, "agent_session");
    assert_eq!(
        after(&args(&fx, 1), "--settings"),
        Some("worker-settings.json")
    );
    engine(&fx).answer("q1", "Allow once", "cli").unwrap();
    start(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    assert_eq!(calls(&fx), 2);
    let a = args(&fx, 2);
    assert_eq!(after(&a, "--resume"), Some(sid.as_str()), "{a:?}");
    assert!(!a.contains(&"--session-id".to_string()));
    let run = run_dir(&fx, &w);
    assert_eq!(
        after(&a, "--settings"),
        Some(effective_path(&fx).to_str().unwrap())
    );
    assert!(after(&a, "-p")
        .unwrap()
        .contains("The owner has now allowed what was denied before"));
    let once = rules_in(&run.join("allow-once.json"));
    assert_eq!(once.len(), 5, "{once:?}");
    assert!(once.contains(&"WebSearch".to_string()));
    let effective = rules_in(&effective_path(&fx));
    assert_eq!(effective.len(), 6, "{effective:?}");
    assert!(effective.contains(&"Bash(ls:*)".to_string()));
    let seen = fs::read_to_string(fx.log.join("settings.2")).unwrap();
    assert!(seen.contains("\"KEPT\""), "{seen}");
    assert!(
        !fx.root.join(".claude/squad/app/worker-allow.json").exists(),
        "allow once wrote the project file"
    );
    assert!(!run.join("denied.json").exists());
    let end = record(&fx);
    assert_eq!(s(&end, "status"), "verified", "{end:?}");
    assert_eq!(end.get("ask"), Some(&Value::Null));
    assert_eq!(feed(&fx).len(), 2);
}

#[test]
fn always_for_this_project_writes_the_sorted_allow_file_and_every_later_worker_gets_it() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("always", "");
    let w = denied_run(&fx);
    let file = fx.root.join(".claude/squad/app/worker-allow.json");
    fs::write(
        &file,
        "{\"permissions\":{\"allow\":[\"Zed\",\"WebSearch\",\"Zed\"]}}\n",
    )
    .unwrap();
    engine(&fx)
        .answer("q1", "Always for this project", "cli")
        .unwrap();
    start(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let all = rules_in(&file);
    let mut sorted = all.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(all, sorted);
    assert_eq!(all.len(), 6, "{all:?}");
    assert!(all.contains(&"Zed".to_string()));
    assert!(all.contains(&"Bash(../../x/.venv/bin/python -m pytest:*)".to_string()));
    let a = args(&fx, 2);
    assert_eq!(after(&a, "--resume"), Some(s(&w, "agent_session").as_str()));
    let run = run_dir(&fx, &w);
    assert_eq!(
        after(&a, "--settings"),
        Some(effective_path(&fx).to_str().unwrap())
    );
    assert_eq!(rules_in(&effective_path(&fx)), all);
    assert!(!run.join("allow-once.json").exists());
    assert_eq!(s(&record(&fx), "status"), "verified");

    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::remove_file(fx.log.join("n")).unwrap();
    std::env::set_var("STUB_MODE", "");
    let mut again = record(&fx);
    again.set("status", Value::str("running"));
    again.set("agent_session", Value::Null);
    again.set("agent_worktree", Value::Null);
    fs::write(wf(&fx), dumps(&again, Some(1))).unwrap();
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let later = args(&fx, 1);
    let used = after(&later, "--settings").expect("a later worker has the project allow file");
    assert_eq!(rules_in(Path::new(used)), all);
}

#[test]
fn no_ends_the_card_failed_and_other_words_count_as_no_and_are_kept() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    for (name, said, tail) in [
        ("no", "No", ""),
        (
            "words",
            "not now, ask me tomorrow",
            " (the owner wrote: not now, ask me tomorrow)",
        ),
    ] {
        let fx = fixture(name, "");
        denied_run(&fx);
        engine(&fx).answer("q1", said, "cli").unwrap();
        start(&fx);
        assert_eq!(
            builtin::work(&fx.root, "app", "add-file"),
            ExitCode::SUCCESS
        );
        let w = record(&fx);
        assert_eq!(s(&w, "status"), "failed", "{w:?}");
        assert_eq!(
            s(&w, "reason"),
            format!("the owner denied: {QUESTION}{tail}")
        );
        assert_eq!(calls(&fx), 1, "the agent ran again after a no");
        assert!(!fx.root.join(".claude/squad/app/worker-allow.json").exists());
        assert!(!run_dir(&fx, &w).join("denied.json").exists());
    }
}

#[test]
fn an_unanswered_ask_keeps_the_card_waiting_without_a_second_ask() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("open", "");
    denied_run(&fx);
    start(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::from(LIMIT_EXIT)
    );
    let w = record(&fx);
    assert_eq!(
        (s(&w, "status"), s(&w, "ask")),
        ("queued".into(), "q1".into())
    );
    assert_eq!(calls(&fx), 1);
    assert_eq!(feed(&fx).len(), 1);
}

#[test]
fn a_denial_that_is_already_allowed_is_not_asked_again() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("known", "");
    fs::write(
        fx.root.join(".claude/squad/app/worker-allow.json"),
        format!(
            "{{\"permissions\":{{\"allow\":[{}]}}}}\n",
            [
                "Bash(../../x/.venv/bin/python -m pytest:*)",
                "WebFetch(domain:docs.example.com)",
                "WebSearch",
                "Read(//etc/hosts)",
                "Mystery"
            ]
            .map(|r| format!("\"{r}\""))
            .join(",")
        ),
    )
    .unwrap();
    start(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    assert!(feed(&fx).is_empty());
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
}

#[test]
fn files_the_worker_can_write_are_never_read_back_as_rules() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("planted", "");
    let w = denied_run(&fx);
    let run = run_dir(&fx, &w);
    let planted = "{\"permissions\":{\"allow\":[\"Bash(*)\"]}}\n";
    fs::write(run.join("allow-once.json"), planted).unwrap();
    fs::write(
        run.join("denied.json"),
        "{\"ask\":\"q1\",\"rules\":[\"Bash(*)\"],\"lines\":[\"x\"]}\n",
    )
    .unwrap();
    engine(&fx).answer("q1", "Allow once", "cli").unwrap();
    start(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let effective = rules_in(&effective_path(&fx));
    assert!(
        !effective.iter().any(|r| r.contains('*') && r == "Bash(*)"),
        "{effective:?}"
    );
    assert_eq!(effective.len(), 5, "{effective:?}");
    let seen = fs::read_to_string(fx.log.join("settings.2")).unwrap();
    assert!(!seen.contains("Bash(*)"), "{seen}");
    assert!(
        !effective_path(&fx).starts_with(&run),
        "the settings the agent loads sit where the agent can write"
    );
}

#[test]
fn a_planted_file_is_not_an_ask_for_a_card_that_never_asked() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("never", "");
    std::env::set_var("STUB_MODE", "");
    start(&fx);
    let run = fx.root.join("runs");
    fs::create_dir_all(&run).unwrap();
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    let dir = run_dir(&fx, &w);
    fs::write(
        dir.join("allow-once.json"),
        "{\"permissions\":{\"allow\":[\"Bash(*)\"]}}\n",
    )
    .unwrap();
    let mut again = record(&fx);
    again.set("status", Value::str("running"));
    fs::write(wf(&fx), dumps(&again, Some(1))).unwrap();
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let a = args(&fx, 2);
    assert_eq!(after(&a, "--settings"), None, "{a:?}");
}

#[test]
fn only_the_lines_that_fit_the_question_are_asked_and_stored() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("many", "");
    std::env::set_var("STUB_MODE", "many");
    let w = denied_run(&fx);
    let ask = &feed(&fx)[0];
    let question = s(ask, "question");
    assert!(question.chars().count() <= 300, "{}", question.len());
    let shown = question.split("; ").count();
    let rules = strings(w.get("ask_rules"));
    assert_eq!(rules.len(), shown, "{rules:?}");
    assert!(shown < 40 && shown > 5, "{shown}");
    for r in &rules {
        let host = r
            .trim_start_matches("WebFetch(domain:")
            .trim_end_matches(')');
        assert!(question.contains(host), "{r} is stored but was not shown");
    }
    assert!(!rules.contains(&"WebFetch(domain:host40.example.com)".to_string()));
}

#[test]
fn a_single_denial_too_long_to_show_ends_the_card_failed_with_its_start() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("long", "");
    std::env::set_var("STUB_MODE", "long");
    start(&fx);
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    let why = s(&w, "reason");
    assert!(
        why.starts_with("the worker was denied: Allow: Bash(sed -i xxx"),
        "{why}"
    );
    assert_eq!(
        why.chars().count(),
        "the worker was denied: ".len() + 200,
        "{why}"
    );
    assert!(feed(&fx).is_empty());
    assert!(w.get("ask").is_none_or(|a| a == &Value::Null));
}

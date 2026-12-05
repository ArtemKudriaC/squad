use squad_core::json::{parse, Value};
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-parity-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn squad(root: &Path, args: &[&str], stdin: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_PROJECT", "p")
        .env(
            "CLAUDE_CODE_SESSION_ID",
            "5e55e55e-0000-4000-8000-00000000000a",
        )
        .env("SQUAD_SERVICE_MANAGER", "launchd")
        .env("SQUAD_SERVICE_COMMAND", root.join("fake-ctl"))
        .env("TZ", "UTC")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_NOW")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    feed(c.spawn().unwrap(), stdin)
}

fn feed(mut child: Child, stdin: &str) -> Output {
    let w = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    if let Err(e) = w {
        assert_eq!(
            e.kind(),
            ErrorKind::BrokenPipe,
            "stdin write failed; only a closed pipe (the child read all it needed) is fine: {e}"
        );
    }
    child.wait_with_output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn json(root: &Path, rel: &str) -> Value {
    parse(&fs::read_to_string(root.join(rel)).unwrap()).unwrap()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

const CARD: &str = "---\ntitle: Card k\nrepo: app\n---\nk\n";
const WORKER: &str = "#!/bin/sh\nd=\"$(dirname \"$0\")/..\"\necho \"$1 $SQUAD_PROJECT $SQUAD_ATTEMPT $SQUAD_DISPATCH\" > \"$d/ran.t\"\nmv \"$d/ran.t\" \"$d/ran\"\n";

fn project(root: &Path, squad_yaml: &str) {
    put(
        root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(root, ".claude/squad/p/watch.pid", "1\n");
    put(root, ".claude/squad/p/cards/k.md", CARD);
    put(root, ".claude/squad/p/applied/squad.yaml", squad_yaml);
    put(root, "bin/work", WORKER);
    fs::set_permissions(root.join("bin/work"), fs::Permissions::from_mode(0o755)).unwrap();
}

const WITH_WORKER: &str =
    "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/work, \"{key}\"]\n";

#[test]
fn run_starts_a_queued_card_through_the_engine_as_python_does() {
    let root = tmp("run");
    project(&root, WITH_WORKER);
    put(
        &root,
        ".claude/squad/p/workers/k.json",
        "{\"key\": \"k\", \"repo\": \"app\", \"status\": \"queued\", \"hold\": \"slots\", \"reason\": \"3 workers run\", \"dispatch\": \"d0\", \"attempt\": 1}",
    );
    let o = squad(&root, &["run", "p", "k"], "");
    assert_eq!(
        (out(&o).as_str(), err(&o).as_str(), o.status.code()),
        ("started k (app)\n", "", Some(0))
    );
    let w = json(&root, ".claude/squad/p/workers/k.json");
    assert_eq!(s(&w, "status"), "running");
    assert_eq!(w.get("attempt"), Some(&Value::int(2)));
    assert_eq!(s(&w, "retry_of"), "d0");
    assert!(w.get("hold").is_none() && w.get("reason").is_none());
    assert!(w.get("pid").and_then(Value::as_f64).is_some());
    let end = Instant::now() + Duration::from_secs(10);
    while !root.join("ran").is_file() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(20));
    }
    let ran = fs::read_to_string(root.join("ran")).unwrap();
    assert_eq!(ran, format!("k p 2 {}\n", s(&w, "dispatch")));
    let events = fs::read_to_string(root.join(".claude/squad/p/cards/k.events.jsonl")).unwrap();
    let ev = parse(events.lines().next().unwrap()).unwrap();
    assert_eq!(
        (s(&ev, "type"), s(&ev, "actor"), s(&ev, "text")),
        ("run", "lead-p", "started k (app)")
    );
    let batch = json(&root, ".claude/squad/p/batches/1.json");
    assert_eq!(batch.get("keys"), Some(&Value::Arr(vec![Value::str("k")])));
    assert!(!root.join(".claude/squad/p/queue.json").exists());
}

#[test]
fn run_with_no_key_prints_the_usage_and_a_bad_project_exits_1() {
    let root = tmp("usage");
    project(&root, WITH_WORKER);
    let o = squad(&root, &["run", "p"], "");
    assert_eq!(
        (out(&o).as_str(), o.status.code()),
        ("usage: bin/squad run <project> <key>...\n", Some(0))
    );
    let o = squad(&root, &["run", "P!"], "");
    assert_eq!(
        (err(&o).as_str(), o.status.code()),
        ("usage: bin/squad run <project> ...\n", Some(1))
    );
}

#[test]
fn run_with_no_worker_command_refuses_and_keeps_no_slot() {
    let root = tmp("no-command");
    project(
        &root,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  workers:\n    max: 2\n",
    );
    let o = squad(&root, &["run", "p", "k"], "");
    assert_eq!(
        out(&o),
        "refused k: bin/drain did not start (no worker command; set spec.worker.command in p/squad.yaml, then run squad apply p)\nbatch 1 finished; the lead has a wake in inbox/\n"
    );
    let w = json(&root, ".claude/squad/p/workers/k.json");
    assert_eq!(s(&w, "status"), "failed");
    assert!(!root.join("ran").exists());
}

#[test]
fn an_applied_squad_yaml_takes_rust_and_config_shows_its_source() {
    let root = tmp("rust");
    let yaml = "apiVersion: squad/v1\nkind: Squad\nspec:\n  rust: true\n";
    put(&root, ".claude/squad/p/squad.yaml", yaml);
    assert!(out(&squad(&root, &["config", "p"], "")).contains("\nrust: false  # default\n"));
    let o = squad(&root, &["apply", "p"], "");
    assert_eq!(err(&o), "");
    let o = squad(&root, &["config", "p"], "");
    assert!(out(&o).contains("\nrust: true  # applied\n"), "{}", out(&o));
    let o = squad(&root, &["config", "p", "--json"], "");
    let row = parse(&out(&o)).unwrap().get("rust").cloned().unwrap();
    assert_eq!(row.get("value"), Some(&Value::Bool(true)));
    assert_eq!(s(&row, "source"), "applied");
    let file = root.join(".claude/squad/p/squad.yaml");
    for (text, why) in [
        (
            "  rust: maybe\n",
            "4: spec.rust is maybe, not true or false",
        ),
        ("  rust: true\n  rusty: true\n", "5: unknown key spec.rusty"),
    ] {
        put(
            &root,
            ".claude/squad/p/squad.yaml",
            &format!("apiVersion: squad/v1\nkind: Squad\nspec:\n{text}"),
        );
        let o = squad(&root, &["apply", "p"], "");
        assert_eq!(o.status.code(), Some(1));
        assert_eq!(err(&o), format!("{}:{why}\n", file.display()));
        assert!(out(&squad(&root, &["config", "p"], "")).contains("\nrust: true  # applied\n"));
    }
}

fn setup_home(name: &str) -> PathBuf {
    let home = tmp(name);
    put(&home, "fake-ctl", "#!/bin/sh\nexit 0\n");
    fs::set_permissions(home.join("fake-ctl"), fs::Permissions::from_mode(0o755)).unwrap();
    home
}

fn jobs_file(home: &Path, dir: &str) {
    put(
        home,
        &format!("{dir}/.claude/squad/jobs.yaml"),
        include_str!("fixtures/setup/jobs.yaml"),
    );
}

fn checkout(home: &Path, dir: &str, programs: &[&str]) {
    fs::create_dir_all(home.join(dir).join(".git")).unwrap();
    for p in programs {
        put(home, &format!("{dir}/{p}"), "#!/bin/sh\n");
    }
}

#[test]
fn setup_refuses_a_job_whose_command_is_not_in_its_project() {
    let home = setup_home("setup-missing");
    checkout(&home, "squad", &[]);
    jobs_file(&home, "squad");
    put(
        &home,
        "a",
        "name: mac\nprojects: squad=~/squad\njobs: drain\n",
    );
    let o = squad(&home, &["setup", "--answers", "a"], "");
    assert_eq!(o.status.code(), Some(1), "{}", out(&o));
    let path = home.join("squad/bin/drain");
    assert_eq!(
        err(&o),
        format!(
            "squad: jobs: job drain runs bin/drain in project squad, and {} does not exist\n",
            path.display()
        )
    );
    assert!(!home.join(".config/squad/machine.yaml").exists());
    checkout(&home, "squad", &["bin/drain"]);
    let o = squad(&home, &["setup", "--answers", "a"], "");
    assert!(o.status.success(), "{}", err(&o));
    let yaml = home.join(".config/squad/machine.yaml");
    let text = fs::read_to_string(&yaml)
        .unwrap()
        .replace("[bin/drain]", "[timeout, 90m, bin/drain]");
    fs::write(&yaml, text).unwrap();
    put(
        &home,
        "b",
        "name: mac\nprojects: other=~/other\njobs: drain\n",
    );
    checkout(&home, "other", &[]);
    jobs_file(&home, "other");
    let o = squad(&home, &["setup", "--answers", "b"], "");
    let path = home.join("other/bin/drain");
    assert_eq!(
        err(&o),
        format!("squad setup: dropped schedule drain: it moves to project other, and {} does not exist there\n", path.display())
    );
}

#[test]
fn setup_accepts_a_missing_job_command_outside_a_git_checkout_with_one_warning() {
    let home = setup_home("setup-warn");
    fs::create_dir_all(home.join("plain")).unwrap();
    jobs_file(&home, "plain");
    let o = squad(&home, &["setup"], "mac\nplain=~/plain\ndrain\nno\n");
    assert!(o.status.success(), "{}", err(&o));
    let warning = format!(
        "squad setup: warning: job drain runs bin/drain in project plain, and {} does not exist; {} is not a git checkout\n",
        home.join("plain/bin/drain").display(),
        home.join("plain").display()
    );
    assert!(err(&o).contains(&warning), "{}", err(&o));
    assert_eq!(err(&o).matches("warning").count(), 1, "{}", err(&o));
    let m = squad_core::config::parse_machine(
        &fs::read_to_string(home.join(".config/squad/machine.yaml")).unwrap(),
    )
    .unwrap();
    let runs: Vec<(&str, &str)> = m
        .schedules
        .iter()
        .map(|s| (s.name.as_str(), s.project.as_str()))
        .collect();
    assert_eq!(runs, [("drain", "plain")]);
}

#[test]
fn setup_moves_the_chosen_schedules_to_a_new_project_and_drops_one_it_lacks() {
    let home = setup_home("setup-move");
    checkout(&home, "old", &["bin/drain", "bin/auto-push"]);
    checkout(&home, "new", &["bin/drain"]);
    jobs_file(&home, "old");
    jobs_file(&home, "new");
    put(
        &home,
        "a",
        "name: mac\nprojects: old=~/old\njobs: drain auto-push\n",
    );
    let o = squad(&home, &["setup", "--answers", "a"], "");
    assert!(o.status.success(), "{}", err(&o));
    put(
        &home,
        "a",
        "name: mac\nprojects: new=~/new\njobs: drain auto-push\n",
    );
    let o = squad(&home, &["setup", "--answers", "a"], "");
    assert!(o.status.success(), "{}", err(&o));
    let gone = home.join("new/bin/auto-push");
    assert_eq!(
        err(&o),
        format!(
            "squad setup: dropped schedule auto-push: it moves to project new, and {} does not exist there\n",
            gone.display()
        )
    );
    let m = squad_core::config::parse_machine(
        &fs::read_to_string(home.join(".config/squad/machine.yaml")).unwrap(),
    )
    .unwrap();
    let runs: Vec<(&str, &str)> = m
        .schedules
        .iter()
        .map(|s| (s.name.as_str(), s.project.as_str()))
        .collect();
    assert_eq!(runs, [("drain", "new")]);
    let names: Vec<&str> = m.projects.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["new"]);
}

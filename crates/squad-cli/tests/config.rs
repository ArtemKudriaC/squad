use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-config-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::create_dir_all(d.join(".config/squad")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env_remove("SQUAD_MACHINE")
        .env("HOME", root)
        .env_remove("SQUAD_LOAD_MAX")
        .env_remove("SQUAD_KEY")
        .env_remove("SQUAD_LEASE_SEC")
        .env_remove("SQUAD_HEARTBEAT_MAX_SEC")
        .env_remove("SQUAD_WATCH_SEC")
        .env_remove("SQUAD_LIMIT_SEC");
    c.envs(env.iter().copied()).output().unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn cpus() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

const PROJECT: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  lead: lead-1\n  workers:\n    max: 2\n  test:\n    command: cargo test\n  secrets:\n    TOKEN: env:TOKEN\n";
const MACHINE: &str = "apiVersion: squad/v1\nkind: Machine\nspec:\n  workers:\n    max: 4\n  load:\n    max: 3.5\n  projects:\n  - name: p\n    path: ~/.claude/squad/p\n";

#[test]
fn defaults_show_their_source() {
    let root = tmp("defaults");
    let o = squad(&root, &["config", "p"], &[]);
    assert_eq!(err(&o), "");
    assert!(o.status.success());
    let load = format!(
        "machine.load.max: {}.0  # default 2 x {} CPUs",
        2 * cpus(),
        cpus()
    );
    assert_eq!(
        out(&o),
        format!(
            "name: \"\"  # default\nlead: \"\"  # default\ntest.command: []  # default\ncardsDir: cards  # default\nrepos: []  # default\nworker.command: []  # default\nworker.resume: [\"--resume\", \"{{session}}\"]  # default\nrust: false  # default\nwatch.passSeconds: 300  # default\nwatch.quietAskSeconds: 900  # default\nwatch.quietStopSeconds: 1800  # default\nwatch.sleepMinSeconds: 60  # default\nlease.seconds: 300  # default\nlease.heartbeatMaxSeconds: 3600  # default\nretries.restartMax: 3  # default\nretries.maxFailures: 3  # default\nretries.usageLimitHoldSeconds: 600  # default\nattachments.maxBytes: 20971520  # default\nstarts.perWeek: 0  # default\nworkers.max: 3  # default\nmachine.workers.max: 6  # default\n{load}\n"
        )
    );
}

#[test]
fn applied_values_show_their_source_and_env_wins_for_load() {
    let root = tmp("files");
    let state = root.join(".claude/squad");
    fs::write(state.join("p/squad.yaml"), PROJECT).unwrap();
    fs::write(root.join(".config/squad/machine.yaml"), MACHINE).unwrap();
    assert!(squad(&root, &["apply", "p"], &[]).status.success());
    let o = squad(&root, &["config", "p"], &[]);
    assert_eq!(err(&o), "");
    let text = out(&o);
    let mf = root
        .join(".config/squad/machine.yaml")
        .display()
        .to_string();
    for line in [
        "name: p  # applied".to_string(),
        "lead: lead-1  # applied".to_string(),
        "test.command: [\"cargo\", \"test\"]  # applied".to_string(),
        "secrets.TOKEN: env:TOKEN  # applied".to_string(),
        "workers.max: 2  # applied".to_string(),
        format!("machine.workers.max: 4  # machine {mf}:5"),
        format!("machine.load.max: 3.5  # machine {mf}:7"),
        format!("machine.project.path: ~/.claude/squad/p  # machine {mf}:9"),
    ] {
        assert!(text.lines().any(|l| l == line), "{line} not in\n{text}");
    }
    let o = squad(&root, &["config", "p"], &[("SQUAD_LOAD_MAX", "9")]);
    assert!(out(&o).contains("machine.load.max: 9.0  # env:SQUAD_LOAD_MAX\n"));
}

#[test]
fn a_model_json_worker_cap_counts_and_a_python_config_json_does_not() {
    let root = tmp("state");
    let state = root.join(".claude/squad");
    fs::write(state.join("p/model.json"), r#"{"workers": 5}"#).unwrap();
    fs::write(state.join("config.json"), r#"{"max_workers": 9}"#).unwrap();
    let text = out(&squad(&root, &["config", "p"], &[]));
    let mj = state.join("p/model.json").display().to_string();
    assert!(
        text.contains(&format!("workers.max: 5  # state {mj}\n")),
        "{text}"
    );
    assert!(
        text.contains("machine.workers.max: 6  # default\n"),
        "{text}"
    );
}

#[test]
fn json_maps_each_key_to_value_source_and_at() {
    let root = tmp("json");
    fs::write(root.join(".claude/squad/p/squad.yaml"), PROJECT).unwrap();
    assert!(squad(&root, &["apply", "p"], &[]).status.success());
    let o = squad(&root, &["config", "p", "--json"], &[]);
    assert!(o.status.success());
    let v = parse(&out(&o)).unwrap();
    let row = v.get("workers.max").unwrap();
    assert_eq!(row.get("value"), Some(&Value::int(2)));
    assert_eq!(row.get("source"), Some(&Value::str("applied")));
    let at = root
        .join(".claude/squad/p/applied/squad.yaml:8")
        .display()
        .to_string();
    assert_eq!(row.get("at"), Some(&Value::str(&at)));
    let m = v.get("machine.workers.max").unwrap();
    assert_eq!(m.get("source"), Some(&Value::str("default")));
    assert_eq!(m.get("at"), Some(&Value::str("")));
}

fn refused(root: &Path, args: &[&str], file: &Path, line: &str) {
    let o = squad(root, args, &[]);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert_eq!(err(&o), format!("{}:{line}\n", file.display()));
    assert_eq!(out(&o), "");
}

#[test]
fn a_bad_project_file_is_refused_with_its_line() {
    let root = tmp("bad-project");
    let f = root.join(".claude/squad/p/squad.yaml");
    let head = "apiVersion: squad/v1\nkind: Squad\nspec:\n";
    for (body, line) in [
        ("  wrkers: 4\n", "4: unknown key spec.wrkers"),
        ("  workers: 3\n", "4: spec.workers must be a mapping"),
        (
            "  workers:\n    max: 0\n",
            "5: spec.workers.max is 0, not a whole number from 1 to 10",
        ),
        (
            "  workers:\n    max: -2\n",
            "5: spec.workers.max is -2, not a whole number from 1 to 10",
        ),
        (
            "  secrets:\n    T: s3cret\n",
            "5: spec.secrets.T is a value; give a reference: env:NAME or keychain:NAME",
        ),
    ] {
        fs::write(&f, format!("{head}{body}")).unwrap();
        refused(&root, &["validate", "p"], &f, line);
        refused(&root, &["apply", "p"], &f, line);
    }
}

#[test]
fn a_bad_machine_file_is_refused_with_its_line() {
    let root = tmp("bad-machine");
    let f = root.join(".config/squad/machine.yaml");
    let head = "apiVersion: squad/v1\nkind: Machine\nspec:\n";
    for (body, line) in [
        ("  colour: red\n", "4: unknown key spec.colour"),
        ("  load: high\n", "4: spec.load must be a mapping"),
        ("  workers:\n    max: 0\n", "5: spec.workers.max is 0, not a whole number from 1 to 20"),
        ("  load:\n    max: -1\n", "5: spec.load.max is -1, not a number above 0"),
        (
            "  secrets:\n    SLACK: xoxb-123\n",
            "5: spec.secrets.SLACK holds a secret as a value; give a reference: env:NAME or keychain:NAME",
        ),
        (
            "  projects:\n  - name: p\n    path: ~/nowhere\n",
            "5: project p: path ~/nowhere does not exist",
        ),
        (
            "  schedules:\n  - name: a\n    every: 1m\n    command: x\n  - name: a\n    at: \"02:00\"\n    command: y\n",
            "8: schedule a is set twice (first at line 5)",
        ),
    ] {
        fs::write(&f, format!("{head}{body}")).unwrap();
        refused(&root, &["config", "p"], &f, line);
        refused(&root, &["tick", "p"], &f, line);
    }
}

#[test]
fn usage_errors_exit_2() {
    let root = tmp("usage");
    for args in [
        &["config"][..],
        &["config", "P"],
        &["config", "p", "--yaml"],
    ] {
        assert_eq!(squad(&root, args, &[]).status.code(), Some(2));
    }
}

#[test]
fn a_machine_file_named_by_env_must_exist() {
    let root = tmp("env-file");
    let f = root.join("machnie.yaml");
    let o = squad(
        &root,
        &["config", "p"],
        &[("SQUAD_MACHINE", f.to_str().unwrap())],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).starts_with(&format!("{}:0: ", f.display())),
        "{}",
        err(&o)
    );
    fs::write(
        &f,
        "apiVersion: squad/v1\nkind: Machine\nspec:\n  workers:\n    max: 2\n",
    )
    .unwrap();
    let o = squad(
        &root,
        &["config", "p"],
        &[("SQUAD_MACHINE", f.to_str().unwrap())],
    );
    assert!(out(&o).contains(&format!(
        "machine.workers.max: 2  # machine {}:5",
        f.display()
    )));
}

#[test]
fn an_edit_that_changes_only_a_source_into_is_planned_and_applied() {
    let root = tmp("sources-into");
    let file = root.join(".claude/squad/p/squad.yaml");
    let spec = |into: &str| {
        format!("{PROJECT}  sources:\n  - name: gl\n    kind: gitlab-issues\n    into: {into}\n")
    };
    fs::write(&file, spec("owner")).unwrap();
    assert!(squad(&root, &["apply", "p"], &[]).status.success());
    fs::write(&file, spec("lead")).unwrap();
    let o = squad(&root, &["plan", "p"], &[]);
    assert_eq!(o.status.code(), Some(2), "plan: {}", err(&o));
    let plan = out(&o);
    assert!(plan.starts_with("sources "), "{plan}");
    assert!(plan.contains("\"into\": \"lead\""), "{plan}");
    let o = squad(&root, &["apply", "p"], &[]);
    assert!(o.status.success(), "apply: {}", err(&o));
    let shown = parse(&out(&squad(&root, &["show", "p", "--json"], &[]))).unwrap();
    let Some(Value::Arr(list)) = shown.get("sources") else {
        panic!("{shown:?}")
    };
    assert_eq!(list[1].get("into").and_then(Value::as_str), Some("lead"));
    assert_eq!(squad(&root, &["plan", "p"], &[]).status.code(), Some(0));
}

use squad_core::json::{parse, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Output, Stdio};

const ENV: [&str; 5] = [
    "SQUAD_LEASE_SEC",
    "SQUAD_HEARTBEAT_MAX_SEC",
    "SQUAD_WATCH_SEC",
    "SQUAD_LIMIT_SEC",
    "SQUAD_LOAD_MAX",
];

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-code-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_MACHINE")
        .env("CLAUDECODE", "1")
        .env("SQUAD_KEY", "tester")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for k in ENV {
        c.env_remove(k);
    }
    c.envs(env.iter().copied());
    let mut child = c.spawn().unwrap();
    feed(child.stdin.take().unwrap());
    child.wait_with_output().unwrap()
}

fn feed(mut stdin: ChildStdin) {
    if let Err(e) = stdin.write_all(b"{}") {
        assert_eq!(e.kind(), std::io::ErrorKind::BrokenPipe, "{e}");
    }
}

#[test]
fn a_command_that_exits_before_reading_stdin_is_no_failure() {
    let root = tmp("early-exit");
    let mut child = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["plan", "p"])
        .env("SQUAD_ROOT", &root)
        .env("HOME", &root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    child.wait().unwrap();
    feed(stdin);
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn spec(root: &Path, text: &str) -> PathBuf {
    let f = root.join(".claude/squad/p/squad.yaml");
    fs::write(&f, text).unwrap();
    f
}

const GOOD: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  workers:\n    max: 4\n  lease:\n    seconds: 120\n";

#[test]
fn validate_exits_1_with_the_file_line_and_reason() {
    let root = tmp("validate");
    let o = squad(&root, &["validate", "p"], &[]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(out(&o), "p: no squad.yaml; every value is its default\n");
    let f = spec(&root, GOOD);
    let o = squad(&root, &["validate", "p"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(out(&o), format!("{}: valid\n", f.display()));
    for (text, why) in [
        (
            "apiVersion: squad/v1\nkind: Runner\n",
            "2: kind Runner: reserved, not supported yet",
        ),
        (
            "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: q\n",
            "4: metadata.name is q, not the project dir name p",
        ),
        (
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  lease:\n    seconds: 0\n",
            "5: spec.lease.seconds is 0, not a whole number above 0",
        ),
    ] {
        spec(&root, text);
        let o = squad(&root, &["validate", "p"], &[]);
        assert_eq!(o.status.code(), Some(1));
        assert_eq!(err(&o), format!("{}:{why}\n", f.display()));
        assert_eq!(out(&o), "");
    }
}

#[test]
fn plan_and_diff_exit_2_on_a_change_and_0_after_apply() {
    let root = tmp("plan");
    spec(&root, GOOD);
    let o = squad(&root, &["plan", "p"], &[]);
    assert_eq!(o.status.code(), Some(2), "{}", err(&o));
    assert!(out(&o).contains("workers.max (none) -> 4\n"), "{}", out(&o));
    assert!(out(&o).ends_with("affects no running worker\n"));
    assert!(!root.join(".claude/squad/p/applied").exists());

    let o = squad(&root, &["apply", "p"], &[]);
    assert_eq!(o.status.code(), Some(0), "{}", err(&o));
    assert_eq!(
        fs::read_to_string(root.join(".claude/squad/p/applied/squad.yaml")).unwrap(),
        GOOD
    );
    for cmd in ["plan", "diff"] {
        let o = squad(&root, &[cmd, "p"], &[]);
        assert_eq!(o.status.code(), Some(0));
        assert_eq!(out(&o), "no change\n");
    }

    fs::create_dir_all(root.join(".claude/squad/p/workers")).unwrap();
    fs::write(
        root.join(".claude/squad/p/workers/k.json"),
        r#"{"key": "k", "status": "running"}"#,
    )
    .unwrap();
    spec(&root, &GOOD.replace("seconds: 120", "seconds: 60"));
    let o = squad(&root, &["diff", "p"], &[]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(
        out(&o),
        "lease.seconds 120 -> 60\naffects running workers: k\n"
    );
    spec(&root, "apiVersion: squad/v1\nkind: Squad\n---\n");
    assert_eq!(squad(&root, &["plan", "p"], &[]).status.code(), Some(1));
    for args in [&["plan", "P"][..], &["diff"], &["validate", "p", "x"]] {
        assert_eq!(squad(&root, args, &[]).status.code(), Some(2));
    }
}

#[test]
fn apply_records_who_changed_what_once() {
    let root = tmp("apply");
    spec(&root, GOOD);
    assert!(squad(&root, &["apply", "p"], &[]).status.success());
    let log = root.join(".claude/squad/p/events.jsonl");
    let first = fs::read_to_string(&log).unwrap();
    let ev = parse(first.trim_end()).unwrap();
    assert_eq!(ev.get("type"), Some(&Value::str("config.applied")));
    assert_eq!(ev.get("actor"), Some(&Value::str("worker-tester")));
    let o = squad(&root, &["apply", "p"], &[]);
    assert_eq!(out(&o), "no change\n");
    assert_eq!(fs::read_to_string(&log).unwrap(), first);
    spec(&root, &GOOD.replace("max: 4", "max: 5"));
    let o = squad(&root, &["apply", "p"], &[]);
    assert_eq!(out(&o), "workers.max 4 -> 5\naffects no running worker\n");
    assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 2);
}

#[test]
fn config_names_applied_env_and_default_and_json_says_the_same() {
    let root = tmp("config");
    spec(&root, GOOD);
    let o = squad(&root, &["config", "p"], &[]);
    assert!(
        out(&o).contains("lease.seconds: 300  # default\n"),
        "{}",
        out(&o)
    );
    squad(&root, &["apply", "p"], &[]);
    let env = [
        ("SQUAD_HEARTBEAT_MAX_SEC", "1200"),
        ("SQUAD_WATCH_SEC", "30"),
        ("SQUAD_LIMIT_SEC", "90"),
    ];
    let text = out(&squad(&root, &["config", "p"], &env));
    for line in [
        "workers.max: 4  # applied",
        "lease.seconds: 120  # applied",
        "lease.heartbeatMaxSeconds: 1200  # env:SQUAD_HEARTBEAT_MAX_SEC",
        "watch.passSeconds: 30  # env:SQUAD_WATCH_SEC",
        "retries.usageLimitHoldSeconds: 90  # env:SQUAD_LIMIT_SEC",
        "retries.maxFailures: 3  # default",
    ] {
        assert!(text.lines().any(|l| l == line), "{line} not in\n{text}");
    }
    let o = squad(&root, &["config", "p"], &[("SQUAD_LEASE_SEC", "45")]);
    assert!(out(&o).contains("lease.seconds: 45  # env:SQUAD_LEASE_SEC\n"));
    let json = parse(&out(&squad(&root, &["config", "p", "--json"], &env))).unwrap();
    for (key, value, source) in [
        ("lease.seconds", Value::int(120), "applied"),
        ("watch.passSeconds", Value::int(30), "env:SQUAD_WATCH_SEC"),
        ("attachments.maxBytes", Value::int(20_971_520), "default"),
    ] {
        let row = json.get(key).unwrap();
        assert_eq!(row.get("value"), Some(&value), "{key}");
        assert_eq!(row.get("source"), Some(&Value::str(source)), "{key}");
    }
    let o = squad(&root, &["config", "p"], &[("SQUAD_WATCH_SEC", "never")]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "squad: SQUAD_WATCH_SEC is \"never\", not a number above 0\n"
    );
}

#[test]
fn the_lease_hook_renews_for_the_applied_lease_seconds() {
    let root = tmp("lease");
    let until = |root: &Path| {
        let f = root.join(".claude/squad/p/leases/k.json");
        let v = parse(&fs::read_to_string(f).unwrap()).unwrap();
        let t = |k: &str| squad_core::epoch(v.get(k).and_then(Value::as_str).unwrap()).unwrap();
        t("until") - t("at")
    };
    spec(&root, GOOD);
    assert!(squad(&root, &["lease", "p", "k"], &[]).status.success());
    assert_eq!(until(&root), 300.0);
    squad(&root, &["apply", "p"], &[]);
    assert!(squad(&root, &["lease", "p", "k"], &[]).status.success());
    assert_eq!(until(&root), 120.0);
    assert!(
        squad(&root, &["lease", "p", "k"], &[("SQUAD_LEASE_SEC", "30")])
            .status
            .success()
    );
    assert_eq!(until(&root), 30.0);
    for cmd in [&["lease", "p", "k"][..], &["tick", "p"], &["watch", "p"]] {
        let o = squad(&root, cmd, &[("SQUAD_LEASE_SEC", "soon")]);
        assert_eq!(o.status.code(), Some(1), "{cmd:?}");
        assert_eq!(
            err(&o),
            "squad: SQUAD_LEASE_SEC is \"soon\", not a number above 0\n"
        );
    }
    fs::write(root.join(".claude/squad/p/applied/squad.yaml"), "kind: [").unwrap();
    let o = squad(&root, &["lease", "p", "k"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(err(&o).contains("p/applied/squad.yaml:"), "{}", err(&o));
    assert_eq!(until(&root), 30.0);
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const T0: &str = "2026-12-05T12:00:00Z";
const SQUAD_YAML: &str = "apiVersion: squad/v1\nkind: Squad\nspec:\n  workers:\n    max: 2\n";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-wake-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::canonicalize(d).unwrap()
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap_or_default()
}

fn script(root: &Path, rel: &str, body: &str) {
    put(root, rel, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(root.join(rel), fs::Permissions::from_mode(0o755)).unwrap();
}

fn fixture(name: &str) -> String {
    let f = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/wake")
        .join(name);
    fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))
}

fn machine(root: &Path, notify: bool, per_hour: u32) {
    let push = if notify {
        format!(
            "  notify:\n    command: [{}, \"{{text}}\"]\n    maxPerHour: {per_hour}\n",
            root.join("bin/notify").display()
        )
    } else {
        String::new()
    };
    put(
        root,
        "machine.yaml",
        &format!(
            "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n{push}  coordinator:\n    command: [{}]\n",
            root.join("bin/coord").display()
        ),
    );
    script(
        root,
        "bin/notify",
        &format!(
            "printf '%s\\n' \"$1\" >> {}",
            root.join("pushes.log").display()
        ),
    );
    script(
        root,
        "bin/coord",
        &format!(
            "printf '%s %s\\n%s\\n---\\n' \"$SQUAD_ROLE\" \"$SQUAD_PROJECT\" \"$1\" >> {}",
            root.join("coord.log").display()
        ),
    );
}

fn project(root: &Path, workers: &[(&str, &str)], batch: &[&str]) {
    put(
        root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(root, ".claude/squad/p/squad.yaml", SQUAD_YAML);
    for (key, json) in workers {
        put(root, &format!(".claude/squad/p/workers/{key}.json"), json);
        put(
            root,
            &format!(".claude/squad/p/cards/{key}.md"),
            &format!("---\ntitle: {key}\nrepo: app\n---\n{key}\n"),
        );
    }
    let keys: Vec<String> = batch.iter().map(|k| format!("\"{k}\"")).collect();
    put(
        root,
        ".claude/squad/p/batches/1.json",
        &format!(
            "{{\"id\": 1, \"started\": \"{T0}\", \"keys\": [{}], \"finished\": null, \"report\": null}}",
            keys.join(", ")
        ),
    );
}

fn squad(root: &Path, args: &[&str], now: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_MACHINE", root.join("machine.yaml"))
        .env("SQUAD_NOW", now)
        .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
        .env("TZ", "UTC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_FORGE_COMMAND")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn watch(root: &Path, now: &str) -> Output {
    let o = squad(root, &["watch", "p"], now);
    assert_eq!(o.status.code(), Some(0), "{}{}", out(&o), err(&o));
    let lock = squad_core::json::parse(&read(root, ".claude/squad/coordinator.lock"));
    if let Some(l) = lock
        .ok()
        .filter(|l| l.get("project").and_then(|v| v.as_str()) == Some("p"))
    {
        let pid = l.get("pid").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while squad_adapters::pid_alive(pid) && std::time::Instant::now() < end {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
    o
}

fn wakes(root: &Path) -> Vec<String> {
    let mut f: Vec<String> = fs::read_dir(root.join(".claude/squad/p/inbox"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.ends_with(".md"))
                .collect()
        })
        .unwrap_or_default();
    f.sort();
    f
}

fn lines(root: &Path, rel: &str) -> Vec<String> {
    read(root, rel).lines().map(String::from).collect()
}

fn owner_pushes(root: &Path) -> Vec<String> {
    let mut all = lines(root, "pushes.log");
    all.retain(|l| l != "p: bad: unmet: unmet");
    all
}

fn starts(root: &Path) -> usize {
    let count = || read(root, "coord.log").matches("coordinator p\n").count();
    let (mut seen, mut same) = (count(), 0);
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let now = count();
        same = if now == seen { same + 1 } else { 0 };
        seen = now;
        if same >= 6 {
            break;
        }
    }
    seen
}

fn mixed(root: &Path) {
    project(
        root,
        &[
            ("own", &fixture("own.json")),
            ("blk", &fixture("blk.json")),
            ("bad", &fixture("bad.json")),
            ("ok", &fixture("ok.json")),
        ],
        &["own", "blk", "bad", "ok"],
    );
    put(
        root,
        ".claude/squad/p/cards/blk.events.jsonl",
        &fixture("blk.label.json"),
    );
}

#[test]
fn a_finished_batch_pushes_every_finished_card_and_wakes_the_coordinator() {
    let root = tmp("mixed");
    machine(&root, true, 6);
    mixed(&root);
    let o = watch(&root, T0);
    assert!(
        out(&o).contains("batch 1 finished; the lead has a wake in inbox/"),
        "{}",
        out(&o)
    );
    let pushes = lines(&root, "pushes.log");
    assert_eq!(pushes.len(), 4, "{pushes:?}");
    assert!(
        pushes[0].starts_with("p: own: owner-needed: judge path"),
        "{pushes:?}"
    );
    assert!(
        pushes[1].starts_with("p: blk: owner-needed: "),
        "{pushes:?}"
    );
    assert_eq!(pushes[2], "p: bad: unmet: unmet", "{pushes:?}");
    assert_eq!(pushes[3], "p: ok: done", "{pushes:?}");
    for p in &pushes[..2] {
        assert!(
            p.chars().count() <= 200 && p.ends_with("squad needs-you"),
            "{p}"
        );
    }
    let files = wakes(&root);
    assert_eq!(files.len(), 1, "{files:?}");
    let wake = read(&root, &format!(".claude/squad/p/inbox/{}", files[0]));
    assert!(
        wake.contains("- bad: status unmet, outcome_label "),
        "{wake}"
    );
    assert!(wake.contains(", run r-1, reason: unmet"), "{wake}");
    for card in ["- own:", "- blk:", "- ok:"] {
        assert!(!wake.contains(card), "{card} in {wake}");
    }
    assert!(
        !wake.contains("bin/squad") && !wake.contains("report"),
        "{wake}"
    );
    assert!(wake.contains("squad status p --json"), "{wake}");
    assert!(
        wake.contains(&format!("squad inbox p --consume {}", files[0])),
        "{wake}"
    );
    let coord = read(&root, "coord.log");
    assert_eq!(starts(&root), 1, "{coord}");
    assert!(
        coord.contains(&format!("squad inbox p --consume {}\n---\n", files[0])),
        "the prompt ends with the consume command: {coord}"
    );
    assert_eq!(
        read(&root, ".claude/squad/notify.jsonl")
            .matches("\"kind\": \"push\"")
            .count(),
        4
    );

    watch(&root, "2026-12-05T12:05:00Z");
    assert_eq!(lines(&root, "pushes.log").len(), 4, "a key pushes once");
    assert_eq!(starts(&root), 1, "no second start inside 15 minutes");
}

#[test]
fn a_routine_batch_pushes_only_the_done_card_writes_no_wake_and_starts_no_coordinator() {
    let root = tmp("routine");
    machine(&root, true, 6);
    project(
        &root,
        &[
            ("ok", &fixture("ok.json")),
            ("gone", &fixture("cancelled.json")),
        ],
        &["ok", "gone"],
    );
    let o = watch(&root, T0);
    assert!(
        out(&o).contains("batch 1 finished; nothing waits on the lead"),
        "{}",
        out(&o)
    );
    assert!(wakes(&root).is_empty());
    assert_eq!(lines(&root, "pushes.log"), vec!["p: ok: done".to_string()]);
    assert_eq!(read(&root, "coord.log"), "");
}

#[test]
fn with_no_notify_command_the_watch_pushes_nothing_and_says_so_once_per_pass() {
    let root = tmp("no-notify");
    machine(&root, false, 6);
    mixed(&root);
    let o = watch(&root, T0);
    let e = err(&o);
    let said: Vec<&str> = e
        .lines()
        .filter(|l| l.contains("spec.notify.command"))
        .collect();
    assert_eq!(said.len(), 1, "{}", err(&o));
    assert_eq!(read(&root, "pushes.log"), "");
    let o = watch(&root, "2026-12-05T12:01:00Z");
    assert_eq!(
        err(&o).matches("spec.notify.command").count(),
        1,
        "{}",
        err(&o)
    );
}

#[test]
fn inbox_reads_without_consuming_and_consume_marks_one_file() {
    let root = tmp("consume");
    machine(&root, true, 6);
    put(
        &root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(&root, ".claude/squad/p/squad.yaml", SQUAD_YAML);
    put(&root, ".claude/squad/p/inbox/a-batch-1.md", "one\n");
    put(&root, ".claude/squad/p/inbox/b-batch-2.md", "two\n");
    let o = squad(&root, &["inbox", "p"], T0);
    assert_eq!(
        out(&o),
        "## a-batch-1.md\n\none\n\n## b-batch-2.md\n\ntwo\n"
    );
    assert_eq!(read(&root, ".claude/squad/p/inbox/.consumed"), "");
    let o = squad(&root, &["inbox", "p", "--consume", "a-batch-1.md"], T0);
    assert_eq!(
        (out(&o).as_str(), o.status.code()),
        ("consumed a-batch-1.md\n", Some(0))
    );
    squad(&root, &["inbox", "p", "--consume", "a-batch-1.md"], T0);
    assert_eq!(
        read(&root, ".claude/squad/p/inbox/.consumed"),
        "a-batch-1.md\n"
    );
    let o = squad(&root, &["inbox", "p", "--consume", "../x.md"], T0);
    assert_eq!(o.status.code(), Some(1), "{}", err(&o));
    assert!(err(&o).contains("--consume <file>"), "{}", err(&o));
}

fn lead_needed(root: &Path) {
    project(root, &[("bad", &fixture("bad.json"))], &["bad"]);
}

#[test]
fn a_second_coordinator_waits_while_the_first_runs_and_a_dead_holder_is_freed() {
    let root = tmp("lock");
    machine(&root, true, 6);
    lead_needed(&root);
    let me = std::process::id();
    put(
        &root,
        ".claude/squad/coordinator.lock",
        &format!("{{\"pid\": {me}, \"project\": \"q\"}}"),
    );
    let o = watch(&root, T0);
    let said = out(&o);
    let busy: Vec<&str> = said
        .lines()
        .filter(|l| l.starts_with("coordinator: one runs for q"))
        .collect();
    assert_eq!(busy.len(), 1, "{}", out(&o));
    assert_eq!(starts(&root), 0);

    let mut gone = Command::new("/usr/bin/true").spawn().unwrap();
    let dead = gone.id();
    gone.wait().unwrap();
    put(
        &root,
        ".claude/squad/coordinator.lock",
        &format!("{{\"pid\": {dead}, \"project\": \"q\"}}"),
    );
    let o = watch(&root, "2026-12-05T12:01:00Z");
    assert!(out(&o).contains("coordinator started for p"), "{}", out(&o));
    assert_eq!(starts(&root), 1);
    assert!(read(&root, ".claude/squad/coordinator.lock").contains("\"project\": \"p\""));
}

#[test]
fn an_unconsumed_wake_restarts_the_coordinator_once_then_pushes_the_owner() {
    let root = tmp("retry");
    machine(&root, true, 6);
    lead_needed(&root);
    watch(&root, T0);
    assert_eq!(starts(&root), 1);
    let file = wakes(&root).remove(0);
    watch(&root, "2026-12-05T12:14:00Z");
    assert_eq!(starts(&root), 1, "not before 15 minutes");
    watch(&root, "2026-12-05T12:16:00Z");
    assert_eq!(starts(&root), 2, "one retry");
    watch(&root, "2026-12-05T12:32:00Z");
    assert_eq!(starts(&root), 2, "no third start");
    assert_eq!(
        owner_pushes(&root),
        vec![format!(
            "p: coordinator did not consume {file} twice; squad needs-you"
        )]
    );
    watch(&root, "2026-12-05T13:10:00Z");
    assert_eq!(starts(&root), 2);
    assert_eq!(owner_pushes(&root).len(), 1);
}

#[test]
fn a_consumed_wake_is_not_retried() {
    let root = tmp("consumed");
    machine(&root, true, 6);
    lead_needed(&root);
    watch(&root, T0);
    let file = wakes(&root).remove(0);
    squad(&root, &["inbox", "p", "--consume", &file], T0);
    watch(&root, "2026-12-05T12:20:00Z");
    watch(&root, "2026-12-05T12:40:00Z");
    assert_eq!(starts(&root), 1);
    assert_eq!(owner_pushes(&root), Vec::<String>::new());
}

#[test]
fn pushes_over_the_hourly_limit_wait_and_go_as_one_line() {
    let root = tmp("limit");
    machine(&root, true, 1);
    project(
        &root,
        &[
            ("o1", &fixture("own.json").replace("\"own\"", "\"o1\"")),
            ("o2", &fixture("own.json").replace("\"own\"", "\"o2\"")),
            ("o3", &fixture("own.json").replace("\"own\"", "\"o3\"")),
        ],
        &["o1", "o2", "o3"],
    );
    watch(&root, T0);
    assert_eq!(lines(&root, "pushes.log").len(), 1);
    watch(&root, "2026-12-05T12:30:00Z");
    assert_eq!(lines(&root, "pushes.log").len(), 1, "the hour is full");
    watch(&root, "2026-12-05T13:01:00Z");
    let pushes = lines(&root, "pushes.log");
    assert_eq!(pushes.len(), 2, "{pushes:?}");
    assert_eq!(pushes[1], "2 more wait: squad needs-you");
    watch(&root, "2026-12-05T14:05:00Z");
    assert_eq!(lines(&root, "pushes.log").len(), 2);
}

#[test]
fn an_idle_project_with_an_unrun_card_wakes_the_coordinator() {
    let root = tmp("next");
    machine(&root, true, 6);
    project(&root, &[("ok", &fixture("ok.json"))], &["ok"]);
    put(
        &root,
        ".claude/squad/p/cards/next.md",
        "---\ntitle: next\nrepo: app\n---\nnext\n",
    );
    watch(&root, T0);
    let files = wakes(&root);
    assert_eq!(files.len(), 1, "{files:?}");
    let wake = read(&root, &format!(".claude/squad/p/inbox/{}", files[0]));
    assert!(
        wake.contains("- cards/: status none") && wake.contains("worker record: next"),
        "{wake}"
    );
    assert_eq!(starts(&root), 1);
}

#[test]
fn a_wake_whose_coordinator_never_starts_pushes_the_owner_after_30_minutes() {
    let root = tmp("never");
    machine(&root, true, 6);
    lead_needed(&root);
    let me = std::process::id();
    put(
        &root,
        ".claude/squad/coordinator.lock",
        &format!("{{\"pid\": {me}, \"project\": \"q\"}}"),
    );
    watch(&root, T0);
    let file = wakes(&root).remove(0);
    watch(&root, "2026-12-05T12:29:00Z");
    assert_eq!(owner_pushes(&root), Vec::<String>::new());
    watch(&root, "2026-12-05T12:31:00Z");
    assert_eq!(
        owner_pushes(&root),
        vec![format!(
            "p: coordinator did not start for {file} in 30 minutes; squad needs-you"
        )]
    );
    assert_eq!(starts(&root), 0);
    let o = squad(&root, &["watch", "p", "--loop"], "2026-12-05T12:40:00Z");
    assert_eq!(o.status.code(), Some(0), "the watch settles: {}", err(&o));
}

#[test]
fn a_give_up_push_that_fails_is_sent_on_a_later_pass() {
    let root = tmp("give-up-later");
    machine(&root, true, 6);
    lead_needed(&root);
    watch(&root, T0);
    let file = wakes(&root).remove(0);
    watch(&root, "2026-12-05T12:16:00Z");
    script(&root, "bin/notify", "exit 1");
    watch(&root, "2026-12-05T12:32:00Z");
    machine(&root, true, 6);
    watch(&root, "2026-12-05T12:33:00Z");
    assert_eq!(
        owner_pushes(&root),
        vec![format!(
            "p: coordinator did not consume {file} twice; squad needs-you"
        )]
    );
    assert_eq!(starts(&root), 2);
}

#[test]
fn rendering_machine_yaml_keeps_spec_notify_and_spec_coordinator() {
    let root = tmp("render");
    machine(&root, true, 3);
    let file = root.join("machine.yaml");
    let text = read(&root, "machine.yaml");
    let m = squad_core::config::Machine {
        file: file.display().to_string(),
        ..squad_core::config::parse_machine(&text).unwrap()
    };
    let out = squad_core::config::render_machine(&m);
    assert_eq!(
        squad_core::config::parse_wake(&out).unwrap(),
        squad_core::config::parse_wake(&text).unwrap(),
        "{out}"
    );
}

#[test]
fn a_card_finished_over_an_hour_ago_is_not_pushed() {
    let root = tmp("old-finish");
    machine(&root, true, 6);
    project(&root, &[("ok", &fixture("ok.json"))], &["ok"]);
    watch(&root, "2026-12-05T13:00:00Z");
    assert_eq!(read(&root, "pushes.log"), "");
}

#[test]
fn a_finished_card_is_pushed_while_its_batch_still_runs() {
    let root = tmp("mid-batch");
    machine(&root, true, 6);
    let busy = format!(
        r#"{{"key": "busy", "repo": "app", "status": "running", "attempt": 1, "pid": {}}}"#,
        std::process::id()
    );
    project(
        &root,
        &[("ok", &fixture("ok.json")), ("busy", busy.as_str())],
        &["ok", "busy"],
    );
    watch(&root, T0);
    assert_eq!(lines(&root, "pushes.log"), vec!["p: ok: done".to_string()]);
}

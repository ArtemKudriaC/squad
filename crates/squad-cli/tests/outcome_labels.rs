use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const LABELS: [&str; 7] = [
    "done",
    "format_refused",
    "blocked",
    "interrupted",
    "progressed_failed",
    "plan_only",
    "did_nothing",
];

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/outcome")
}

fn put(f: &Path, text: &str) {
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let t = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &t);
        } else {
            fs::copy(e.path(), t).unwrap();
        }
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

struct Case {
    root: PathBuf,
    key: String,
    record: Value,
}

impl Case {
    fn squad_dir(&self) -> PathBuf {
        self.root.join("brain/.claude/squad/p")
    }

    fn run(&self, args: &[&str]) -> Output {
        let stub = self.root.join("stub");
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(args)
            .current_dir(self.root.join("brain"))
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("PATH", format!("{}:/usr/bin:/bin", stub.display()))
            .env("SQUAD_ROOT", self.root.join("brain"))
            .env("SQUAD_CLAUDE", stub.join("claude"))
            .env("SQUAD_MAIN_HEALTH", stub.join("main-health"))
            .env("SQUAD_NOW", "2026-12-05T20:00:00Z")
            .env("SQUAD_PID", "4242")
            .env("SQUAD_LOAD_MAX", "1000")
            .env("TZ", "UTC")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o
    }

    fn labels(&self) -> Vec<Value> {
        let f = self
            .squad_dir()
            .join(format!("cards/{}.events.jsonl", self.key));
        fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| parse(l).ok())
            .filter(|e| s(e, "type") == "outcome_label")
            .collect()
    }

    fn row(&self) -> Value {
        let out = self.run(&["status", "p", "--json"]).stdout;
        let st = parse(&String::from_utf8_lossy(&out)).unwrap();
        match st.get("workers") {
            Some(Value::Arr(ws)) => ws
                .iter()
                .find(|w| s(w, "key") == self.key)
                .cloned()
                .unwrap(),
            _ => panic!("no workers in status"),
        }
    }
}

fn stub(root: &Path, name: &str, body: &str) {
    let f = root.join("stub").join(name);
    put(&f, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn case(name: &str, from: &Path, record: Value) -> Case {
    let root = std::env::temp_dir().join(format!("squad-outcome-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let key = s(&record, "key");
    let p = root.join("brain/.claude/squad/p");
    let repo = s(&record, "repo");
    put(
        &p.join("SQUAD.md"),
        &format!("# squad: p\n\nrepos: {repo}\n"),
    );
    put(&p.join("watch.pid"), "1\n");
    put(&p.join("main-health.pid"), "1\n");
    put(
        &p.join(format!("cards/{key}.md")),
        &format!("# Card {key}\n"),
    );
    let rec = squad_core::json::dumps(&record, Some(1));
    put(&p.join(format!("workers/{key}.json")), &rec);
    put(
        &root.join("brain/merge-policy.json"),
        r#"{"personal_owners": ["me"]}"#,
    );
    put(&root.join("home/.keep"), "");
    put(&root.join("stub/agents.json"), "[]\n");
    stub(
        &root,
        "claude",
        "case \"$1\" in agents) cat \"$(dirname \"$0\")/agents.json\" ;; esac\nexit 0",
    );
    stub(&root, "main-health", "exit 0");
    stub(
        &root,
        "git",
        "echo 'fatal: not a git repository' >&2\nexit 128",
    );
    stub(&root, "gh", "exit 1");
    stub(&root, "glab", "exit 1");
    let events = from.join("events.jsonl");
    if events.is_file() {
        fs::copy(&events, p.join(format!("cards/{key}.events.jsonl"))).unwrap();
    }
    copy_dir(&from.join("run"), &root.join("brain/runs"));
    if from.join("transcript").is_file() {
        let session = s(&record, "session");
        let t = format!("home/.claude/projects/-src-brain/{session}.jsonl");
        put(&root.join(t), "");
    }
    Case { root, key, record }
}

fn record_of(label: &str) -> Value {
    let f = fixtures().join(label).join("record.json");
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn fixture(label: &str) -> Case {
    case(label, &fixtures().join(label), record_of(label))
}

#[test]
fn each_real_run_gets_its_label_once_with_its_attempt_and_status_shows_it() {
    for label in LABELS {
        let c = fixture(label);
        let want = fs::read_to_string(fixtures().join(label).join("want")).unwrap();
        assert_eq!(want.trim(), label);
        c.run(&["watch", "p"]);
        let got = c.labels();
        assert_eq!(got.len(), 1, "{label}: {got:?}");
        let e = &got[0];
        assert_eq!(s(e, "label"), label, "{label}: {e:?}");
        assert!(!s(e, "why").is_empty(), "{label}: no why");
        assert_eq!(s(e, "actor"), "squad", "{label}");
        assert_eq!(s(e, "task_id"), s(&c.record, "task_id"), "{label}");
        assert_eq!(e.get("dispatch"), c.record.get("dispatch"), "{label}");
        assert_eq!(e.get("attempt"), c.record.get("attempt"), "{label}");

        c.run(&["watch", "p"]);
        assert_eq!(c.labels().len(), 1, "{label}: a second pass wrote again");

        let row = c.row();
        assert_eq!(s(&row, "outcome_label"), label, "{label}: {row:?}");
        let text = String::from_utf8_lossy(&c.run(&["status", "p"]).stdout).into_owned();
        let head = format!("{}: ", c.key);
        let line = text.lines().find(|l| l.starts_with(&head)).unwrap_or("");
        let status = s(&row, "status");
        assert!(
            line.starts_with(&format!("{head}{status} [{label}]")),
            "{label}: {line}"
        );
    }
}

#[test]
fn the_label_reads_files_not_the_workers_words() {
    let mut record = record_of("did_nothing");
    record.set("reason", Value::str("done: shipped and merged, all-met"));
    let c = case("words", &fixtures().join("did_nothing"), record);
    c.run(&["watch", "p"]);
    let got = c.labels();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(s(&got[0], "label"), "did_nothing");
}

#[test]
fn a_running_attempt_shows_no_label_even_when_an_earlier_attempt_has_one() {
    let c = fixture("progressed_failed");
    c.run(&["watch", "p"]);
    assert_eq!(c.labels().len(), 1);
    let mut again = c.record.clone();
    again.set("status", Value::str("running"));
    again.set("attempt", Value::int(2));
    again.set("pid", Value::int(1));
    let f = c.squad_dir().join(format!("workers/{}.json", c.key));
    put(&f, &squad_core::json::dumps(&again, Some(1)));
    let row = c.row();
    assert_eq!(row.get("outcome_label"), None, "{row:?}");
    assert_eq!(s(&row, "status"), "running");
}

#[test]
fn a_record_with_no_run_gets_no_label() {
    let mut record = record_of("did_nothing");
    record.set("task_id", Value::Null);
    let c = case("no-run", &fixtures().join("did_nothing"), record);
    c.run(&["watch", "p"]);
    assert!(c.labels().is_empty());
    assert_eq!(c.row().get("outcome_label"), None);
}

#[test]
fn the_end_verb_outcome_and_the_status_stay_as_they_were() {
    let c = fixture("blocked");
    let before = c.row();
    c.run(&["watch", "p"]);
    let after = c.row();
    for k in ["status", "outcome", "reason"] {
        assert_eq!(before.get(k), after.get(k), "{k}");
    }
    assert_eq!(s(&after, "outcome_label"), "blocked");
}

#[test]
fn a_finished_worker_with_no_card_gets_no_label_and_no_thread() {
    let c = case("nocard", &fixtures().join("done"), record_of("done"));
    let sd = c.squad_dir();
    fs::remove_file(sd.join(format!("cards/{}.md", c.key))).unwrap();
    let _ = fs::remove_file(sd.join(format!("cards/{}.events.jsonl", c.key)));
    c.run(&["watch", "p"]);
    assert!(!sd.join(format!("threads/{}.events.jsonl", c.key)).exists());
    assert!(!sd.join("threads").exists());
}

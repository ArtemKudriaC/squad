use squad_adapters::yaml::node;
use squad_adapters::{load_chief_rules, FileStore};
use squad_core::chief::LOG;
use squad_core::config::{parse_chief_rules, ChiefRule};
use squad_core::json::{parse, Value};
use squad_core::queue::Forge;
use squad_core::Engine;
use squad_fakes::FixedClock;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const T0: f64 = 1_764_806_400.0;
const AT: &str = "2025-12-04T00:00:00Z";

struct Merged(Vec<&'static str>);

impl Forge for Merged {
    fn mr_state(&self, _repo: &str, url: &str) -> Option<String> {
        Some(
            if self.0.contains(&url) {
                "merged"
            } else {
                "opened"
            }
            .into(),
        )
    }
    fn shipped_mr(&self, _task_id: &str) -> Option<String> {
        None
    }
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-chief-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("p/cards")).unwrap();
    fs::create_dir_all(d.join("p/workers")).unwrap();
    d
}

fn engine(dir: &Path) -> Engine<FileStore, FixedClock> {
    Engine {
        store: FileStore::new(dir),
        clock: FixedClock(T0),
        yaml: node,
    }
}

fn card(dir: &Path, key: &str, after: Option<&str>) {
    let after = after.map_or(String::new(), |a| format!("after: {a}\n"));
    let text = format!("---\ntitle: {key}\nrepo: r\n{after}touches: src/{key}\n---\nDo {key}.\n");
    fs::write(dir.join(format!("p/cards/{key}.md")), text).unwrap();
}

fn record(dir: &Path, key: &str, json: &str) {
    fs::write(dir.join(format!("p/workers/{key}.json")), json).unwrap();
}

fn rule(id: &str, kind: &str, project: &str, card: &str) -> ChiefRule {
    ChiefRule {
        id: id.into(),
        kind: kind.into(),
        project: project.into(),
        card: card.into(),
        line: 1,
    }
}

fn item(id: &str, card: &str) -> Value {
    parse(&format!(
        r#"{{"id": "{id}", "project": "p", "card": "{card}", "question": "stuck"}}"#
    ))
    .unwrap()
}

fn log(dir: &Path) -> Vec<Value> {
    fs::read_to_string(dir.join(LOG))
        .unwrap_or_default()
        .lines()
        .map(|l| parse(l).unwrap())
        .collect()
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for f in fs::read_dir(&d).unwrap() {
            let f = f.unwrap().path();
            if f.is_dir() {
                todo.push(f);
            } else if !f.to_string_lossy().ends_with(".lock") {
                out.insert(f.clone(), fs::read(&f).unwrap());
            }
        }
    }
    out
}

const RULES: &str = "apiVersion: squad/v1
kind: ChiefRules
spec:
  rules:
    - id: unblock
      kind: requeue-after-merged
      match:
        project: acme
    - id: cancelled-after
      kind: drop-after-cancelled
      match:
        project: acme
        card: squad-x
    - id: flaky-once
      kind: retry-flaky
      match:
        project: squad
";

#[test]
fn the_rules_file_takes_the_three_known_kinds_each_with_its_match() {
    let rules = parse_chief_rules(RULES).unwrap();
    let got: Vec<(&str, &str, &str, &str, usize)> = rules
        .iter()
        .map(|r| {
            let (id, kind) = (r.id.as_str(), r.kind.as_str());
            (id, kind, r.project.as_str(), r.card.as_str(), r.line)
        })
        .collect();
    assert_eq!(
        got,
        [
            ("unblock", "requeue-after-merged", "acme", "", 5),
            (
                "cancelled-after",
                "drop-after-cancelled",
                "acme",
                "squad-x",
                9
            ),
            ("flaky-once", "retry-flaky", "squad", "", 14),
        ]
    );
}

#[test]
fn any_other_kind_or_key_is_an_error_with_its_line_number() {
    let bad = |from: &str, to: &str| {
        parse_chief_rules(&RULES.replacen(from, to, 1))
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        bad("kind: drop-after-cancelled", "kind: merge-anything"),
        "chief-rules.yaml:10: unknown rule kind merge-anything; known: requeue-after-merged, drop-after-cancelled, retry-flaky"
    );
    assert_eq!(
        bad("        card: squad-x", "        title: squad-x"),
        "chief-rules.yaml:13: unknown key match.title"
    );
    assert_eq!(
        bad(
            "      match:\n        project: squad\n",
            "      when: always\n"
        ),
        "chief-rules.yaml:16: unknown key spec.rules.when"
    );
    assert_eq!(
        bad("    - id: flaky-once", "    - id: unblock"),
        "chief-rules.yaml:14: rule unblock is set twice (first at line 5)"
    );
    assert_eq!(
        bad("      match:\n        project: squad\n", ""),
        "chief-rules.yaml:14: a rule needs an id, a kind and match.project"
    );
    assert_eq!(
        bad("kind: ChiefRules", "kind: Chief"),
        "chief-rules.yaml:2: unknown kind Chief"
    );
}

#[test]
fn with_no_rules_file_the_chief_may_act_on_nothing() {
    let dir = tmp("none");
    let missing = dir.join("no-such/chief-rules.yaml");
    assert_eq!(load_chief_rules(&missing), Ok(Vec::new()));
    fs::write(dir.join("rules.yaml"), RULES.replace("retry-flaky", "x")).unwrap();
    let err = load_chief_rules(&dir.join("rules.yaml")).unwrap_err();
    assert_eq!(err.line, 15, "{err}");
    card(&dir, "c1", None);
    card(&dir, "c2", Some("c1"));
    record(&dir, "c1", r#"{"status": "done"}"#);
    let before = snapshot(&dir);
    let e = engine(&dir);
    let rules = load_chief_rules(&missing).unwrap();
    assert_eq!(
        e.chief_act(&rules, &item("queue:p/c2", "c2"), &Merged(vec![]))
            .unwrap(),
        None
    );
    assert_eq!(snapshot(&dir), before, "no rules: no file changes, no log");
}

#[test]
fn requeue_after_merged_acts_only_on_an_exact_match_and_logs_one_line() {
    let dir = tmp("requeue");
    let e = engine(&dir);
    let forge = Merged(vec!["https://forge/mr/1"]);
    card(&dir, "c1", None);
    card(&dir, "c2", Some("c1, c0"));
    record(&dir, "c1", r#"{"status": "done"}"#);
    record(
        &dir,
        "c0",
        r#"{"status": "verified", "repo": "r", "mr_url": "https://forge/mr/9"}"#,
    );
    let it = item("queue:p/c2", "c2");
    let before = snapshot(&dir);
    for (why, rules) in [
        (
            "another project",
            vec![rule("r1", "requeue-after-merged", "q", "")],
        ),
        (
            "another card",
            vec![rule("r1", "requeue-after-merged", "p", "c3")],
        ),
        (
            "another kind",
            vec![rule("r1", "drop-after-cancelled", "p", "")],
        ),
        (
            "c0 not merged",
            vec![rule("r1", "requeue-after-merged", "p", "c2")],
        ),
    ] {
        assert_eq!(e.chief_act(&rules, &it, &forge).unwrap(), None, "{why}");
    }
    assert_eq!(snapshot(&dir), before, "no match changes nothing");

    record(
        &dir,
        "c0",
        r#"{"status": "verified", "repo": "r", "mr_url": "https://forge/mr/1"}"#,
    );
    let rules = [rule("r1", "requeue-after-merged", "p", "c2")];
    assert_eq!(e.chief_act(&rules, &it, &forge).unwrap(), Some("c1".into()));
    let q = fs::read_to_string(dir.join("p/queue.json")).unwrap();
    assert!(q.contains("\"key\": \"c2\"") && q.contains(AT), "{q}");
    let lines = log(&dir);
    assert_eq!(lines.len(), 1);
    let l = &lines[0];
    for (k, want) in [
        ("id", "c1"),
        ("ts", AT),
        ("rule", "r1"),
        ("item", "queue:p/c2"),
        ("card", "p/c2"),
        (
            "changed",
            "c2 queued again (was no record); chief rule r1: after c1, c0 merged",
        ),
        (
            "undo",
            "squad undo c1 takes c2 out of the queue and puts back its record (no record)",
        ),
    ] {
        assert_eq!(s(l, k), want, "{k}");
    }
    assert_eq!(
        e.chief_act(&rules, &it, &forge).unwrap(),
        None,
        "in the queue now"
    );

    assert_eq!(
        e.chief_undo("c1").unwrap(),
        "undone c1: c2 is out of the queue, its record as before"
    );
    let q = fs::read_to_string(dir.join("p/queue.json")).unwrap();
    assert!(!q.contains("c2"), "{q}");
    let lines = log(&dir);
    assert_eq!(lines.len(), 2);
    assert_eq!((s(&lines[1], "id"), s(&lines[1], "ts")), ("c1", AT));
    assert!(!s(&lines[1], "undone").is_empty());
    assert_eq!(
        e.chief_undo("c1").unwrap_err().to_string(),
        format!("c1 is already undone ({AT})")
    );
    assert_eq!(
        e.chief_undo("c9").unwrap_err().to_string(),
        "no chief action c9"
    );
    assert_eq!(log(&dir).len(), 2, "a failed undo logs nothing");
}

#[test]
fn requeue_of_a_stopped_card_and_its_undo_restore_the_record_byte_for_byte() {
    let dir = tmp("stopped");
    let e = engine(&dir);
    card(&dir, "c1", None);
    card(&dir, "c2", Some("c1"));
    record(&dir, "c1", r#"{"status": "done"}"#);
    let was = "{\n \"status\": \"stopped\",\n \"reason\": \"owner stop\",\n \"finished\": \"x\"\n}";
    record(&dir, "c2", was);
    let rules = [rule("r1", "requeue-after-merged", "p", "")];
    let id = e
        .chief_act(&rules, &item("queue:p/c2", "c2"), &Merged(vec![]))
        .unwrap();
    assert_eq!(id.as_deref(), Some("c1"));
    let rec = parse(&fs::read_to_string(dir.join("p/workers/c2.json")).unwrap()).unwrap();
    assert_eq!((s(&rec, "status"), s(&rec, "hold")), ("queued", "chief"));
    assert_eq!(s(&rec, "prior_status"), "stopped");
    assert!(rec.get("finished").is_none());
    assert_eq!(
        e.queue("p")
            .iter()
            .map(|q| q.key.as_str())
            .collect::<Vec<_>>(),
        ["c2"]
    );

    e.chief_undo("c1").unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("p/workers/c2.json")).unwrap(),
        was
    );
    assert!(e.queue("p").is_empty());
}

#[test]
fn drop_after_cancelled_rewrites_the_after_line_and_undo_puts_it_back() {
    let dir = tmp("drop");
    let e = engine(&dir);
    for k in ["c0", "c1"] {
        card(&dir, k, None);
    }
    card(&dir, "c3", Some("c1, c0"));
    card(&dir, "c4", Some("c0"));
    record(&dir, "c1", r#"{"status": "running"}"#);
    let rules = [rule("d1", "drop-after-cancelled", "p", "")];
    assert_eq!(
        e.chief_act(&rules, &item("q1", "c3"), &Merged(vec![]))
            .unwrap(),
        None
    );
    record(&dir, "c0", r#"{"status": "cancelled"}"#);

    let c3 = fs::read_to_string(dir.join("p/cards/c3.md")).unwrap();
    assert_eq!(
        e.chief_act(&rules, &item("q1", "c3"), &Merged(vec![]))
            .unwrap(),
        Some("c1".into())
    );
    let now = fs::read_to_string(dir.join("p/cards/c3.md")).unwrap();
    assert_eq!(now, c3.replace("after: c1, c0", "after: c1"));
    let l = &log(&dir)[0];
    assert_eq!(
        s(l, "changed"),
        "c3: `after: c1, c0` became `after: c1` (c0 cancelled)"
    );
    assert_eq!(
        s(l, "undo"),
        "squad undo c1 puts `after: c1, c0` back in p/cards/c3.md"
    );

    let c4 = fs::read_to_string(dir.join("p/cards/c4.md")).unwrap();
    assert_eq!(
        e.chief_act(&rules, &item("q2", "c4"), &Merged(vec![]))
            .unwrap(),
        Some("c2".into())
    );
    assert!(!fs::read_to_string(dir.join("p/cards/c4.md"))
        .unwrap()
        .contains("after:"));

    e.chief_undo("c2").unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("p/cards/c4.md")).unwrap(),
        c4,
        "the after: line is back"
    );
    e.chief_undo("c1").unwrap();
    assert_eq!(fs::read_to_string(dir.join("p/cards/c3.md")).unwrap(), c3);

    assert_eq!(
        e.chief_act(&rules, &item("q1", "c3"), &Merged(vec![]))
            .unwrap(),
        Some("c3".into())
    );
    fs::write(
        dir.join("p/cards/c3.md"),
        c3.replace("after: c1, c0", "after: c9"),
    )
    .unwrap();
    assert_eq!(
        e.chief_undo("c3").unwrap_err().to_string(),
        "c3: the after: line of p/cards/c3.md changed since; nothing to undo"
    );
}

#[test]
fn retry_flaky_retries_a_suite_once_and_undo_cancels_the_retry() {
    let dir = tmp("flaky");
    let e = engine(&dir);
    card(&dir, "c1", None);
    let flaky = r#"{"status": "failed", "reason": "suite red", "flaky": {"suite": "cargo test", "branch": "failed", "alone": "passed"}}"#;
    let rules = [rule("f1", "retry-flaky", "p", "c1")];
    for (why, rec) in [
        (
            "passed alone not shown",
            flaky.replace("passed\"}", "failed\"}"),
        ),
        ("no suite", flaky.replace("cargo test", "")),
        (
            "not a failed record",
            flaky.replace("\"failed\", \"reason", "\"running\", \"reason"),
        ),
    ] {
        record(&dir, "c1", &rec);
        assert_eq!(
            e.chief_act(&rules, &item("q1", "c1"), &Merged(vec![]))
                .unwrap(),
            None,
            "{why}"
        );
    }
    record(&dir, "c1", flaky);
    assert_eq!(
        e.chief_act(&rules, &item("q1", "c1"), &Merged(vec![]))
            .unwrap(),
        Some("c1".into())
    );
    let rec = parse(&fs::read_to_string(dir.join("p/workers/c1.json")).unwrap()).unwrap();
    assert_eq!(
        (s(&rec, "status"), s(&rec, "prior_status")),
        ("queued", "failed")
    );
    assert_eq!(s(&log(&dir)[0], "suite"), "cargo test");

    record(&dir, "c1", flaky);
    assert_eq!(
        e.chief_act(&rules, &item("q1", "c1"), &Merged(vec![]))
            .unwrap(),
        None,
        "once: the retry is in the log"
    );
    assert_eq!(
        e.chief_undo("c1").unwrap_err().to_string(),
        "c1: c1 moved on (failed); nothing to undo"
    );

    let dir = tmp("flaky-undo");
    let e = engine(&dir);
    card(&dir, "c1", None);
    record(&dir, "c1", flaky);
    e.chief_act(&rules, &item("q1", "c1"), &Merged(vec![]))
        .unwrap();
    e.chief_undo("c1").unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("p/workers/c1.json")).unwrap(),
        flaky
    );
    assert!(e.queue("p").is_empty(), "the retry is cancelled");
}

#[test]
fn a_requeue_refuses_a_card_enqueue_would_refuse_and_a_torn_record() {
    let dir = tmp("refuse");
    let e = engine(&dir);
    card(&dir, "c1", None);
    record(&dir, "c1", r#"{"status": "done"}"#);
    fs::write(
        dir.join("p/cards/c2.md"),
        "---\ntitle: c2\nafter: c1\n---\nNo repo.\n",
    )
    .unwrap();
    let rules = [rule("r1", "requeue-after-merged", "p", "")];
    let it = item("queue:p/c2", "c2");
    let before = snapshot(&dir);
    assert_eq!(
        e.chief_act(&rules, &it, &Merged(vec![])).unwrap(),
        None,
        "no repo: line"
    );
    card(&dir, "c2", Some("c1"));
    record(&dir, "c2", "{\"status\": \"stop");
    let before_torn = snapshot(&dir);
    assert_eq!(
        e.chief_act(&rules, &it, &Merged(vec![])).unwrap(),
        None,
        "a torn record"
    );
    assert_eq!(snapshot(&dir), before_torn);
    assert_ne!(before, before_torn);
    assert!(log(&dir).is_empty());
}

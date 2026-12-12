use squad_adapters::yaml::{node, parse};
use squad_core::applied::{render, snapshot_file, Change};
use squad_core::config::{Config, Limits, Machine, LIMIT_KEYS};
use squad_core::json::{parse as json, Value};
use squad_core::Engine;
use squad_fakes::{FixedClock, MemFiles};

const DOC: &str = include_str!("../../../docs/config.md");

const FULL: &str = "# the squad of project p

apiVersion: squad/v1
kind: Squad
metadata:
  name: p   # the project dir name
spec:
  lead: lead-p
  workers:
    max: 5

  test:
    command: [cargo, test]
  cardsDir: work
  repos: [app, lib]
  worker:
    command: [run-worker, '{card}']
    resume: [--again, '{session}']
  rust: true
  secrets:
    TOKEN: keychain:p-token
  watch:
    passSeconds: 120
    quietAskSeconds: 600
    quietStopSeconds: 1200
    sleepMinSeconds: 90
  lease:
    seconds: 240
    heartbeatMaxSeconds: 7200
  retries:
    restartMax: 2
    maxFailures: 4
    usageLimitHoldSeconds: 900
  attachments:
    maxBytes: 1048576
";

fn engine() -> Engine<MemFiles, FixedClock> {
    Engine {
        store: MemFiles::new(),
        clock: FixedClock(1_764_806_400.0),
        yaml: node,
    }
}

fn no_env(_: &str) -> Option<String> {
    None
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn a_good_squad_yaml_with_every_field_comments_and_blank_lines_parses() {
    let cfg = parse(FULL).unwrap();
    assert_eq!(
        cfg,
        Config {
            workers_max: 5,
            cards_dir: "work".into(),
            repos: s(&["app", "lib"]),
            worker_command: s(&["run-worker", "{card}"]),
            worker_resume: s(&["--again", "{session}"]),
            name: "p".into(),
            lead: "lead-p".into(),
            test_command: s(&["cargo", "test"]),
            test_fix_rounds: 0,
            test_steps: false,
            test_diff_gates: false,
            test_red_green: false,
            ship_review: false,
            ship_sections: false,
            ship_merge: false,
            worktree_repo: false,
            telemetry: false,
            telemetry_file: String::new(),
            secrets: vec![("TOKEN".into(), "keychain:p-token".into())],
            rust: true,
            pass_command: Vec::new(),
            review: Default::default(),
            limits: Limits {
                pass_seconds: 120.0,
                quiet_ask_seconds: 600.0,
                quiet_stop_seconds: 1200.0,
                sleep_min_seconds: 90.0,
                lease_seconds: 240.0,
                heartbeat_max_seconds: 7200.0,
                restart_max: 2.0,
                max_failures: 4.0,
                usage_limit_hold_seconds: 900.0,
                max_bytes: 1_048_576.0,
                starts_per_week: 0.0,
            },
        }
    );
}

fn validate(p: &str, text: &str) -> String {
    let e = engine();
    e.store.put(&format!("{p}/squad.yaml"), text);
    let err = e.spec(p).unwrap_err();
    assert_eq!(err.file, format!("{p}/squad.yaml"));
    format!("squad.yaml:{}: {}", err.line, err.msg)
}

#[test]
fn validate_names_the_line_and_reason_of_each_mistake() {
    let head = "apiVersion: squad/v1\nkind: Squad\n";
    let cases = [
        (format!("{head}colour: red\n"), "squad.yaml:3: unknown key colour"),
        (
            format!("{head}metadata:\n  labels: x\n"),
            "squad.yaml:4: unknown key metadata.labels",
        ),
        (
            format!("{head}spec:\n  watch:\n    quietAsk: 5\n"),
            "squad.yaml:5: unknown key spec.watch.quietAsk",
        ),
        (
            format!("{head}spec:\n  retries: 3\n"),
            "squad.yaml:4: spec.retries must be a mapping",
        ),
        (
            format!("{head}spec:\n  attachments:\n    maxBytes: [1]\n"),
            "squad.yaml:5: spec.attachments.maxBytes must be a single value",
        ),
        (
            format!("{head}spec:\n  retries:\n    maxFailures: 0\n"),
            "squad.yaml:5: spec.retries.maxFailures is 0, not a whole number above 0",
        ),
        (
            format!("{head}spec:\n  lease:\n    heartbeatMaxSeconds: -60\n"),
            "squad.yaml:5: spec.lease.heartbeatMaxSeconds is -60, not a whole number above 0",
        ),
        (
            format!("{head}spec:\n  retries:\n    restartMax: 1.5\n"),
            "squad.yaml:5: spec.retries.restartMax is 1.5, not a whole number above 0",
        ),
        (
            format!("{head}spec:\n  review:\n    x: 1\n"),
            "squad.yaml:5: unknown key spec.review.x",
        ),
        (
            format!("{head}spec:\n  review:\n    maxRounds: 0\n"),
            "squad.yaml:5: spec.review.maxRounds is 0, not a whole number from 1 to 5",
        ),
        (
            format!("{head}spec:\n  review:\n    maxRounds: 6\n"),
            "squad.yaml:5: spec.review.maxRounds is 6, not a whole number from 1 to 5",
        ),
        (
            format!("{head}spec:\n  review:\n    loop: yes\n"),
            "squad.yaml:5: spec.review.loop is yes, not true or false",
        ),
        (
            "apiVersion: v1\nkind: Squad\n".into(),
            "squad.yaml:1: apiVersion is v1, not squad/v1",
        ),
        (
            "apiVersion: squad/v1\nkind: Deployment\n".into(),
            "squad.yaml:2: unknown kind Deployment",
        ),
        (
            format!("{head}status:\n  workers: 2\n"),
            "squad.yaml:3: status is written by squad into its state dir; a committed file holds spec only",
        ),
        (
            format!("---\n{head}---\n{head}"),
            "squad.yaml:4: a second document; one file holds one resource; squad.yaml takes block maps, lists and one-line values",
        ),
        (
            format!("{head}metadata:\n  name: q\n"),
            "squad.yaml:4: metadata.name is q, not the project dir name p",
        ),
        (
            format!("{head}spec:\n  workers: &w\n    max: 2\n"),
            "squad.yaml:4: an anchor (&name); write the value out; squad.yaml takes block maps, lists and one-line values",
        ),
        (
            format!("{head}spec:\n  repos: [*r]\n"),
            "squad.yaml:4: an alias (*name); write the value out; squad.yaml takes block maps, lists and one-line values",
        ),
        (
            format!("{head}spec:\n  workers: !!map\n    max: 2\n"),
            "squad.yaml:4: a tag (!name); write a plain value; squad.yaml takes block maps, lists and one-line values",
        ),
        (
            format!("{head}spec:\n  workers: {{max: 2}}\n"),
            "squad.yaml:4: a {} map; write it as a block map; squad.yaml takes block maps, lists and one-line values",
        ),
        (
            format!("{head}spec:\n  lead: |\n    two\n    lines\n"),
            "squad.yaml:4: a multi-line string (| or >); write one line; squad.yaml takes block maps, lists and one-line values",
        ),
        (
            format!("{head}spec:\n  secrets:\n    TOKEN: hunter2\n"),
            "squad.yaml:5: spec.secrets.TOKEN is a value; give a reference: env:NAME or keychain:NAME",
        ),
        (
            format!("{head}spec:\n  worker:\n    command: [run, --token, sk-ant-abc]\n"),
            "squad.yaml:5: spec.worker.command holds a secret as a value; give a reference: env:NAME or keychain:NAME",
        ),
        (
            format!("{head}spec:\n  watch:\n    passSeconds: \"300\"\n"),
            "squad.yaml:5: spec.watch.passSeconds is \"300\", a quoted string; write it bare",
        ),
        (
            format!("{head}spec:\n  workers:\n    max: '4'\n"),
            "squad.yaml:5: spec.workers.max is \"4\", a quoted string; write it bare",
        ),
        (
            format!("{head}spec:\n  repos:\n  - a\n  - ~\n"),
            "squad.yaml:6: a list item is empty",
        ),
    ];
    for (text, want) in cases {
        assert_eq!(validate("p", &text), want, "{text}");
    }
    for k in ["Blueprint", "Worker", "Automation", "Runner", "Scorer"] {
        assert_eq!(
            validate("p", &format!("apiVersion: squad/v1\nkind: {k}\n")),
            format!("squad.yaml:2: kind {k}: reserved, not supported yet")
        );
    }
}

#[test]
fn every_row_of_the_docs_error_table_is_what_validate_prints() {
    let rows: Vec<(String, String)> = DOC
        .lines()
        .filter(|l| l.starts_with("| ") && l.matches('`').count() == 4)
        .filter_map(|l| {
            let cells: Vec<&str> = l.split('`').collect();
            cells[3]
                .starts_with("squad.yaml:")
                .then(|| (cells[1].replace("\\n", "\n") + "\n", cells[3].to_string()))
        })
        .collect();
    assert_eq!(rows.len(), 25);
    for (text, want) in rows {
        assert_eq!(validate("acme", &text), want, "{text}");
    }
}

#[test]
fn no_squad_yaml_gives_the_default_pipeline_values() {
    let e = engine();
    let cfg = e.config_with("p", &no_env).unwrap();
    assert_eq!(cfg, Config::default());
    let want = [
        ("watch.passSeconds", 300.0),
        ("watch.quietAskSeconds", 900.0),
        ("watch.quietStopSeconds", 1800.0),
        ("watch.sleepMinSeconds", 60.0),
        ("lease.seconds", 300.0),
        ("lease.heartbeatMaxSeconds", 3600.0),
        ("retries.restartMax", 3.0),
        ("retries.maxFailures", 3.0),
        ("retries.usageLimitHoldSeconds", 600.0),
        ("attachments.maxBytes", 20_971_520.0),
        ("starts.perWeek", 0.0),
    ];
    assert_eq!(LIMIT_KEYS.len(), want.len());
    for (k, v) in want {
        assert_eq!(cfg.limits.get(k), Some(v), "{k}");
    }
    assert_eq!(cfg.workers_max, 3);
    let (text, spec) = e.spec("p").unwrap();
    assert_eq!(text, None);
    assert_eq!(spec.limits, Limits::default());
}

fn running(e: &Engine<MemFiles, FixedClock>, key: &str, status: &str) {
    e.store.put(
        &format!("p/workers/{key}.json"),
        format!("{{\"key\": \"{key}\", \"status\": \"{status}\"}}"),
    );
}

#[test]
fn plan_lists_each_change_against_the_snapshot_and_the_running_workers_it_affects() {
    let e = engine();
    e.store.put("p/squad.yaml", FULL);
    let first = e.plan("p").unwrap();
    assert!(first
        .changes
        .iter()
        .all(|c| c.old.is_none() && c.new.is_some()));
    assert!(first
        .lines()
        .contains(&"lease.seconds (none) -> 240".into()));
    assert!(first.lines().contains(&"name (none) -> p".into()));
    assert_eq!(e.applied("p").unwrap(), None);
    e.apply("p", "owner").unwrap();
    assert_eq!(e.plan("p").unwrap().lines(), ["no change"]);

    running(&e, "a", "running");
    running(&e, "b", "queued");
    running(&e, "c", "running");
    let edited = FULL
        .replace("seconds: 240", "seconds: 600")
        .replace("cardsDir: work", "cardsDir: cards");
    e.store.put("p/squad.yaml", &edited);
    let plan = e.plan("p").unwrap();
    assert_eq!(
        plan.lines(),
        [
            "cardsDir work -> cards",
            "lease.seconds 240 -> 600",
            "affects running workers: a, c"
        ]
    );
    e.store.put(
        "p/squad.yaml",
        FULL.replace("cardsDir: work", "cardsDir: cards"),
    );
    assert_eq!(
        e.plan("p").unwrap().lines(),
        ["cardsDir work -> cards", "affects no running worker"]
    );
    e.store.put(
        "p/squad.yaml",
        FULL.replace("maxBytes: 1048576", "maxBytes: 2048")
            .replace("usageLimitHoldSeconds: 900", "usageLimitHoldSeconds: 60"),
    );
    assert_eq!(
        e.plan("p").unwrap().lines(),
        [
            "retries.usageLimitHoldSeconds 900 -> 60",
            "attachments.maxBytes 1048576 -> 2048",
            "affects no running worker"
        ]
    );
    e.store.put(
        "p/squad.yaml",
        FULL.replace("    TOKEN: keychain:p-token\n", ""),
    );
    assert_eq!(
        e.plan("p").unwrap().changes,
        [Change {
            path: "secrets.TOKEN".into(),
            old: Some("keychain:p-token".into()),
            new: None,
        }]
    );
}

#[test]
fn the_docs_plan_example_is_what_plan_prints() {
    let yaml = DOC
        .split("```yaml\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let want = DOC
        .split("```text\n")
        .find(|b| b.starts_with("workers.max 3 -> 5"))
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let e = engine();
    e.store.put("acme/squad.yaml", yaml);
    e.apply("acme", "owner").unwrap();
    e.store.put(
        "acme/workers/fix-login.json",
        r#"{"key": "fix-login", "status": "running"}"#,
    );
    let edited = yaml
        .replace(
            "max: 3                          #",
            "max: 5                          #",
        )
        .replace(
            "seconds: 300                    #",
            "seconds: 600                    #",
        );
    e.store.put("acme/squad.yaml", edited);
    let got = e.plan("acme").unwrap().lines().join("\n") + "\n";
    assert_eq!(got, want);
}

#[test]
fn apply_writes_the_snapshot_and_one_event_and_a_second_apply_writes_nothing() {
    let e = engine();
    e.store.put("p/squad.yaml", FULL);
    let plan = e.apply("p", "lead-p").unwrap();
    assert_eq!(e.store.text(&snapshot_file("p")), FULL);
    let log = e.store.text("p/events.jsonl");
    assert_eq!(log.lines().count(), 1);
    let ev = json(log.trim_end()).unwrap();
    assert_eq!(ev.get("n"), Some(&Value::int(1)));
    assert_eq!(ev.get("ts"), Some(&Value::str("2025-12-04T00:00:00Z")));
    assert_eq!(ev.get("project"), Some(&Value::str("p")));
    assert_eq!(ev.get("actor"), Some(&Value::str("lead-p")));
    assert_eq!(ev.get("type"), Some(&Value::str("config.applied")));
    assert_eq!(ev.get("from"), Some(&Value::Null));
    assert_eq!(ev.get("work_item_id"), Some(&Value::Null));
    let to = ev.get("to").and_then(Value::as_str).unwrap().to_string();
    assert!(to.starts_with("fnv1a64:"), "{to}");
    let diff: Vec<Value> = plan.changes.iter().map(|c| Value::str(&c.line())).collect();
    assert_eq!(
        ev.get("data").and_then(|d| d.get("diff")),
        Some(&Value::Arr(diff))
    );

    e.store.put(
        "p/squad.yaml",
        format!("{FULL}# a comment changes no value\n"),
    );
    e.store.forget();
    assert_eq!(e.apply("p", "lead-p").unwrap().lines(), ["no change"]);
    assert_eq!(e.store.text(&snapshot_file("p")), FULL);
    assert_eq!(e.store.text("p/events.jsonl"), log);

    e.store
        .put("p/squad.yaml", FULL.replace("max: 5", "max: 6"));
    e.apply("p", "owner").unwrap();
    let second = e.store.text("p/events.jsonl");
    let ev = json(second.lines().nth(1).unwrap()).unwrap();
    assert_eq!(ev.get("n"), Some(&Value::int(2)));
    assert_eq!(ev.get("from"), Some(&Value::str(&to)));
    assert_eq!(ev.get("actor"), Some(&Value::str("owner")));
    assert_eq!(
        ev.get("data").and_then(|d| d.get("diff")),
        Some(&Value::Arr(vec![Value::str("workers.max 5 -> 6")]))
    );
}

#[test]
fn apply_with_no_squad_yaml_keeps_the_defaults_and_refuses_a_bad_file() {
    let e = engine();
    e.apply("p", "owner").unwrap();
    assert!(e.store.text(&snapshot_file("p")).contains("kind: Squad"));
    assert_eq!(e.config_with("p", &no_env).unwrap().name, "p");
    assert_eq!(e.apply("p", "owner").unwrap().lines(), ["no change"]);
    e.store.put(
        "p/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  lease:\n    seconds: 0\n",
    );
    assert!(e.apply("p", "owner").is_err());
    assert_eq!(e.store.text("p/events.jsonl").lines().count(), 1);
}

#[test]
fn an_unapplied_edit_changes_nothing_the_engine_reads() {
    let e = engine();
    e.store.put("p/squad.yaml", FULL);
    assert_eq!(e.config_with("p", &no_env).unwrap(), Config::default());
    e.apply("p", "owner").unwrap();
    assert_eq!(
        e.config_with("p", &no_env).unwrap().limits.max_failures,
        4.0
    );
    e.store.put(
        "p/squad.yaml",
        FULL.replace("maxFailures: 4", "maxFailures: 9"),
    );
    let cfg = e.config_with("p", &no_env).unwrap();
    assert_eq!(cfg.limits.max_failures, 4.0);
    assert_eq!(e.project("p").unwrap().0, cfg);
    e.store.put("p/squad.yaml", "kind: broken: [");
    assert_eq!(e.config_with("p", &no_env).unwrap(), cfg);
}

fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| v.to_string())
    }
}

#[test]
fn env_overrides_the_four_limits_and_names_itself_as_the_source() {
    let e = engine();
    e.store.put("p/squad.yaml", FULL);
    e.apply("p", "owner").unwrap();
    let env = env_of(&[
        ("SQUAD_LEASE_SEC", "30"),
        ("SQUAD_HEARTBEAT_MAX_SEC", "45"),
        ("SQUAD_WATCH_SEC", "0.5"),
        ("SQUAD_LIMIT_SEC", "60"),
    ]);
    let l = e.config_with("p", &env).unwrap().limits;
    assert_eq!(
        (
            l.lease_seconds,
            l.heartbeat_max_seconds,
            l.pass_seconds,
            l.usage_limit_hold_seconds
        ),
        (30.0, 45.0, 0.5, 60.0)
    );
    let project = e.project("p").unwrap();
    let set = e
        .settings("p", &project, &Machine::default(), None, &env, 4)
        .unwrap();
    let text = render(&set, false, "/s");
    for line in [
        "lease.seconds: 30  # env:SQUAD_LEASE_SEC",
        "lease.heartbeatMaxSeconds: 45  # env:SQUAD_HEARTBEAT_MAX_SEC",
        "watch.passSeconds: 0.5  # env:SQUAD_WATCH_SEC",
        "retries.usageLimitHoldSeconds: 60  # env:SQUAD_LIMIT_SEC",
        "retries.maxFailures: 4  # applied",
        "workers.max: 5  # applied",
        "machine.workers.max: 6  # default",
    ] {
        assert!(text.lines().any(|l| l == line), "{line} not in\n{text}");
    }
    let rows = json(&render(&set, true, "/s")).unwrap();
    let lease = rows.get("lease.seconds").unwrap();
    assert_eq!(
        lease.get("source"),
        Some(&Value::str("env:SQUAD_LEASE_SEC"))
    );
    assert_eq!(lease.get("value"), Some(&Value::int(30)));
    let max = rows.get("workers.max").unwrap();
    assert_eq!(max.get("source"), Some(&Value::str("applied")));
    assert_eq!(
        max.get("at"),
        Some(&Value::str("/s/p/applied/squad.yaml:10"))
    );
    let bad = env_of(&[("SQUAD_LEASE_SEC", "soon")]);
    let err = e.config_with("p", &bad).unwrap_err();
    assert_eq!(
        (err.file.as_str(), err.msg.as_str()),
        ("env", "SQUAD_LEASE_SEC is \"soon\", not a number above 0")
    );
}

#[test]
fn the_docs_config_example_is_what_config_prints() {
    let yaml = DOC
        .split("```yaml\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let want = DOC
        .split("```text\n")
        .find(|b| b.starts_with("name: acme  # applied"))
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let e = engine();
    e.store.put("acme/squad.yaml", yaml);
    e.apply("acme", "owner").unwrap();
    let env = env_of(&[("SQUAD_WATCH_SEC", "120")]);
    let project = e.project("acme").unwrap();
    let set = e
        .settings("acme", &project, &Machine::default(), None, &env, 8)
        .unwrap();
    let got = render(&set, false, "/s");
    for line in want.lines() {
        assert!(got.lines().any(|l| l == line), "{line} not in\n{got}");
    }
}

#[test]
fn every_call_reads_only_the_asked_projects_namespace() {
    let e = engine();
    e.store.put("p/squad.yaml", FULL);
    e.store
        .put("q/squad.yaml", FULL.replace("name: p", "name: q"));
    e.store
        .put("q/applied/squad.yaml", FULL.replace("name: p", "name: q"));
    e.store
        .put("q/workers/w.json", r#"{"key": "w", "status": "running"}"#);
    running(&e, "a", "running");
    e.store.forget();
    e.spec("p").unwrap();
    e.plan("p").unwrap();
    e.apply("p", "owner").unwrap();
    e.config_with("p", &no_env).unwrap();
    let project = e.project("p").unwrap();
    e.settings("p", &project, &Machine::default(), None, &no_env, 2)
        .unwrap();
    let opened = e.store.opened();
    assert!(!opened.is_empty());
    let outside: Vec<&String> = opened
        .iter()
        .filter(|f| !f.starts_with("p/") && f.as_str() != "p" && f.as_str() != "config.json")
        .collect();
    assert!(outside.is_empty(), "{outside:?}");
    assert!(opened.iter().any(|f| f == "p/applied/squad.yaml"));
}

#[test]
fn a_bad_env_value_keeps_the_applied_limits_for_the_running_engine() {
    let e = engine();
    e.store.put("p/squad.yaml", FULL);
    e.apply("p", "owner").unwrap();
    std::env::set_var("SQUAD_LIMIT_SEC", "later");
    std::env::set_var("SQUAD_HEARTBEAT_MAX_SEC", "45");
    let cfg = e.config_or_default("p");
    std::env::remove_var("SQUAD_LIMIT_SEC");
    std::env::remove_var("SQUAD_HEARTBEAT_MAX_SEC");
    assert_eq!(cfg.limits.lease_seconds, 240.0);
    assert_eq!(cfg.limits.usage_limit_hold_seconds, 900.0);
    assert_eq!(cfg.limits.heartbeat_max_seconds, 45.0);
    assert_eq!(cfg.worker_command, s(&["run-worker", "{card}"]));
}

fn doc_block(tag: &str) -> String {
    DOC.split(format!("```yaml {tag}\n").as_str())
        .nth(1)
        .and_then(|b| b.split("```").next())
        .unwrap()
        .to_string()
}

#[test]
fn validate_accepts_both_sources_examples_of_the_doc() {
    for tag in ["corporate", "personal"] {
        let e = engine();
        e.store.put("app/squad.yaml", doc_block(tag));
        let (text, _) = e.spec("app").unwrap_or_else(|err| panic!("{tag}: {err}"));
        assert!(text.is_some(), "{tag}");
    }
    let corporate = doc_block("corporate");
    for want in [
        "kind: jira",
        "kind: github-issues",
        "site: https://jira.example",
        "assignee: [dev@example.com]",
        "assignee: [app-dev]",
        "JIRA_TOKEN: [env:APP_JIRA_TOKEN, keychain:app-jira-token]",
        "repos: [app-api, app-web, app-jobs]",
        "inProgress: In Progress",
    ] {
        assert!(corporate.contains(want), "{want}");
    }
    assert_eq!(corporate.matches("into: owner").count(), 2);
    let personal = doc_block("personal");
    for want in ["kind: cards", "kind: gitlab-issues", "into: lead"] {
        assert!(personal.contains(want), "{want}");
    }
}

#[test]
fn validate_names_the_line_of_each_sources_mistake() {
    let head = "apiVersion: squad/v1\nkind: Squad\nspec:\n  repos: [app-api]\n  secrets:\n    TOK: [env:TOK, keychain:tok]\n  sources:\n  - name: s\n";
    let cases = [
        (format!("{head}    kind: vigil\n    assignee: [app-dev]\n"), "squad.yaml:10: spec.sources.assignee does not apply to kind vigil"),
        (format!("{head}    kind: cards\n    assignee: [app-dev]\n"), "squad.yaml:10: spec.sources.assignee does not apply to kind cards"),
        (format!("{head}    kind: github-issues\n    assignee: []\n"), "squad.yaml:10: spec.sources.assignee is empty; leave it out to take every ticket"),
        (format!("{head}    kind: github-issues\n    assignee: ['@me']\n"), "squad.yaml:10: spec.sources.assignee holds @me; name the user: a login, or an email or accountId on jira"),
        (format!("{head}    kind: jira\n    assignee: [me]\n"), "squad.yaml:10: spec.sources.assignee holds me; name the user: a login, or an email or accountId on jira"),
        (format!("{head}    kind: jira\n    statuses:\n      inProgress: ''\n"), "squad.yaml:11: spec.sources.statuses.inProgress is empty"),
        (format!("{head}    kind: gitlab-issues\n    auth:\n      token: GH\n"), "squad.yaml:11: spec.sources.auth.token names GH, not a name in spec.secrets"),
        (format!("{head}    kind: gitlab-pipeline\n    repos: [app-api, app-web]\n"), "squad.yaml:10: spec.sources.repos names app-web, not a repo in spec.repos"),
        (format!("{head}    kind: tickets\n"), "squad.yaml:9: unknown source kind tickets; known: cards, jira, github-issues, gitlab-issues, gitlab-pipeline, vigil"),
    ];
    for (text, want) in cases {
        assert_eq!(validate("p", &text), want, "{text}");
    }
    for ok in [
        format!("{head}    kind: jira\n    site: https://jira.example\n    query: x\n    auth:\n      user: TOK\n      token: TOK\n    assignee: [dev@example.com]\n    statuses:\n      inProgress: Doing\n"),
        format!("{head}    kind: github-issues\n    assignee: [app-dev]\n"),
        format!("{head}    kind: gitlab-issues\n    assignee: [app-dev]\n"),
    ] {
        let e = engine();
        e.store.put("p/squad.yaml", &ok);
        e.spec("p").unwrap_or_else(|err| panic!("{err}\n{ok}"));
    }
}

#[test]
fn every_existing_squad_yaml_keeps_its_secrets_as_one_reference() {
    let cfg = parse(FULL).unwrap();
    assert_eq!(
        cfg.secrets,
        vec![("TOKEN".into(), "keychain:p-token".into())]
    );
}

#[test]
fn the_review_block_of_the_docs_parses_and_the_default_is_loop_off_two_rounds() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml review\n")
        .nth(1)
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let cfg = parse(block).unwrap();
    assert_eq!((cfg.review.loop_on, cfg.review.max_rounds), (true, 2));
    let off = parse("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\n").unwrap();
    assert_eq!((off.review.loop_on, off.review.max_rounds), (false, 2));
}

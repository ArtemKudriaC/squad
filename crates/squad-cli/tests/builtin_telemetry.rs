mod strict_common;

use squad_core::json::{parse, Value};
use std::fs;
use strict_common::*;

const ON: &str = "  telemetry:\n    enabled: true\n";
const PHASES: [&str; 8] = [
    "setup",
    "agent_initial",
    "checks_initial",
    "agent_retries",
    "checks_retries",
    "diff_gates",
    "ai_review",
    "publish",
];

fn default_file(fx: &Fx) -> std::path::PathBuf {
    fx.root.join(".claude/squad/fx/telemetry/runs.jsonl")
}

fn records(fx: &Fx) -> Vec<Value> {
    let text = fs::read_to_string(default_file(fx)).unwrap_or_default();
    text.lines().map(|l| parse(l).unwrap()).collect()
}

fn one(fx: &Fx) -> Value {
    let all = records(fx);
    assert_eq!(all.len(), 1, "{all:?}");
    let r = all[0].clone();
    let phases = r.get("phases_ms").unwrap();
    for k in PHASES {
        assert!(
            phases.get(k).and_then(Value::as_f64).is_some(),
            "{k}: {r:?}"
        );
    }
    for k in [
        "schema_version",
        "run_id",
        "timestamp",
        "repo",
        "card_id",
        "outcome",
        "total_wall_ms",
        "checks_breakdown_ms",
        "llm_calls",
        "retries",
        "risk_score",
        "review_triggered",
        "review_issues_count",
        "diff_gate_failures",
    ] {
        assert!(r.get(k).is_some(), "{k}: {r:?}");
    }
    assert!(s(&r, "timestamp").ends_with('Z'), "{r:?}");
    assert_eq!(
        (s(&r, "repo"), s(&r, "card_id")),
        ("fx".into(), "add-done".into())
    );
    r
}

fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    match v.get(k) {
        Some(Value::Arr(a)) => a,
        other => panic!("{k}: {other:?}"),
    }
}

fn num(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap()
}

#[test]
fn a_green_card_writes_one_line_with_all_phases_and_a_check_per_attempt() {
    let fx = fixture(&Setup {
        ship: ON,
        ..base("tel-green")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let r = one(&fx);
    assert_eq!(s(&r, "outcome"), "pr_opened");
    assert_eq!(s(&r, "run_id"), s(&w, "task_id"));
    assert_eq!(num(&r, "retries"), 0.0);
    let checks = arr(&r, "checks_breakdown_ms");
    assert_eq!(checks.len(), 1, "{r:?}");
    assert_eq!(
        (s(&checks[0], "name"), num(&checks[0], "exit")),
        ("test".into(), 0.0)
    );
    let calls = arr(&r, "llm_calls");
    assert_eq!(calls.len(), 1);
    assert_eq!(s(&calls[0], "stage"), "initial");
    assert_eq!(calls[0].get("parse_error"), Some(&Value::Bool(true)));
    assert!(num(&r, "total_wall_ms") >= num(r.get("phases_ms").unwrap(), "agent_initial"));
}

#[test]
fn failed_checks_after_two_fix_rounds_record_every_call_and_check() {
    let fx = fixture(&Setup {
        ship: ON,
        test: r#"[sh, -c, "false"]"#,
        ..base("tel-checks")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
    let r = one(&fx);
    assert_eq!(s(&r, "outcome"), "failed_checks");
    assert_eq!(num(&r, "retries"), 2.0);
    let stages: Vec<String> = arr(&r, "llm_calls").iter().map(|c| s(c, "stage")).collect();
    assert_eq!(stages, ["initial", "retry_1", "retry_2"]);
    let attempts: Vec<f64> = arr(&r, "checks_breakdown_ms")
        .iter()
        .map(|c| num(c, "attempt"))
        .collect();
    assert_eq!(attempts, [0.0, 1.0, 2.0]);
    assert_eq!(num(&arr(&r, "checks_breakdown_ms")[2], "exit"), 1.0);
}

#[test]
fn a_diff_gate_failure_is_named_in_the_record() {
    let fx = fixture(&Setup {
        first: "echo done > done.txt; printf 'const a = 1; // %s-line\\n' eslint-disable > src.ts",
        resumed: "echo ok > fixed.txt",
        options: "    fixRounds: 1\n    diffGates: true\n",
        ship: ON,
        ..base("tel-gate")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
    let r = one(&fx);
    assert_eq!(s(&r, "outcome"), "failed_diff_gates");
    let failures = arr(&r, "diff_gate_failures");
    assert!(
        failures
            .iter()
            .any(|f| f.as_str().is_some_and(|t| t.contains("src.ts"))),
        "{r:?}"
    );
}

#[test]
fn a_worker_that_exits_non_zero_writes_an_error_line() {
    let fx = fixture(&Setup {
        first: "exit 1",
        ship: ON,
        ..base("tel-error")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    let r = one(&fx);
    assert_eq!(s(&r, "outcome"), "error");
    assert_eq!(arr(&r, "llm_calls").len(), 1);
}

#[test]
fn a_review_is_timed_counted_and_scored() {
    let fx = fixture(&Setup {
        first: "echo done > done.txt; mkdir -p k8s; echo x > k8s/a.yml",
        ship: "  ship:\n    review: risk\n  telemetry:\n    enabled: true\n",
        ..base("tel-review")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let r = one(&fx);
    assert_eq!(r.get("review_triggered"), Some(&Value::Bool(true)));
    assert_eq!(num(&r, "review_issues_count"), 0.0);
    assert!(num(&r, "risk_score") >= 1.0, "{r:?}");
    let stages: Vec<String> = arr(&r, "llm_calls").iter().map(|c| s(c, "stage")).collect();
    assert_eq!(stages, ["initial", "review"]);
}

#[test]
fn telemetry_is_off_by_default_and_creates_no_file() {
    let fx = fixture(&base("tel-off"));
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert!(!fx.root.join(".claude/squad/fx/telemetry").exists());
}

#[test]
fn an_unwritable_telemetry_path_does_not_fail_the_card() {
    let fx = fixture(&Setup {
        ship: "  telemetry:\n    enabled: true\n    file: README.md/sub/runs.jsonl\n",
        ..base("tel-bad-path")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert!(!default_file(&fx).exists());
}

#[test]
fn the_file_key_moves_the_record() {
    let fx = fixture(&Setup {
        ship: "  telemetry:\n    enabled: true\n    file: out/t.jsonl\n",
        ..base("tel-file")
    });
    run_card(&fx);
    assert_eq!(
        fs::read_to_string(fx.root.join("out/t.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(!default_file(&fx).exists());
}

#[test]
fn the_report_reads_the_file_and_skips_a_malformed_line() {
    let fx = fixture(&Setup {
        ship: ON,
        ..base("tel-report")
    });
    run_card(&fx);
    let file = default_file(&fx);
    let mut text = fs::read_to_string(&file).unwrap();
    text = format!("garbage line\n{text}{{\"x\":1}}\n");
    fs::write(&file, text).unwrap();
    let out = ok(&squad(&fx, &["telemetry", "fx"]));
    assert!(
        out.starts_with("1 runs (2 unreadable lines skipped)"),
        "{out}"
    );
    assert!(out.contains("outcomes: pr_opened 1"), "{out}");
    assert!(
        out.contains("agent_initial") && out.contains("llm calls by stage"),
        "{out}"
    );
    let last = ok(&squad(&fx, &["telemetry", "fx", "--last", "1"]));
    assert!(last.starts_with("1 runs"), "{last}");
    let bad = squad(&fx, &["telemetry", "fx", "--last", "0"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn the_report_without_a_file_fails_and_says_how_to_turn_it_on() {
    let fx = fixture(&base("tel-nofile"));
    let o = squad(&fx, &["telemetry", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("spec.telemetry.enabled"));
}

#[test]
fn a_bad_telemetry_value_is_refused_with_its_line_and_plan_shows_it_on() {
    let fx = fixture(&base("tel-cfg"));
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let good = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        good.replace("  worker:", "  telemetry:\n    enabled: maybe\n  worker:"),
    )
    .unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("spec.telemetry.enabled is maybe, not true or false")
            && err.contains("squad.yaml:"),
        "{err}"
    );
    fs::write(&f, &good).unwrap();
    ok(&squad(&fx, &["apply", "fx"]));
    fs::write(
        &f,
        good.replace("  worker:", "  telemetry:\n    enabled: true\n  worker:"),
    )
    .unwrap();
    let o = squad(&fx, &["plan", "fx"]);
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stdout).contains("telemetry.enabled"));
}

const REAL: &str = r#"echo done > done.txt; echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":9000,"duration_api_ms":6500,"num_turns":4,"result":"ok","session_id":"s","total_cost_usd":0.5,"usage":{"input_tokens":10,"cache_creation_input_tokens":30,"cache_read_input_tokens":20,"output_tokens":40}}'"#;

#[test]
fn a_real_claude_json_answer_fills_the_call_and_the_pipeline_still_ships() {
    let fx = fixture(&Setup {
        first: REAL,
        ship: ON,
        ..base("tel-json")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let r = one(&fx);
    let c = &arr(&r, "llm_calls")[0];
    let got: Vec<f64> = [
        "duration_ms",
        "duration_api_ms",
        "local_tools_ms",
        "num_turns",
        "input_tokens",
        "cache_read_tokens",
        "cache_create_tokens",
        "output_tokens",
        "total_cost_usd",
    ]
    .iter()
    .map(|k| num(c, k))
    .collect();
    assert_eq!(
        got,
        [9000.0, 6500.0, 2500.0, 4.0, 10.0, 20.0, 30.0, 40.0, 0.5]
    );
    assert_eq!(c.get("parse_error"), Some(&Value::Bool(false)));
    assert_eq!(num(w.get("cost").unwrap(), "tokens_in"), 10.0, "{w:?}");
}

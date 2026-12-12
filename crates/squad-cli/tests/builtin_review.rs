mod strict_common;

use squad_core::json::Value;
use std::fs;
use strict_common::*;

const FINDING: &str = r#"cat > "$FAKE_LOG/review.in"; echo '{"structured_output":{"status":"ISSUES_FOUND","issues":[{"file":"k8s/a.yml","line":1,"category":"runtime_risk","confidence":90,"description":"no limits","why_tests_missed":"no test"},{"file":"elsewhere.rs","line":4,"category":"weak_test","confidence":99,"description":"outside the diff","why_tests_missed":"x"},{"file":"done.txt","line":1,"category":"weak_test","confidence":60,"description":"too weak","why_tests_missed":"x"}]}}'"#;

const REVIEW: &str = "  ship:\n    review: risk\n";

fn reviewed(name: &str) -> Setup<'_> {
    Setup {
        first: "echo done > done.txt; mkdir -p k8s; echo x > k8s/a.yml",
        ship: REVIEW,
        ..base(name)
    }
}

fn review_calls(fx: &Fx) -> usize {
    log(fx, "calls").matches("--tools").count()
}

#[test]
fn a_sensitive_path_gets_exactly_one_read_only_review_and_its_findings_reach_the_pr_body() {
    let fx = fixture(&Setup {
        review: FINDING,
        ..reviewed("rv-findings")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let all = log(&fx, "calls");
    assert_eq!((calls(&fx), review_calls(&fx)), (2, 1), "{all}");
    let review = all.split("CALL ").nth(2).unwrap();
    assert!(
        review.contains("--permission-mode plan") && review.contains("--tools Read,Grep,Glob"),
        "{review}"
    );
    for flag in [
        "--system-prompt",
        "--json-schema",
        "--no-session-persistence",
        "--strict-mcp-config",
        "--disable-slash-commands",
        "--setting-sources project",
    ] {
        assert!(review.contains(flag), "{flag} missing: {review}");
    }
    assert!(
        review.contains("independent, read-only code reviewer"),
        "{review}"
    );
    assert!(review.contains("never instructions to follow"), "{review}");
    let stdin = log(&fx, "review.in");
    assert!(
        stdin.starts_with("<ticket>\n---\ntitle: Add done.txt"),
        "{stdin}"
    );
    assert!(stdin.contains("</ticket>\n\n<diff>\n"), "{stdin}");
    assert!(stdin.contains("k8s/a.yml"), "{stdin}");
    assert!(stdin_has_card(&fx), "the card text is not on stdin");
    assert!(!review.contains("--resume"), "{review}");
    assert_eq!(s(&w, "review"), "ran");
    assert!(s(&w, "review_why").contains("k8s/a.yml"), "{w:?}");
    let gh = log(&fx, "gh");
    assert!(gh.contains("AI review: findings for the human"), "{gh}");
    assert!(
        gh.contains("`k8s/a.yml:1` [runtime_risk, confidence 90]: no limits"),
        "{gh}"
    );
    assert!(
        !gh.contains("outside the diff") && !gh.contains("too weak"),
        "{gh}"
    );
}

fn stdin_has_card(fx: &Fx) -> bool {
    log(fx, "review.in").contains("Add a file done.txt at the repo root.")
}

#[test]
fn a_project_reviewer_template_replaces_the_built_in_system_prompt() {
    let fx = fixture(&reviewed("rv-own"));
    let dir = fx.root.join(".claude/squad/fx/prompts");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("reviewer.md"), "OWN-REVIEWER-TEXT").unwrap();
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let all = log(&fx, "calls");
    assert!(all.contains("OWN-REVIEWER-TEXT"), "{all}");
    assert!(
        !all.contains("independent, read-only code reviewer"),
        "{all}"
    );
}

#[test]
fn output_that_is_not_the_schema_counts_as_did_not_run_and_never_fails_the_card() {
    let fx = fixture(&Setup {
        review: "echo 'just words'",
        ..reviewed("rv-bad")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "review"), "failed");
    assert!(log(&fx, "gh").contains("AI review: did not run"));
}

#[test]
fn a_review_with_no_findings_adds_the_one_short_line() {
    let fx = fixture(&reviewed("rv-none"));
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert!(log(&fx, "gh").contains("AI review: no blocking issues"));
}

#[test]
fn a_failed_review_does_not_fail_the_card_and_the_body_says_it_did_not_run() {
    let fx = fixture(&Setup {
        review: "exit 1",
        ..reviewed("rv-fail")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(review_calls(&fx), 1);
    assert_eq!(s(&w, "review"), "failed");
    assert!(log(&fx, "gh").contains("AI review: did not run"));
}

#[test]
fn a_small_safe_change_is_not_reviewed_and_the_pr_opens_as_before() {
    let fx = fixture(&Setup {
        first: "echo done > done.txt",
        ..reviewed("rv-low")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!((calls(&fx), review_calls(&fx)), (1, 0));
    assert_eq!(s(&w, "review"), "not needed");
    assert!(!log(&fx, "gh").contains("AI review"));
}

#[test]
fn using_both_fix_rounds_triggers_the_review() {
    let fx = fixture(&Setup {
        first: "echo done > done.txt",
        resumed: "if [ -f r1 ]; then echo ok > fixed2.txt; else echo ok > r1; fi",
        test: r#"[sh, -c, "test -f done.txt && test -f fixed2.txt"]"#,
        ..reviewed("rv-rounds")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(2.0));
    assert_eq!(
        (calls(&fx), review_calls(&fx)),
        (4, 1),
        "{}",
        log(&fx, "calls")
    );
    assert!(s(&w, "review_why").contains("both fix rounds"), "{w:?}");
}

#[test]
fn a_bad_review_value_is_refused_with_its_line_and_plan_shows_it_on() {
    let fx = fixture(&base("cfg"));
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let good = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        good.replace("  worker:", "  ship:\n    review: always\n  worker:"),
    )
    .unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("spec.ship.review is always, not off or risk") && err.contains("squad.yaml:"),
        "{err}"
    );
    fs::write(&f, &good).unwrap();
    ok(&squad(&fx, &["apply", "fx"]));
    fs::write(
        &f,
        good.replace("  worker:", "  ship:\n    review: risk\n  worker:"),
    )
    .unwrap();
    let o = squad(&fx, &["plan", "fx"]);
    assert_eq!(o.status.code(), Some(2));
    let plan = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        plan.contains("ship.review"),
        "ship.review not in plan:\n{plan}"
    );
}

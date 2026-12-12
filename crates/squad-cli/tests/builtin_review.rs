mod strict_common;

use squad_core::json::Value;
use std::fs;
use strict_common::*;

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
        review: "echo '{\"result\":\"k8s/a.yml:1: no limits\"}'",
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
    assert!(
        review.contains("Add a file done.txt at the repo root."),
        "{review}"
    );
    assert!(review.contains("k8s/a.yml"), "{review}");
    assert!(!review.contains("--resume"), "{review}");
    assert_eq!(s(&w, "review"), "ran");
    assert!(s(&w, "review_why").contains("k8s/a.yml"), "{w:?}");
    let gh = log(&fx, "gh");
    assert!(gh.contains("AI review: findings for the human"), "{gh}");
    assert!(gh.contains("k8s/a.yml:1: no limits"), "{gh}");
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

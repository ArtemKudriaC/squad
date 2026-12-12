mod strict_common;

use std::fs;
use std::process::Command;
use strict_common::*;

const NEEDS_DONE: &str =
    "test_files: \"for f in {files}; do test -f \\\"$f\\\" || exit 2; done; test -f done.txt\"\n";

fn red_green(name: &str) -> Setup<'_> {
    Setup {
        first: "echo done > done.txt; mkdir -p tests; echo t > tests/new.test.ts",
        options: "    fixRounds: 2\n    redGreen: true\n",
        repo_file: Some(NEEDS_DONE),
        ..base(name)
    }
}

#[test]
fn new_tests_that_fail_on_the_base_commit_pass_the_red_green_gate() {
    let fx = fixture(&red_green("rg-red"));
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(calls(&fx), 1);
    let verdict = run_json(&fx, &w, "verdict.json");
    let rg = criterion(&verdict, "gate:redgreen").unwrap();
    assert_eq!(s(&rg, "status"), "MET", "{rg:?}");
    let run = fx.root.join("runs").join(s(&w, "task_id"));
    assert!(
        !run.join("redgreen").exists(),
        "the scratch worktree stayed"
    );
    let list = Command::new(real("git"))
        .args(["worktree", "list"])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    assert!(!String::from_utf8_lossy(&list.stdout).contains("redgreen"));
}

#[test]
fn new_tests_that_pass_on_the_base_commit_reach_the_worker_in_a_fix_round() {
    let fx = fixture(&Setup {
        repo_file: Some("test_files: \"true # {files}\"\n"),
        ..red_green("rg-green")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
    let all = log(&fx, "calls");
    assert_eq!(calls(&fx), 3, "{all}");
    let resumed = all.split("CALL ").nth(2).unwrap();
    assert!(
        resumed.contains("The new tests pass on the base commit without your change"),
        "{resumed}"
    );
    assert!(resumed.contains("tests/new.test.ts"), "{resumed}");
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(
        s(&criterion(&verdict, "gate:redgreen").unwrap(), "status"),
        "UNMET"
    );
}

#[test]
fn no_test_files_command_is_not_verified_and_a_refactor_card_skips_the_gate() {
    let fx = fixture(&Setup {
        repo_file: None,
        ..red_green("rg-none")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(s(&verdict, "overall"), "met-with-unverified");
    let rg = criterion(&verdict, "gate:redgreen").unwrap();
    assert_eq!(s(&rg, "status"), "not-verified");
    assert!(s(&rg, "why").contains("no test_files command"), "{rg:?}");

    let fx = fixture(&Setup {
        card_extra: "category: refactor\n",
        repo_file: Some("test_files: \"true # {files}\"\n"),
        ..red_green("rg-refactor")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(calls(&fx), 1);
    assert!(criterion(&run_json(&fx, &w, "verdict.json"), "gate:redgreen").is_none());
}

#[test]
fn the_repo_file_test_files_command_needs_the_files_placeholder() {
    let fx = fixture(&Setup {
        repo_file: Some("test_files: \"jest\"\n"),
        ..red_green("rg-badfile")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    assert!(
        s(&w, "reason").contains("test_files must contain {files}"),
        "{w:?}"
    );
}

#[test]
fn a_bad_red_green_value_is_refused_with_its_line_and_plan_shows_it_on() {
    let fx = fixture(&base("cfg"));
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let good = fs::read_to_string(&f).unwrap();
    fs::write(&f, good.replace("    fixRounds: 2\n", "    redGreen: 1\n")).unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("spec.test.redGreen is 1, not true or false") && err.contains("squad.yaml:"),
        "{err}"
    );
    fs::write(&f, &good).unwrap();
    ok(&squad(&fx, &["apply", "fx"]));
    fs::write(
        &f,
        good.replace(
            "    fixRounds: 2\n",
            "    fixRounds: 2\n    redGreen: true\n",
        ),
    )
    .unwrap();
    let o = squad(&fx, &["plan", "fx"]);
    assert_eq!(o.status.code(), Some(2));
    let plan = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        plan.contains("test.redGreen"),
        "test.redGreen not in plan:\n{plan}"
    );
}

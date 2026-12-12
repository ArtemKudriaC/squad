mod strict_common;

use squad_core::json::Value;
use std::fs;
use strict_common::*;

const SILENCER: &str = "printf 'const a = 1; // %s-line\\n' eslint-disable > src.ts";

fn gates_on(name: &str) -> Setup<'_> {
    Setup {
        options: "    fixRounds: 2\n    diffGates: true\n",
        ..base(name)
    }
}

#[test]
fn a_new_suppression_goes_back_to_the_worker_with_its_file_and_line_then_the_card_passes() {
    let first = format!("echo done > done.txt; {SILENCER}");
    let fx = fixture(&Setup {
        first: &first,
        resumed: "echo 'const a = 1;' > src.ts",
        ..gates_on("gate-fix")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(w.get("fix_rounds").and_then(Value::as_f64), Some(1.0));
    let all = log(&fx, "calls");
    assert_eq!(calls(&fx), 2, "{all}");
    let resumed = all.split("CALL ").nth(2).unwrap();
    assert!(
        resumed.contains("src.ts:1: remove the added `eslint-disable`"),
        "{resumed}"
    );
    let verdict = run_json(&fx, &w, "verdict.json");
    assert_eq!(
        s(&criterion(&verdict, "gate:diff").unwrap(), "status"),
        "MET"
    );
}

#[test]
fn a_gate_still_red_after_both_rounds_ends_the_card_unmet() {
    let first = format!("echo done > done.txt; {SILENCER}");
    let fx = fixture(&Setup {
        first: &first,
        resumed: "echo again > fixed.txt",
        ..gates_on("gate-unmet")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "unmet", "{w:?}");
    assert_eq!(calls(&fx), 3);
    let verdict = run_json(&fx, &w, "verdict.json");
    let gate = criterion(&verdict, "gate:diff").unwrap();
    assert_eq!(s(&gate, "status"), "UNMET");
    assert!(s(&gate, "why").contains("src.ts:1"), "{gate:?}");
    assert_eq!(log(&fx, "gh"), "");
}

#[test]
fn with_the_keys_absent_the_same_change_ships_in_one_call_and_adds_no_criterion() {
    let first = format!("echo done > done.txt; {SILENCER}");
    let fx = fixture(&Setup {
        first: &first,
        ..base("gate-off")
    });
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(calls(&fx), 1);
    assert!(w.get("review").is_none(), "{w:?}");
    let verdict = run_json(&fx, &w, "verdict.json");
    assert!(criterion(&verdict, "gate:diff").is_none());
    assert!(criterion(&verdict, "gate:redgreen").is_none());
}

#[test]
fn the_strict_example_in_the_config_doc_validates() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml builtin-strict\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("docs/config.md has a ```yaml builtin-strict block");
    let fx = fixture(&base("doc"));
    fs::write(
        fx.root.join(".claude/squad/fx/squad.yaml"),
        block.replace("name: blog", "name: fx"),
    )
    .unwrap();
    ok(&squad(&fx, &["validate", "fx"]));
}

#[test]
fn a_bad_diff_gates_value_is_refused_with_its_line_and_plan_shows_it_on() {
    let fx = fixture(&base("cfg"));
    ok(&squad(&fx, &["validate", "fx"]));
    let f = fx.root.join(".claude/squad/fx/squad.yaml");
    let good = fs::read_to_string(&f).unwrap();
    fs::write(
        &f,
        good.replace("    fixRounds: 2\n", "    diffGates: maybe\n"),
    )
    .unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("spec.test.diffGates is maybe, not true or false")
            && err.contains("squad.yaml:"),
        "{err}"
    );
    fs::write(&f, &good).unwrap();
    ok(&squad(&fx, &["apply", "fx"]));
    fs::write(
        &f,
        good.replace(
            "    fixRounds: 2\n",
            "    fixRounds: 2\n    diffGates: true\n",
        ),
    )
    .unwrap();
    let o = squad(&fx, &["plan", "fx"]);
    assert_eq!(o.status.code(), Some(2));
    let plan = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        plan.contains("test.diffGates"),
        "test.diffGates not in plan:\n{plan}"
    );
}

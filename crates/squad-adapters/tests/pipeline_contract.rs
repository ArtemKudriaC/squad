use squad_adapters::yaml::{parse, parse_with_pipeline};
use squad_core::config::Pipeline;
use squad_core::json::parse as json;
use squad_core::schema::{self, overall_lets_it_ship, Overall, NAMES};
use std::fs;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> squad_core::json::Value {
    let f = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../squad-core/tests/fixtures/ai-core")
        .join(name);
    json(&fs::read_to_string(f).unwrap()).unwrap()
}

fn examples(doc: &str, kind: &str) -> Vec<String> {
    examples_of(doc, &format!("```json {kind}\n"))
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

#[test]
fn each_schema_doc_has_a_valid_and_an_invalid_example_and_the_check_agrees() {
    for name in NAMES {
        let f = repo().join(format!("docs/schemas/{name}.v1.md"));
        let doc = fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let (good, bad) = (examples(&doc, "valid"), examples(&doc, "invalid"));
        assert_eq!(
            (good.len(), bad.len()),
            (1, 1),
            "{name}: one valid and one invalid example"
        );
        for g in &good {
            let v = json(g).unwrap_or_else(|e| panic!("{name}: valid example is no JSON: {e}"));
            assert_eq!(schema::check(name, &v), Ok(()), "{name}: {g}");
        }
        for b in &bad {
            let v = json(b).unwrap_or_else(|e| panic!("{name}: invalid example is no JSON: {e}"));
            assert!(schema::check(name, &v).is_err(), "{name} accepts: {b}");
        }
    }
}

#[test]
fn ai_core_verdicts_read_as_v1() {
    for (file, want) in [
        ("verdict-all-met.json", Overall::Met),
        (
            "verdict-all-met-with-unverified.json",
            Overall::MetWithUnverified,
        ),
        ("verdict-unmet.json", Overall::Unmet),
    ] {
        assert_eq!(schema::verdict(&fixture(file)), Ok(want), "{file}");
    }
}

#[test]
fn v1_and_ai_core_overall_names_both_read_and_only_met_ships() {
    for (o, want, ships) in [
        ("met", Some(Overall::Met), true),
        ("all-met", Some(Overall::Met), true),
        (
            "met-with-unverified",
            Some(Overall::MetWithUnverified),
            true,
        ),
        (
            "all-met-with-unverified",
            Some(Overall::MetWithUnverified),
            true,
        ),
        ("unmet", Some(Overall::Unmet), false),
        ("blocked", None, false),
        ("", None, false),
    ] {
        assert_eq!(Overall::parse(o), want, "{o}");
        assert_eq!(overall_lets_it_ship(o), ships, "{o}");
    }
    let v1 =
        json(r#"{"schema": "squad.verdict/v1", "task_id": "t", "overall": "met", "criteria": []}"#)
            .unwrap();
    assert_eq!(schema::verdict(&v1), Ok(Overall::Met));
    let other =
        json(r#"{"schema": "squad.verdict/v2", "task_id": "t", "overall": "met", "criteria": []}"#)
            .unwrap();
    assert!(schema::verdict(&other).is_err());
}

#[test]
fn ai_core_shipped_reads_as_v1() {
    assert_eq!(
        schema::shipped_mr_url(&fixture("SHIPPED.json")),
        Ok("https://github.com/ArtemKudriaC/ai-core/pull/165".to_string())
    );
}

const FULL: &str = "apiVersion: squad/v1
kind: Squad
spec:
  pipeline:
    runs: work/runs
    new_run: [mk-run, \"{repo}\"]
    worker: [run-worker, \"{card}\"]
    evidence: [test-it, \"{task_id}\"]
    verdict: [judge, \"{task_id}\"]
    ship: [open-pr, \"{task_id}\"]
    forge: [forge-ask]
    hooks:
      lease: [squad, lease, \"{project}\", \"{key}\"]
      stop: [say-stop, \"{key}\"]
";

#[test]
fn every_pipeline_key_parses() {
    let (_, pl) = parse_with_pipeline(FULL).unwrap();
    assert_eq!(
        pl,
        Pipeline {
            runs: "work/runs".into(),
            new_run: s(&["mk-run", "{repo}"]),
            worker: s(&["run-worker", "{card}"]),
            evidence: s(&["test-it", "{task_id}"]),
            verdict: s(&["judge", "{task_id}"]),
            ship: s(&["open-pr", "{task_id}"]),
            forge: s(&["forge-ask"]),
            hooks_lease: s(&["squad", "lease", "{project}", "{key}"]),
            hooks_stop: s(&["say-stop", "{key}"]),
        }
    );
}

#[test]
fn an_unknown_pipeline_key_is_an_error_with_its_line() {
    for (text, want) in [
        (
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline:\n    runs: r\n    shipp: [x]\n",
            "squad.yaml:6: unknown key spec.pipeline.shipp",
        ),
        (
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline:\n    hooks:\n      lease: [a]\n      start: [b]\n",
            "squad.yaml:7: unknown key spec.pipeline.hooks.start",
        ),
        (
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline: [builtin]\n",
            "squad.yaml:4: spec.pipeline must be a mapping",
        ),
        (
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline:\n    runs: [a, b]\n",
            "squad.yaml:5: spec.pipeline.runs must be a single value",
        ),
    ] {
        assert_eq!(parse(text).unwrap_err().to_string(), want);
    }
}

#[test]
fn no_pipeline_key_gives_the_values_ai_core_runs_today() {
    let today = s(&[
        "bin/drain",
        "--root",
        "{root}",
        "--card",
        "{card}",
        "--name",
        "{key}",
    ]);
    let ai_core = Pipeline {
        runs: "runs".into(),
        new_run: s(&["bin/new-run", "{repo}"]),
        worker: today.clone(),
        evidence: s(&["bin/evidence", "{repo}", "{task_id}"]),
        verdict: s(&["bin/verdict-json", "{task_id}"]),
        ship: s(&["bin/ship-run", "{repo}", "{task_id}"]),
        forge: s(&["bin/corrections", "adapter"]),
        hooks_lease: s(&["squad", "lease", "{project}", "{key}"]),
        hooks_stop: Vec::new(),
    };
    assert_eq!(Pipeline::default(), ai_core);
    let (_, pl) =
        parse_with_pipeline("apiVersion: squad/v1\nkind: Squad\nspec:\n  rust: true\n").unwrap();
    assert_eq!(pl, ai_core);
    let own =
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/w, \"{card}\"]\n";
    let (cfg, pl) = parse_with_pipeline(own).unwrap();
    assert_eq!(
        (cfg.worker_command, pl.worker.clone()),
        (s(&["bin/w", "{card}"]), s(&["bin/w", "{card}"]))
    );
    assert_eq!(
        Pipeline {
            worker: today,
            ..pl
        },
        ai_core
    );
}

#[test]
fn the_pipeline_example_in_the_config_doc_is_the_default() {
    let doc = fs::read_to_string(repo().join("docs/config.md")).unwrap();
    let block = examples_of(&doc, "```yaml pipeline\n");
    assert_eq!(block.len(), 1);
    let (_, pl) = parse_with_pipeline(&block[0]).unwrap();
    assert_eq!(pl, Pipeline::default());
}

fn examples_of(doc: &str, open: &str) -> Vec<String> {
    doc.split(open)
        .skip(1)
        .map(|b| b.split("```").next().unwrap().to_string())
        .collect()
}

use squad_core::cmds::{judging_sha, record_path, red_row, unjudged, upto_sha};
use squad_core::json::{parse, Value};
use std::cell::Cell;

fn defaults() -> Vec<String> {
    [
        "metrics/**",
        "runs/**",
        "reports/**",
        "queue/**",
        ".claude/squad/**",
        "llm-wiki/**",
        "*.md",
    ]
    .map(String::from)
    .to_vec()
}

fn strings(v: &Value) -> Vec<String> {
    match v {
        Value::Arr(a) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

fn hold(rows: &[Value], main: &str, records: &[String], changed: Option<Vec<String>>) -> String {
    let sha = judging_sha(rows, Some(main), records, |_, _| changed);
    match red_row(upto_sha(rows, sha), sha, |_| false).or_else(|| unjudged(rows, sha)) {
        None => "start".into(),
        Some(r) if r.get("unjudged").is_some() => {
            format!("unjudged {}", r.get("sha").and_then(Value::as_str).unwrap())
        }
        Some(r) => format!("red {}", r.get("sha").and_then(Value::as_str).unwrap()),
    }
}

#[test]
fn a_main_that_changed_only_records_is_judged_by_the_newest_row() {
    let cases = parse(include_str!("fixtures/main-judged/cases.json")).unwrap();
    let Value::Arr(cases) = cases else {
        panic!("cases")
    };
    for c in &cases {
        let name = c.get("name").and_then(Value::as_str).unwrap();
        let rows = match c.get("rows") {
            Some(Value::Arr(r)) => r.clone(),
            _ => panic!("{name}: rows"),
        };
        let main = c.get("main").and_then(Value::as_str).unwrap();
        let records = c.get("records").map_or_else(defaults, strings);
        let changed = match c.get("changed") {
            Some(Value::Null) | None => None,
            Some(v) => Some(strings(v)),
        };
        let want = c.get("want").and_then(Value::as_str).unwrap();
        assert_eq!(hold(&rows, main, &records, changed), want, "{name}");
    }
}

#[test]
fn a_single_star_stays_in_one_directory_and_a_double_star_crosses_them() {
    let g = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert!(record_path("README.md", &g(&["*.md"])));
    assert!(!record_path("docs/a.md", &g(&["*.md"])));
    assert!(record_path("docs/a.md", &g(&["docs/*.md"])));
    assert!(record_path("metrics/a/b/c.jsonl", &g(&["metrics/**"])));
    assert!(!record_path("metricsx/a", &g(&["metrics/**"])));
    assert!(!record_path("src/metrics/a", &g(&["metrics/**"])));
    assert!(record_path("a/b.md", &g(&["**/*.md"])));
    assert!(record_path("ab", &g(&["a?"])));
    assert!(!record_path("a/", &g(&["a?"])));
    assert!(!record_path("anything", &[]));
}

#[test]
fn no_main_sha_or_no_rows_never_asks_for_the_changed_paths() {
    let asked = Cell::new(false);
    let ask = |_: &str, _: &str| {
        asked.set(true);
        Some(Vec::new())
    };
    let recs = defaults();
    assert_eq!(judging_sha(&[], Some("b"), &recs, ask), Some("b"));
    let rows = [parse(r#"{"sha": "a", "red": false}"#).unwrap()];
    assert_eq!(judging_sha(&rows, None, &recs, ask), None);
    assert_eq!(judging_sha(&rows, Some("a"), &recs, ask), Some("a"));
    assert!(!asked.get());
}

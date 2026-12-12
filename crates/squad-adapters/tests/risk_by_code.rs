use squad_adapters::ship::risk_by_code;
use squad_core::json::parse;

fn verdict(overall: &str, statuses: &[&str]) -> squad_core::json::Value {
    let rows: Vec<String> = statuses
        .iter()
        .enumerate()
        .map(|(i, s)| format!(r#"{{"name": "c{i}", "status": "{s}", "why": ""}}"#))
        .collect();
    parse(&format!(
        r#"{{"overall": "{overall}", "criteria": [{}]}}"#,
        rows.join(",")
    ))
    .unwrap()
}

#[test]
fn every_criterion_met_and_a_small_change_is_low() {
    let v = verdict("met", &["MET", "MET"]);
    assert_eq!(
        risk_by_code(&v, 200, 10),
        ("low", "low: 200 changed lines in 10 files".to_string())
    );
}

#[test]
fn a_big_change_is_medium_and_the_reason_names_the_limit() {
    let v = verdict("met", &["MET"]);
    assert_eq!(
        risk_by_code(&v, 312, 3),
        ("medium", "medium: 312 changed lines, above 200".to_string())
    );
    assert_eq!(
        risk_by_code(&v, 5, 11),
        ("medium", "medium: 11 changed files, above 10".to_string())
    );
}

#[test]
fn a_criterion_that_is_not_met_is_high_whatever_the_size() {
    let v = verdict("met-with-unverified", &["MET", "not-verified"]);
    assert_eq!(
        risk_by_code(&v, 1, 1),
        ("high", "high: criterion c1 is not-verified".to_string())
    );
    let v = verdict("unmet", &["UNMET"]);
    assert_eq!(risk_by_code(&v, 1, 1).0, "high");
}

#[test]
fn a_verdict_that_is_not_met_is_high_even_with_no_criteria() {
    let v = verdict("met-with-unverified", &[]);
    assert_eq!(risk_by_code(&v, 1, 1).0, "high");
    assert_eq!(risk_by_code(&parse("{}").unwrap(), 1, 1).0, "high");
}

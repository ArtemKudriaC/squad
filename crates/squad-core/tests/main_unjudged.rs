use squad_core::cmds::{unjudged, upto_sha};
use squad_core::json::{parse, Value};

fn row(text: &str) -> Value {
    parse(text).unwrap()
}

#[test]
fn a_newest_row_for_another_sha_leaves_the_current_sha_unjudged() {
    let rows = [
        row(r#"{"sha": "older", "red": false}"#),
        row(r#"{"sha": "old", "red": true}"#),
    ];
    let u = unjudged(&rows, Some("new")).expect("unjudged");
    assert_eq!(u.get("sha").and_then(Value::as_str), Some("new"));
    assert_eq!(u.get("unjudged"), Some(&Value::Bool(true)));
}

#[test]
fn a_newest_row_for_the_current_sha_judges_it() {
    for red in ["true", "false"] {
        let rows = [row(&format!(r#"{{"sha": "abc", "red": {red}}}"#))];
        assert!(unjudged(&rows, Some("abc")).is_none(), "red={red}");
    }
}

#[test]
fn no_rows_or_an_unreadable_main_is_never_unjudged() {
    assert!(unjudged(&[], Some("abc")).is_none());
    assert!(unjudged(&[row(r#"{"sha": "old", "red": true}"#)], None).is_none());
}

#[test]
fn a_main_rolled_back_to_a_judged_sha_is_judged_by_its_newest_row() {
    let rows = [
        row(r#"{"sha": "a", "red": true}"#),
        row(r#"{"sha": "a", "red": false}"#),
        row(r#"{"sha": "b", "red": true}"#),
    ];
    assert!(unjudged(&rows, Some("a")).is_none());
    assert_eq!(upto_sha(&rows, Some("a")).len(), 2);
    assert!(upto_sha(&rows, Some("c")).is_empty());
    assert_eq!(upto_sha(&rows, None).len(), 3);
}

use squad_core::cmds::{fix_closed, green_row, red_row};
use squad_core::json::{parse, Value};

fn row(text: &str) -> Value {
    parse(text).unwrap()
}

#[test]
fn a_fix_main_card_that_ended_or_went_to_the_owner_is_closed() {
    for s in ["done", "cancelled", "stopped", "failed", "needs_owner"] {
        assert!(fix_closed(s), "{s}");
    }
}

#[test]
fn a_fix_main_card_still_queued_or_running_is_open() {
    for s in ["queued", "starting", "running", ""] {
        assert!(!fix_closed(s), "{s}");
    }
}

#[test]
fn the_last_red_row_for_the_current_sha_holds_unless_its_fix_is_closed() {
    let rows = [
        row(r#"{"sha": "old", "red": false}"#),
        row(r#"{"sha": "abc", "red": true, "card": "fix-main-r-abc"}"#),
    ];
    let held = red_row(&rows, Some("abc"), |_| false).expect("held");
    assert_eq!(
        held.get("card").and_then(Value::as_str),
        Some("fix-main-r-abc")
    );
    assert!(red_row(&rows, None, |_| false).is_some());
    assert!(red_row(&rows, Some("abc"), |_| true).is_none());
    assert!(red_row(&rows, Some("new"), |_| false).is_none());
    assert!(red_row(&rows[..1], Some("old"), |_| false).is_none());
    assert!(red_row(&[], None, |_| false).is_none());
}

#[test]
fn only_a_green_last_row_for_the_current_sha_is_green() {
    let rows = [
        row(r#"{"sha": "abc", "red": true}"#),
        row(r#"{"sha": "def", "red": false}"#),
    ];
    assert!(green_row(&rows, Some("def")));
    assert!(green_row(&rows, None));
    assert!(!green_row(&rows, Some("new")));
    assert!(!green_row(&rows[..1], Some("abc")));
    assert!(!green_row(&[row(r#"{"sha": "def"}"#)], Some("def")));
    assert!(!green_row(&[], None));
}

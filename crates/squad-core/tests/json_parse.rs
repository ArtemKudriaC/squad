use squad_core::json::{dumps, parse};

#[test]
fn a_repeated_key_keeps_its_first_place_and_its_last_value() {
    let v = parse("{\"a\": 1, \"b\": 2, \"a\": 3}").unwrap();
    assert_eq!(dumps(&v, None), "{\"a\": 3, \"b\": 2}");
}

#[test]
fn strings_with_and_without_escapes_and_bad_utf8_parse_as_before() {
    let v = parse("[\"plain\", \"a\\tb\", \"\", \"caf\u{e9}\"]").unwrap();
    assert_eq!(
        dumps(&v, None),
        "[\"plain\", \"a\\tb\", \"\", \"café\"]"
    );
    assert!(parse("\"a\u{1}\"").is_err());
    assert!(parse("\"open").is_err());
}

use squad_core::card::{Card, KEYS};

#[test]
fn every_named_key_and_the_body_split_like_python() {
    let mut text = String::from("---\n");
    for k in KEYS {
        text.push_str(&format!("{k}:  value of {k} : with colon \n"));
    }
    text.push_str("custom_key: kept\n---\nBody line\n---\nafter a rule\n");
    let card = Card::parse(&text).expect("a card");
    for k in KEYS {
        assert_eq!(
            card.get(k),
            Some(format!("value of {k} : with colon").as_str()),
            "{k}"
        );
    }
    assert_eq!(card.get("custom_key"), Some("kept"));
    assert_eq!(card.body, "Body line\n---\nafter a rule\n");
    assert_eq!(card.meta.len(), KEYS.len() + 1);
}

#[test]
fn the_first_rule_ends_the_front_matter() {
    let card = Card::parse("---\nrepo: a\n---\n---\nx: y\n").unwrap();
    assert_eq!(card.meta, vec![("repo".to_string(), "a".to_string())]);
    assert_eq!(card.body, "---\nx: y\n");
}

#[test]
fn empty_front_matter_and_empty_body() {
    let card = Card::parse("---\n\n---\n").unwrap();
    assert!(card.meta.is_empty());
    assert_eq!(card.body, "");
}

#[test]
fn a_repeated_key_keeps_its_place_and_its_last_value() {
    let card = Card::parse("---\na: 1\nb: 2\na: 3\nno colon line\n---\nB").unwrap();
    assert_eq!(
        card.meta,
        vec![
            ("a".to_string(), "3".to_string()),
            ("b".to_string(), "2".to_string())
        ]
    );
}

#[test]
fn no_front_matter_is_no_card() {
    assert_eq!(Card::parse("repo: a\nbody"), None);
    assert_eq!(Card::parse("---\nrepo: a\n---"), None);
    assert_eq!(Card::parse("---\n---\nbody"), None);
    assert_eq!(Card::parse(" ---\nrepo: a\n---\nbody"), None);
}

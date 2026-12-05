use squad_core::config::parse_chief_rules;

#[test]
fn the_chief_rules_example_in_the_config_doc_parses() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml chief-rules.yaml\n")
        .nth(1)
        .and_then(|b| b.split("```").next())
        .expect("docs/config.md has a chief-rules.yaml example");
    let kinds: Vec<String> = parse_chief_rules(block)
        .unwrap()
        .into_iter()
        .map(|r| r.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            "requeue-after-merged",
            "drop-after-cancelled",
            "retry-flaky"
        ]
    );
}

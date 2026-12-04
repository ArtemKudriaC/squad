use squad_core::config::{ConfigError, Node};
use squad_core::Engine;
use squad_fakes::{FixedClock, MemFiles};

fn s(v: &str) -> Node {
    Node::Scalar(v.into())
}

fn workers_max_7(_: &str) -> Result<Node, ConfigError> {
    Ok(Node::Map(vec![
        (1, "apiVersion".into(), s("squad/v1")),
        (2, "kind".into(), s("Squad")),
        (
            3,
            "spec".into(),
            Node::Map(vec![(
                4,
                "workers".into(),
                Node::Map(vec![(5, "max".into(), s("7"))]),
            )]),
        ),
    ]))
}

fn secret_value(_: &str) -> Result<Node, ConfigError> {
    Ok(Node::Map(vec![
        (1, "apiVersion".into(), s("squad/v1")),
        (2, "kind".into(), s("Squad")),
        (
            3,
            "spec".into(),
            Node::Map(vec![(
                4,
                "secrets".into(),
                Node::Map(vec![(5, "TOKEN".into(), s("sk-ant-api03-x"))]),
            )]),
        ),
    ]))
}

fn engine(yaml: squad_core::config::Yaml) -> Engine<MemFiles, FixedClock> {
    let e = Engine {
        store: MemFiles::new(),
        clock: FixedClock(0.0),
        yaml,
    };
    e.store.put("p/applied/squad.yaml", "text the port parses");
    e
}

#[test]
fn the_engine_reads_the_tree_its_yaml_port_hands_it() {
    let cfg = engine(workers_max_7).config_with("p", &|_| None).unwrap();
    assert_eq!(cfg.workers_max, 7);
}

#[test]
fn squad_core_runs_its_checks_on_the_parsed_tree() {
    let err = engine(secret_value)
        .config_with("p", &|_| None)
        .unwrap_err();
    assert_eq!(err.line, 5, "{err}");
    assert!(err.msg.contains("env:NAME or keychain:NAME"), "{err}");
}

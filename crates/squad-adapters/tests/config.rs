use squad_adapters::yaml::parse;
use squad_core::config::{Config, ConfigError, Limits};

fn err(text: &str) -> String {
    parse(text).unwrap_err().to_string()
}

#[test]
fn a_full_squad_resource() {
    let cfg = parse(
        "# project squad\napiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: acme\nspec:\n  workers:\n    max: 5  # five\n  cardsDir: \"my cards\"\n  repos:\n  - acme\n  - 'squad'\n",
    )
    .unwrap();
    assert_eq!(
        cfg,
        Config {
            workers_max: 5,
            cards_dir: "my cards".into(),
            repos: vec!["acme".into(), "squad".into()],
            name: "acme".into(),
            ..Config::default()
        }
    );
}

#[test]
fn a_flow_list_and_defaults_for_missing_fields() {
    let cfg = parse("---\napiVersion: squad/v1\nkind: Squad\nspec:\n  repos: [a, b]\n").unwrap();
    assert_eq!(cfg.repos, vec!["a", "b"]);
    assert_eq!(cfg.workers_max, 3);
    assert_eq!(cfg.cards_dir, "cards");
    let empty = parse("apiVersion: squad/v1\nkind: Squad\nspec:\n  repos: []\n").unwrap();
    assert!(empty.repos.is_empty());
}

#[test]
fn defaults_are_the_recorded_values() {
    assert_eq!(
        Config::default(),
        Config {
            workers_max: 3,
            cards_dir: "cards".into(),
            repos: vec![],
            worker_command: vec![],
            worker_resume: vec!["--resume".into(), "{session}".into()],
            rust: false,
            name: String::new(),
            lead: String::new(),
            test_command: vec![],
            test_fix_rounds: 0,
            test_steps: false,
            test_diff_gates: false,
            test_red_green: false,
            ship_review: false,
            ship_sections: false,
            ship_merge: false,
            worktree_repo: false,
            telemetry: false,
            telemetry_file: String::new(),
            secrets: vec![],
            limits: Limits::default(),
            pass_command: Vec::new(),
            review: Default::default(),
        }
    );
}

#[test]
fn unknown_keys_name_their_line() {
    let head = "apiVersion: squad/v1\nkind: Squad\n";
    assert_eq!(
        err(&format!("{head}color: red\n")),
        "squad.yaml:3: unknown key color"
    );
    assert_eq!(
        err(&format!(
            "{head}spec:\n  workers:\n    max: 2\n    min: 1\n"
        )),
        "squad.yaml:6: unknown key spec.workers.min"
    );
    assert_eq!(
        err(&format!("{head}spec:\n\n  extra: 1\n")),
        "squad.yaml:5: unknown key spec.extra"
    );
    assert_eq!(
        err(&format!("{head}metadata:\n  labels: x\n")),
        "squad.yaml:4: unknown key metadata.labels"
    );
}

#[test]
fn wrong_values_name_their_line() {
    assert_eq!(
        err("apiVersion: squad/v2\nkind: Squad\n"),
        "squad.yaml:1: apiVersion is squad/v2, not squad/v1"
    );
    assert_eq!(
        err("apiVersion: squad/v1\nkind: Worker\n"),
        "squad.yaml:2: kind Worker: reserved, not supported yet"
    );
    assert_eq!(
        err("apiVersion: squad/v1\nkind: Machine\n"),
        "squad.yaml:2: kind is Machine, not Squad"
    );
    assert_eq!(
        err("kind: Squad\n"),
        "squad.yaml:1: apiVersion: squad/v1 is missing"
    );
    assert_eq!(
        err("apiVersion: squad/v1\n"),
        "squad.yaml:1: kind: Squad is missing"
    );
    let head = "apiVersion: squad/v1\nkind: Squad\nspec:\n";
    for bad in ["0", "11", "three", "2.5", "+3"] {
        assert_eq!(
            err(&format!("{head}  workers:\n    max: {bad}\n")),
            format!("squad.yaml:5: spec.workers.max is {bad}, not a whole number from 1 to 10")
        );
    }
    assert_eq!(
        err(&format!("{head}  repos: a\n")),
        "squad.yaml:4: spec.repos must be a list"
    );
    assert_eq!(
        err(&format!("{head}  cardsDir: ''\n")),
        "squad.yaml:4: spec.cardsDir is empty"
    );
    assert_eq!(
        err(&format!("{head}  repos:\n  - a\n  - b\n  - b: c\n")),
        "squad.yaml:7: a list item must be a plain value"
    );
}

#[test]
fn broken_yaml_names_its_line() {
    let at = |text: &str| parse(text).unwrap_err().line;
    assert_eq!(at("apiVersion: squad/v1\n  kind: Squad\n"), 2);
    assert_eq!(at("apiVersion: squad/v1\nkind Squad\nspec:\n"), 2);
    assert_eq!(
        err("apiVersion: squad/v1\napiVersion: squad/v1\n"),
        "squad.yaml:2: apiVersion is set twice"
    );
    assert_eq!(
        err("apiVersion: squad/v1\nkind: &a Squad\n"),
        "squad.yaml:2: an anchor (&name); write the value out; squad.yaml takes block maps, lists and one-line values"
    );
    assert_eq!(
        err("apiVersion: squad/v1\n\tkind: Squad\n"),
        "squad.yaml:2: a tab in the indentation; indent with spaces"
    );
    assert_eq!(
        parse("  apiVersion: squad/v1\n"),
        Err(ConfigError {
            file: "squad.yaml".into(),
            line: 1,
            msg: "kind: Squad is missing".into()
        })
    );
}

#[test]
fn a_bare_repos_key_is_an_empty_list_and_an_apostrophe_keeps_comments_out() {
    let cfg =
        parse("apiVersion: squad/v1\nkind: Squad\nspec:\n  repos:\n  cardsDir: don't # note\n")
            .unwrap();
    assert!(cfg.repos.is_empty());
    assert_eq!(cfg.cards_dir, "don't");
    let quoted =
        parse("apiVersion: squad/v1\nkind: Squad\nspec:\n  cardsDir: 'a # b' # c\n").unwrap();
    assert_eq!(quoted.cards_dir, "a # b");
}

#[test]
fn the_worker_command_and_its_resume_args() {
    let head = "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n";
    let cfg = parse(&format!(
        "{head}    command: [bin/drain, --root, \"{{root}}\", --card, \"{{card}}\", --name, \"{{key}}\"]\n    resume: [--again, \"{{session}}\"]\n"
    ))
    .unwrap();
    assert_eq!(
        cfg.worker_command,
        [
            "bin/drain",
            "--root",
            "{root}",
            "--card",
            "{card}",
            "--name",
            "{key}"
        ]
    );
    assert_eq!(cfg.worker_resume, ["--again", "{session}"]);
    let block = parse(&format!("{head}    command:\n    - w\n    - x\n")).unwrap();
    assert_eq!(block.worker_command, ["w", "x"]);
    assert_eq!(block.worker_resume, ["--resume", "{session}"]);
    assert_eq!(
        err(&format!("{head}    shell: sh\n")),
        "squad.yaml:5: unknown key spec.worker.shell"
    );
}

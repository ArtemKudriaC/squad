use squad_adapters::card_prompt::{fill, paths, prompt, read, REQUIRED};
use squad_adapters::yaml::node;
use squad_core::Engine;
use squad_fakes::{FixedClock, MemFiles};

const CONFIG: &str = "apiVersion: squad/v1
kind: Squad
metadata:
  name: app
spec:
  repos: [app, lib]
";

const FIELDS: [(&str, &str); 10] = [
    ("title", "Add a ping endpoint"),
    ("repo", "app"),
    ("tests", "`cargo test ping` green"),
    ("behaviour", "GET /ping answers pong"),
    ("untouched", "db/**, docs/old.md"),
    ("touches", "src/ping.rs, src/lib.rs , tests/ping.rs"),
    ("stop_if", "the router is gone"),
    ("wiki", "none: ping"),
    ("evidence", "default"),
    ("not_verified", "none"),
];

const BODY: &str = "Add a ping endpoint that answers pong.";

fn engine() -> Engine<MemFiles, FixedClock> {
    let e = Engine {
        store: MemFiles::new(),
        clock: FixedClock(1_764_806_400.0),
        yaml: node,
    };
    e.store.put("app/applied/squad.yaml", CONFIG);
    e
}

fn card(fields: &[(&str, &str)], body: &str) -> String {
    let meta: String = fields.iter().map(|(k, v)| format!("{k}: {v}\n")).collect();
    format!("---\n{meta}---\n{body}\n")
}

fn with(e: &Engine<MemFiles, FixedClock>, text: &str) {
    e.store.put("app/cards/c1.md", text);
}

#[test]
fn a_card_missing_a_required_field_is_refused_with_the_field_named() {
    for gone in REQUIRED {
        let e = engine();
        let kept: Vec<_> = FIELDS.iter().copied().filter(|(k, _)| *k != gone).collect();
        with(&e, &card(&kept, BODY));
        assert_eq!(
            read(&e, "app", "c1").unwrap_err(),
            format!("c1.md needs its definition of done first: {gone}")
        );
    }
}

#[test]
fn an_empty_field_counts_as_missing_and_every_gap_is_named() {
    let e = engine();
    let mut fields = FIELDS.to_vec();
    fields.retain(|(k, _)| *k != "wiki");
    fields.iter_mut().find(|(k, _)| *k == "tests").unwrap().1 = "";
    with(&e, &card(&fields, BODY));
    assert_eq!(
        read(&e, "app", "c1").unwrap_err(),
        "c1.md needs its definition of done first: tests, wiki"
    );
}

#[test]
fn a_card_with_no_front_matter_or_no_body_is_refused() {
    let e = engine();
    assert_eq!(
        read(&e, "app", "c1").unwrap_err(),
        "no card app/cards/c1.md"
    );
    with(&e, "just text\n");
    assert_eq!(
        read(&e, "app", "c1").unwrap_err(),
        "app/cards/c1.md: no front matter"
    );
    with(&e, &card(&FIELDS, "  \n"));
    assert_eq!(
        read(&e, "app", "c1").unwrap_err(),
        "app/cards/c1.md: needs a requirement (the card body)"
    );
}

#[test]
fn a_repo_outside_the_projects_repos_is_refused() {
    let e = engine();
    let mut fields = FIELDS.to_vec();
    fields[1].1 = "other";
    with(&e, &card(&fields, BODY));
    assert_eq!(
        read(&e, "app", "c1").unwrap_err(),
        "other is not in the project's repos: (app, lib)"
    );
    e.store.put(
        "app/applied/squad.yaml",
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\n",
    );
    fields[1].1 = "app";
    with(&e, &card(&fields, BODY));
    assert_eq!(
        read(&e, "app", "c1").unwrap_err(),
        "app is not in the project's repos: (none)"
    );
}

#[test]
fn a_routing_value_outside_its_list_is_refused() {
    let cases = [
        (
            "category",
            "chore",
            "category: \"chore\" is not one of bugfix, feature, refactor, test, docs, ops",
        ),
        (
            "effort",
            "huge",
            "effort: \"huge\" is not one of low, medium, high, xhigh, max",
        ),
        (
            "model",
            "gpt",
            "model: \"gpt\" is not an allowed alias (haiku, sonnet, opus) or claude-* id",
        ),
        (
            "model",
            "claude-",
            "model: \"claude-\" is not an allowed alias (haiku, sonnet, opus) or claude-* id",
        ),
        (
            "model_rule",
            "Rust Core",
            "model_rule: \"Rust Core\" is not a lowercase rule slug",
        ),
    ];
    for (k, v, why) in cases {
        let e = engine();
        let mut fields = FIELDS.to_vec();
        fields.push((k, v));
        with(&e, &card(&fields, BODY));
        assert_eq!(read(&e, "app", "c1").unwrap_err(), why, "{k}: {v}");
    }
    let e = engine();
    let mut fields = FIELDS.to_vec();
    fields.extend([
        ("category", "feature"),
        ("effort", "high"),
        ("model", "claude--opus-4[1m]"),
        ("model_rule", "rust-core"),
    ]);
    with(&e, &card(&fields, BODY));
    assert!(read(&e, "app", "c1").is_ok());
}

#[test]
fn touches_and_untouched_come_out_as_path_lists() {
    let e = engine();
    with(&e, &card(&FIELDS, BODY));
    let wc = read(&e, "app", "c1").unwrap();
    assert_eq!(wc.touches, ["src/ping.rs", "src/lib.rs", "tests/ping.rs"]);
    assert_eq!(wc.untouched, ["db/**", "docs/old.md"]);
    assert_eq!(wc.body, BODY);
    assert_eq!(paths(" , a ,,b/ "), ["a", "b/"]);
}

#[test]
fn with_no_templates_the_prompt_is_the_short_built_in_text_with_the_card_filled_in() {
    let e = engine();
    with(&e, &card(&FIELDS, BODY));
    let out = prompt(&e, "app", "c1", &read(&e, "app", "c1").unwrap());
    for want in [
        BODY,
        "Add a ping endpoint",
        "- What changes: GET /ping answers pong",
        "- These pass: `cargo test ping` green",
        "- Write only inside: src/ping.rs, src/lib.rs , tests/ping.rs.",
        "- Do not touch: db/**, docs/old.md.",
        "- Stop if: the router is gone. Then run `squad end app c1 block <what you found>`",
        "No one answers questions during this run",
        "- Never merge, deploy or push.",
        "- While you work, run only the tests of the code you touch",
    ] {
        assert!(out.contains(want), "missing {want:?} in:\n{out}");
    }
    assert!(
        !out.contains("written against"),
        "no base, no base line:\n{out}"
    );
    assert!(
        !out.contains("look to match"),
        "no refs, no refs line:\n{out}"
    );
    assert!(!out.contains('{'), "an unfilled field:\n{out}");
}

#[test]
fn the_prompt_comes_from_the_projects_template_files() {
    let e = engine();
    let mut fields = FIELDS.to_vec();
    fields.push(("base", "abc123"));
    with(&e, &card(&fields, BODY));
    e.store.put(
        "app/prompts/worker.md",
        "/task {repo}: {body}\n\nqueue-card: {key}\ncard-category: {category}\n\n{unattended}\n- {ship}\n- {quiet_builds}\n- Done: {done_condition}\n- Scope: {touches}\n- Stop: {stop_if}\n- Base: {base}\n- Keep {\"json\": 1} and {Upper} as written\n",
    );
    e.store.put(
        "app/prompts/unattended.md",
        "Nobody answers in {project}.\n",
    );
    e.store
        .put("app/prompts/ship.md", "Write ship-intent.json for {key}.\n");
    let out = prompt(&e, "app", "c1", &read(&e, "app", "c1").unwrap());
    assert_eq!(
        out,
        format!(
            "/task app: {BODY}\n\nqueue-card: c1\n\nNobody answers in app.\n- Write ship-intent.json for c1.\n\
             - While you work, run only the tests of the code you touch, and print only failures and the exit code.\n\
             - Done: GET /ping answers pong These pass: `cargo test ping` green. Evidence: default. Not verified: none.\n\
             - Scope: src/ping.rs, src/lib.rs , tests/ping.rs\n- Stop: the router is gone\n- Base: abc123\n\
             - Keep {{\"json\": 1}} and {{Upper}} as written"
        )
    );
}

#[test]
fn a_cards_own_done_condition_and_author_win() {
    let e = engine();
    let mut fields = FIELDS.to_vec();
    fields.extend([("done_condition", "ping works"), ("author", "lead")]);
    with(&e, &card(&fields, BODY));
    e.store
        .put("app/prompts/worker.md", "{author}: {done_condition}\n");
    assert_eq!(
        prompt(&e, "app", "c1", &read(&e, "app", "c1").unwrap()),
        "lead: ping works"
    );
}

#[test]
fn fill_drops_a_line_whose_field_is_empty_and_does_not_rescan_a_value() {
    let field = |n: &str| match n {
        "a" => Some("{b}".to_string()),
        "b" => Some("B".to_string()),
        "e" => Some("  ".to_string()),
        _ => None,
    };
    assert_eq!(
        fill("x {a}\ny {e}\nz {gone}\n{} {", &field),
        "x {b}\nz {gone}\n{} {"
    );
}

#[test]
fn a_template_typo_stays_visible_instead_of_dropping_its_line() {
    let e = engine();
    with(&e, &card(&FIELDS, BODY));
    e.store.put(
        "app/prompts/worker.md",
        "- Stop if: {stopif}\n- Ship: {ship}\n",
    );
    e.store
        .put("app/prompts/ship.md", "{unattended} then {ship}\n");
    assert_eq!(
        prompt(&e, "app", "c1", &read(&e, "app", "c1").unwrap()),
        "- Stop if: {stopif}\n- Ship: {unattended} then {ship}"
    );
}

#[test]
fn a_card_with_windows_line_ends_reads_as_plain_ones() {
    let e = engine();
    with(&e, &card(&FIELDS, BODY).replace('\n', "\r\n"));
    let wc = read(&e, "app", "c1").unwrap();
    assert_eq!(wc.body, BODY);
    assert_eq!(wc.untouched, ["db/**", "docs/old.md"]);
}

const TEST_FIRST: &str = "Before you change the code, write or pick one test that fails for the reason the card describes, run it and see it fail; then make the change and run that same test until it passes. Add no other new tests unless the card asks.";

fn rendered(config_tail: &str, extra: &[(&str, &str)]) -> String {
    let e = engine();
    e.store
        .put("app/applied/squad.yaml", format!("{CONFIG}{config_tail}"));
    let mut fields = FIELDS.to_vec();
    fields.extend_from_slice(extra);
    with(&e, &card(&fields, BODY));
    prompt(&e, "app", "c1", &read(&e, "app", "c1").unwrap())
}

#[test]
fn test_first_on_adds_the_line_once_after_the_quiet_builds_line() {
    let out = rendered("  agent:\n    testFirst: true\n", &[]);
    assert_eq!(out.matches(TEST_FIRST).count(), 1, "{out}");
    let lines: Vec<&str> = out.lines().collect();
    let q = lines
        .iter()
        .position(|l| l.contains("run only the tests"))
        .unwrap();
    assert_eq!(lines[q + 1], format!("- {TEST_FIRST}"), "{out}");
}

#[test]
fn test_first_off_or_absent_leaves_the_prompt_byte_identical() {
    let plain = rendered("", &[]);
    assert_eq!(rendered("  agent:\n    testFirst: false\n", &[]), plain);
    assert_eq!(rendered("  agent:\n    timeoutMinutes: 5\n", &[]), plain);
    assert!(!plain.contains("fails for the reason"), "{plain}");
}

#[test]
fn test_first_leaves_a_docs_or_ops_card_alone() {
    let on = "  agent:\n    testFirst: true\n";
    let plain = rendered("", &[]);
    for extra in [("category", "docs"), ("category", "ops"), ("kind", "docs")] {
        assert_eq!(rendered(on, &[extra]), rendered("", &[extra]), "{extra:?}");
    }
    assert!(rendered(on, &[("category", "bugfix")]).contains(TEST_FIRST));
    assert!(!plain.contains(TEST_FIRST));
}

#[test]
fn a_non_boolean_test_first_is_refused_with_its_line() {
    let text = format!("{CONFIG}  agent:\n    testFirst: maybe\n");
    let err = squad_core::config::parse(node, &text).unwrap_err();
    assert_eq!(err.line, 8, "{err}");
    assert!(
        err.to_string()
            .contains("spec.agent.testFirst is maybe, not true or false"),
        "{err}"
    );
}

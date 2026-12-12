use squad_adapters::denied::{answer, from_log, question, Answer};

fn one(tool: &str, input: &str) -> (String, String) {
    let log = format!(
        "{{\"permission_denials\":[{{\"tool_name\":\"{tool}\",\"tool_use_id\":\"x\",\"tool_input\":{input}}}]}}"
    );
    let found = from_log(&log, "app");
    assert_eq!(found.len(), 1, "{found:?}");
    (found[0].rule.clone(), found[0].line.clone())
}

fn bash(cmd: &str) -> (String, String) {
    one("Bash", &format!("{{\"command\":\"{cmd}\"}}"))
}

#[test]
fn bash_takes_the_first_word_or_two_for_a_runner() {
    let rule = |r: &str, l: &str| (r.to_string(), l.to_string());
    assert_eq!(bash("ls -la src"), rule("Bash(ls:*)", "Run ls in app"));
    assert_eq!(
        bash("npm run build"),
        rule("Bash(npm run:*)", "Run npm run in app")
    );
    assert_eq!(
        bash("git status --short"),
        rule("Bash(git status:*)", "Run git status in app")
    );
    assert_eq!(
        bash("cargo test -p x"),
        rule("Bash(cargo test:*)", "Run cargo test in app")
    );
    assert_eq!(
        bash("python -m pytest -q"),
        rule("Bash(python -m pytest:*)", "Run python -m pytest in app")
    );
    assert_eq!(
        bash("../../x/.venv/bin/python -m pytest tests"),
        rule(
            "Bash(../../x/.venv/bin/python -m pytest:*)",
            "Run ../../x/.venv/bin/python -m pytest in app"
        )
    );
    assert_eq!(bash("make"), rule("Bash(make:*)", "Run make in app"));
}

#[test]
fn web_and_path_tools_and_the_rest() {
    let rule = |r: &str, l: &str| (r.to_string(), l.to_string());
    assert_eq!(
        one(
            "WebFetch",
            "{\"url\":\"https://user@docs.example.com:8443/a?b=1\"}"
        ),
        rule(
            "WebFetch(domain:docs.example.com)",
            "Open pages on docs.example.com"
        )
    );
    assert_eq!(
        one("WebSearch", "{\"query\":\"q\"}"),
        rule("WebSearch", "Search the web")
    );
    assert_eq!(
        one("Edit", "{\"file_path\":\"src/a.rs\"}"),
        rule("Edit(src/a.rs)", "Edit src/a.rs")
    );
    assert_eq!(
        one("Write", "{\"file_path\":\"out.txt\"}"),
        rule("Write(out.txt)", "Write out.txt")
    );
    assert_eq!(one("Task", "{}"), rule("Task", "Use Task"));
}

#[test]
fn only_the_last_json_line_counts_and_a_clean_log_has_none() {
    assert!(from_log("{\"type\":\"result\",\"permission_denials\":[]}", "app").is_empty());
    assert!(from_log("not json", "app").is_empty());
    let long: Vec<String> = (0..80).map(|i| format!("Run tool{i} in app")).collect();
    assert_eq!(question(&long).chars().count(), 300);
}

#[test]
fn answers_map_to_three_cases() {
    assert_eq!(answer("Allow once"), Answer::Once);
    assert_eq!(answer(" always for this project "), Answer::Always);
    assert_eq!(answer("No"), Answer::No(None));
    assert_eq!(answer("later"), Answer::No(Some("later".into())));
}

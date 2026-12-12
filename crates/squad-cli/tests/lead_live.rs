use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SID: &str = "5e55e55e-0000-4000-8000-0000000000bb";
const TOKEN: &str = concat!("sk", "-abcdefghijklmnopqrstuvwxyz0123");

fn world(name: &str, lines: &[String]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("squad-live-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let p = root.join(".claude/squad/p");
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("SQUAD.md"), "# squad: p\n\nrepos: p\n").unwrap();
    if !lines.is_empty() {
        fs::write(p.join("lead.id"), format!("{SID}\n")).unwrap();
        let t = root.join(".claude/projects/x");
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join(format!("{SID}.jsonl")), lines.join("\n") + "\n").unwrap();
    }
    root
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env_clear()
        .env("HOME", root)
        .env("SQUAD_ROOT", root)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap()
}

fn live(root: &Path) -> Value {
    let o = squad(root, &["lead-live", "p", "--json"]);
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    let out = String::from_utf8(o.stdout).unwrap();
    assert_eq!(out.matches('\n').count(), 1);
    parse(&out).unwrap()
}

fn user(uuid: &str, ts: &str, text: &str) -> String {
    format!("{{\"type\":\"user\",\"uuid\":\"{uuid}\",\"timestamp\":\"{ts}\",\"message\":{{\"role\":\"user\",\"content\":\"{text}\"}}}}")
}

fn tool(ts: &str, name: &str, input: &str) -> String {
    format!("{{\"type\":\"assistant\",\"uuid\":\"a{ts}\",\"timestamp\":\"{ts}\",\"message\":{{\"role\":\"assistant\",\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"text\",\"text\":\"Looking.\"}},{{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"{name}\",\"input\":{input}}}]}}}}")
}

fn result(ts: &str) -> String {
    format!("{{\"type\":\"user\",\"uuid\":\"r{ts}\",\"timestamp\":\"{ts}\",\"message\":{{\"role\":\"user\",\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"ok\"}}]}}}}")
}

fn answer(ts: &str, text: &str) -> String {
    format!("{{\"type\":\"assistant\",\"uuid\":\"z{ts}\",\"timestamp\":\"{ts}\",\"message\":{{\"role\":\"assistant\",\"stop_reason\":\"end_turn\",\"content\":[{{\"type\":\"text\",\"text\":\"{text}\"}}]}}}}")
}

fn steps(v: &Value) -> Vec<String> {
    match v.get("steps") {
        Some(Value::Arr(a)) => a
            .iter()
            .map(|s| s.get("text").unwrap().as_str().unwrap().to_string())
            .collect(),
        other => panic!("{other:?}"),
    }
}

fn done(v: &Value) -> bool {
    v.get("done") == Some(&Value::Bool(true))
}

#[test]
fn mid_turn_shows_the_steps_and_is_not_done() {
    let root = world(
        "mid",
        &[
            user("u0", "2026-12-12T09:00:00Z", "old question"),
            answer("2026-12-12T09:00:05Z", "old answer"),
            user("u1", "2026-12-12T10:00:00Z", "what is failing"),
            tool(
                "2026-12-12T10:00:02Z",
                "Bash",
                "{\"command\":\"cargo test --workspace\"}",
            ),
            result("2026-12-12T10:00:09Z"),
            tool(
                "2026-12-12T10:00:10Z",
                "Read",
                "{\"file_path\":\"/a/b/main.rs\"}",
            ),
        ],
    );
    let v = live(&root);
    assert_eq!(v.get("project").unwrap().as_str(), Some("p"));
    assert_eq!(v.get("session").unwrap().as_str(), Some(SID));
    assert_eq!(v.get("turn").unwrap().as_str(), Some("u1"));
    assert_eq!(
        v.get("started").unwrap().as_str(),
        Some("2026-12-12T10:00:00Z")
    );
    assert_eq!(
        steps(&v),
        ["Running cargo test --workspace", "Reading main.rs"]
    );
    assert_eq!(
        v.get("text").unwrap().as_str(),
        Some("Looking.\n\nLooking.")
    );
    assert!(!done(&v));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_finished_turn_has_its_text_and_is_done() {
    let root = world(
        "end",
        &[
            user("u1", "2026-12-12T10:00:00Z", "go"),
            tool(
                "2026-12-12T10:00:02Z",
                "Bash",
                "{\"command\":\"bin/squad post p t1 hi\"}",
            ),
            result("2026-12-12T10:00:03Z"),
            answer("2026-12-12T10:00:04Z", "All done."),
        ],
    );
    let v = live(&root);
    assert_eq!(steps(&v), ["Posting the reply"]);
    assert_eq!(
        v.get("text").unwrap().as_str(),
        Some("Looking.\n\nAll done.")
    );
    assert!(done(&v));
    let text = squad(&root, &["lead-live", "p"]);
    assert_eq!(
        String::from_utf8_lossy(&text.stdout),
        "Posting the reply\nLooking.\n\nAll done.\n"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn step_lines_are_short_and_plain() {
    let long = "x".repeat(200);
    let root = world(
        "kinds",
        &[
            user("u1", "2026-12-12T10:00:00Z", "go"),
            tool(
                "2026-12-12T10:00:01Z",
                "Bash",
                &format!("{{\"command\":\"{long}\"}}"),
            ),
            tool(
                "2026-12-12T10:00:02Z",
                "Edit",
                "{\"file_path\":\"/r/src/lib.rs\"}",
            ),
            tool("2026-12-12T10:00:03Z", "Grep", "{\"pattern\":\"fn main\"}"),
            tool("2026-12-12T10:00:04Z", "WebSearch", "{\"query\":\"q\"}"),
            tool(
                "2026-12-12T10:00:05Z",
                "WebFetch",
                "{\"url\":\"https://example.org/a/b\"}",
            ),
            tool("2026-12-12T10:00:06Z", "Agent", "{}"),
            tool("2026-12-12T10:00:07Z", "Monitor", "{}"),
            tool(
                "2026-12-12T10:00:08Z",
                "Bash",
                "{\"command\":\"bin/squad ask p q\"}",
            ),
        ],
    );
    let want = format!("Running {}", "x".repeat(80));
    assert_eq!(
        steps(&live(&root)),
        [
            want.as_str(),
            "Editing lib.rs",
            "Searching fn main",
            "Searching the web",
            "Opening example.org",
            "Asking a helper",
            "Using Monitor",
            "Asking the owner",
        ]
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn secrets_are_scrubbed_in_steps_and_text() {
    let root = world(
        "secret",
        &[
            user("u1", "2026-12-12T10:00:00Z", "go"),
            tool(
                "2026-12-12T10:00:02Z",
                "Bash",
                &format!("{{\"command\":\"curl -H {TOKEN} x\"}}"),
            ),
            answer("2026-12-12T10:00:04Z", &format!("the key is {TOKEN} ok")),
        ],
    );
    let v = live(&root);
    let all = format!("{v:?}");
    assert!(!all.contains(TOKEN), "{all}");
    assert!(all.contains("[secret removed]"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn no_lead_gives_the_empty_shape() {
    let root = world("none", &[]);
    let o = squad(&root, &["lead-live", "p", "--json"]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        "{\"project\": \"p\", \"session\": null, \"turn\": null, \"started\": null, \"steps\": [], \"text\": \"\", \"done\": true}\n"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn bad_arguments_exit_2_and_an_unknown_project_exits_1() {
    let root = world("args", &[]);
    for args in [
        vec!["lead-live"],
        vec!["lead-live", "p", "--x"],
        vec!["lead-live", "p", "--json", "q"],
    ] {
        let o = squad(&root, &args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&o.stderr),
            "usage: squad lead-live <project> [--json]\n"
        );
    }
    let o = squad(&root, &["lead-live", "nope", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).starts_with("squad: no project nope"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn only_the_tail_of_a_big_transcript_is_read() {
    let mut lines = vec![user("old", "2026-12-12T08:00:00Z", "first")];
    let pad = "p".repeat(1000);
    for i in 0..1200 {
        lines.push(answer(&format!("2026-12-12T08:{:02}:00Z", i % 60), &pad));
    }
    lines.push(user("u9", "2026-12-12T11:00:00Z", "now"));
    lines.push(tool(
        "2026-12-12T11:00:01Z",
        "Read",
        "{\"file_path\":\"/x/y.md\"}",
    ));
    let root = world("big", &lines);
    let size = fs::metadata(root.join(format!(".claude/projects/x/{SID}.jsonl")))
        .unwrap()
        .len();
    assert!(size > 1_000_000);
    let v = live(&root);
    assert_eq!(v.get("turn").unwrap().as_str(), Some("u9"));
    assert_eq!(steps(&v), ["Reading y.md"]);
    assert!(!done(&v));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn steps_keep_the_last_50_and_text_the_last_8000_characters() {
    let mut lines = vec![user("u1", "2026-12-12T10:00:00Z", "go")];
    for i in 0..60 {
        lines.push(tool(
            &format!("2026-12-12T10:00:{i:02}Z"),
            "Read",
            &format!("{{\"file_path\":\"/x/f{i}.md\"}}"),
        ));
    }
    lines.push(answer("2026-12-12T10:01:30Z", &"w".repeat(9000)));
    let root = world("caps", &lines);
    let v = live(&root);
    let s = steps(&v);
    assert_eq!(s.len(), 50);
    assert_eq!(s[0], "Reading f10.md");
    let text = v.get("text").unwrap().as_str().unwrap();
    assert_eq!(text.chars().count(), 8000);
    assert!(text.ends_with('w'));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_remote_allow_list_forwards_it_and_the_catalog_lists_it() {
    assert!(squad_adapters::remote::ALLOWED
        .iter()
        .any(|e| e.words == ["lead-live"] && e.paths.is_empty()));
    let root = world("cat", &[]);
    let o = squad(&root, &["commands", "--json"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("\"lead-live\""));
    let _ = fs::remove_dir_all(&root);
}

use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PLANTED: &str = "planted-value-9f3c1e7a";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-sources-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p/drafts")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("APP_JIRA_TOKEN", PLANTED)
        .env("APP_GH", "")
        .env_remove("APP_JIRA_USER")
        .env_remove("SQUAD_MACHINE")
        .output()
        .unwrap()
}

fn state(root: &Path) -> PathBuf {
    root.join(".claude/squad/p")
}

const SPEC: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  repos: [app-api]\n  secrets:\n    JIRA_USER: [env:APP_JIRA_USER, keychain:squad-test-absent-user]\n    JIRA_TOKEN: [keychain:squad-test-absent-token, env:APP_JIRA_TOKEN]\n    GH_TOKEN: env:APP_GH\n  sources:\n  - name: jira-app\n    kind: jira\n    site: https://jira.example\n    auth:\n      user: JIRA_USER\n      token: JIRA_TOKEN\n    query: project = APP\n  - name: gh\n    kind: github-issues\n    repos: [app-api]\n    auth:\n      token: GH_TOKEN\n";

const STATE: &str = r#"{"version": 1, "sources": [
  {"name": "jira-app", "ok": true, "last_pass": "2026-12-10T09:15:02Z", "next_pass": "2026-12-10T09:30:02Z",
   "new_drafts": 2, "error": null, "failed_passes": 0},
  {"name": "gh", "ok": false, "last_pass": "2026-12-10T09:00:00Z", "next_pass": "2026-12-10T09:30:00Z",
   "new_drafts": 0, "error": "401 from the tracker", "failed_passes": 1}]}"#;

fn draft(root: &Path, source: &str, id: &str, status: &str) {
    let body = format!(
        r#"{{"source": "{source}", "source_id": "{id}", "kind": "jira", "title": "t {id}", "url": "https://jira.example/browse/{id}", "repo": "app-api", "status": "{status}"}}"#
    );
    fs::write(state(root).join(format!("drafts/{source}-{id}.json")), body).unwrap();
}

fn world(name: &str) -> PathBuf {
    let root = tmp(name);
    fs::write(state(&root).join("squad.yaml"), SPEC).unwrap();
    let o = squad(&root, &["apply", "p"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    fs::write(state(&root).join("sources.json"), STATE).unwrap();
    draft(&root, "jira-app", "APP-1", "open");
    draft(&root, "jira-app", "APP-2", "open");
    draft(&root, "jira-app", "APP-3", "rejected");
    draft(&root, "jira-app", "APP-4", "approved");
    draft(&root, "gh", "7", "open");
    root
}

fn sources(root: &Path) -> (Value, String) {
    let o = squad(root, &["sources", "p", "--json"]);
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    assert_eq!(err, "");
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    (parse(&text).unwrap(), text)
}

#[test]
fn sources_json_lists_each_source_with_its_pass_drafts_and_secret_names() {
    let root = world("full");
    let (got, _) = sources(&root);
    let want = r#"{"version": 1, "project": "p", "sources": [
      {"name": "cards", "kind": "cards", "ok": null, "last_pass": null, "next_pass": null,
       "new_drafts": 0, "open_drafts": 0, "secrets": [], "error": null},
      {"name": "jira-app", "kind": "jira", "ok": true, "last_pass": "2026-12-10T09:15:02Z",
       "next_pass": "2026-12-10T09:30:02Z", "new_drafts": 2, "open_drafts": 2,
       "secrets": [{"name": "JIRA_USER", "resolved": false, "via": null},
                   {"name": "JIRA_TOKEN", "resolved": true, "via": "env"}], "error": null},
      {"name": "gh", "kind": "github-issues", "ok": false, "last_pass": "2026-12-10T09:00:00Z",
       "next_pass": "2026-12-10T09:30:00Z", "new_drafts": 0, "open_drafts": 1,
       "secrets": [{"name": "GH_TOKEN", "resolved": false, "via": null}], "error": "401 from the tracker"}]}"#;
    assert_eq!(got, parse(want).unwrap());
}

#[test]
fn sources_json_never_prints_a_secret_value_or_its_reference() {
    let root = world("secret");
    let (_, text) = sources(&root);
    for needle in [PLANTED, "env:", "keychain:", "APP_JIRA_TOKEN"] {
        assert!(!text.contains(needle), "{needle} in {text}");
    }
}

#[test]
fn sources_json_with_no_pass_yet_shows_the_sources_with_empty_state() {
    let root = world("no-pass");
    fs::remove_file(state(&root).join("sources.json")).unwrap();
    fs::remove_dir_all(state(&root).join("drafts")).unwrap();
    let (got, _) = sources(&root);
    let Some(Value::Arr(list)) = got.get("sources") else {
        panic!("{got:?}")
    };
    assert_eq!(list.len(), 3);
    for s in list {
        assert_eq!(s.get("ok"), Some(&Value::Null), "{s:?}");
        assert_eq!(s.get("open_drafts").and_then(Value::as_f64), Some(0.0));
    }
}

#[test]
fn sources_json_of_a_project_with_no_applied_file_has_only_cards() {
    let root = tmp("bare");
    let (got, _) = sources(&root);
    let Some(Value::Arr(list)) = got.get("sources") else {
        panic!("{got:?}")
    };
    let names: Vec<&str> = list
        .iter()
        .map(|s| s.get("name").and_then(Value::as_str).unwrap())
        .collect();
    assert_eq!(names, ["cards"]);
}

#[test]
fn sources_takes_a_project_and_json() {
    let root = tmp("usage");
    for args in [
        &["sources"][..],
        &["sources", "p"],
        &["sources", "../x", "--json"],
    ] {
        let o = squad(&root, args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&o.stderr),
            "usage: squad sources <project> --json\n"
        );
    }
}

#[test]
fn sources_and_show_are_on_the_help_usage_line() {
    let o = squad(&tmp("help"), &["--help"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("squad show <project> --json"), "{err}");
    assert!(err.contains("squad sources <project> --json"), "{err}");
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

const TOKEN: &str = "planted-token-9d41e2a0";
const USER: &str = "bot@example.com";

const STUB_CURL_ANSWERS_FROM_METHOD_AND_PATH_FILES_ELSE_404: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> "$CAP/argv"
echo "--" >> "$CAP/argv"
cat >> "$CAP/stdin"
url=""; method=GET; prev=""
for a in "$@"; do
  case "$a" in https://*) url=$a;; esac
  [ "$prev" = "-X" ] && method=$a
  prev=$a
done
f="$STUB/$method-$(echo "$url" | sed 's#https://[^/]*/##; s#[/?=]#_#g')"
if [ -f "$f.json" ]; then cat "$f.json"; printf '\n%s' "$(cat "$f.code" 2>/dev/null || echo 200)"
else printf '%s\n404' '{"errorMessages": ["Issue does not exist"]}'; fi
"#;

const SPEC: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app-web]\n  secrets:\n    GH_TOKEN: [keychain:squad-test-absent-gh, env:APP_GH_TOKEN]\n    JIRA_USER: [keychain:squad-test-absent-jira-user, env:APP_JIRA_USER]\n    JIRA_TOKEN: [keychain:squad-test-absent-jira, env:APP_JIRA_TOKEN]\n  sources:\n  - name: board\n    kind: jira\n    site: https://tracker.example/\n    auth:\n      user: JIRA_USER\n      token: JIRA_TOKEN\n    query: project = APP\n    repo:\n      default: app-web\n    statuses:\n      inProgress: In Progress\n  - name: plain\n    kind: jira\n    site: https://tracker.example\n    auth:\n      user: JIRA_USER\n      token: JIRA_TOKEN\n    query: project = OPS\n    repo:\n      default: app-web\n  - name: web\n    kind: github-issues\n    repos: [app-web]\n    auth:\n      token: GH_TOKEN\n";

const TRANSITIONS: &str = r#"{"expand": "transitions", "transitions": [
  {"id": "11", "name": "Start work", "to": {"self": "https://tracker.example/rest/api/3/status/3", "name": "In Progress", "id": "3"}, "hasScreen": false},
  {"id": "31", "name": "Close", "to": {"self": "https://tracker.example/rest/api/3/status/5", "name": "Done", "id": "5"}, "hasScreen": false}]}"#;

fn note_with_a_fake_key_built_at_run_time() -> String {
    let fake_key = format!("{}{}", "AKIA", "ABCDEFGHIJKLMNOP");
    format!("Which browser?\n\nAttach a log. {fake_key}\n")
}

struct World {
    base: PathBuf,
    root: PathBuf,
    cap: PathBuf,
    stub: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let base =
            std::env::temp_dir().join(format!("squad-tracker-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (root, cap, stub) = (base.join("home"), base.join("cap"), base.join("stub"));
        let state = root.join(".claude/squad/app");
        for d in [&state.join("drafts"), &cap, &stub.join("bin")] {
            fs::create_dir_all(d).unwrap();
        }
        let curl = stub.join("bin/curl");
        fs::write(&curl, STUB_CURL_ANSWERS_FROM_METHOD_AND_PATH_FILES_ELSE_404).unwrap();
        fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
        let web = base.join("app-web");
        fs::create_dir_all(&web).unwrap();
        for args in [
            &["init", "-q"][..],
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/app-web.git",
            ],
        ] {
            assert!(Command::new("git")
                .args(args)
                .current_dir(&web)
                .status()
                .unwrap()
                .success());
        }
        fs::write(state.join("squad.yaml"), SPEC).unwrap();
        fs::write(
            base.join("note.txt"),
            note_with_a_fake_key_built_at_run_time(),
        )
        .unwrap();
        let w = World {
            base,
            root,
            cap,
            stub,
        };
        let (code, _, err) = w.squad(&["apply", "app"]);
        assert_eq!(code, Some(0), "{err}");
        for (source, id, kind) in [
            ("board", "APP-1", "jira"),
            ("board", "APP-2", "jira"),
            ("board", "APP-3", "jira"),
            ("board", "APP-9", "jira"),
            ("plain", "OPS-4", "jira"),
            ("web", "app-web-7", "github-issues"),
        ] {
            let draft = format!(
                r#"{{"source": "{source}", "source_id": "{id}", "kind": "{kind}", "title": "Ticket {id}", "url": "https://tracker.example/browse/{id}", "repo": "app-web", "status": "open", "text": "Steps."}}"#
            );
            let file = state.join(format!("drafts/{source}-{id}.json"));
            fs::write(file, draft + "\n").unwrap();
        }
        w
    }

    fn answer(&self, file: &str, body: &str, code: &str) {
        fs::write(self.stub.join(format!("{file}.json")), body).unwrap();
        fs::write(self.stub.join(format!("{file}.code")), code).unwrap();
    }

    fn note(&self) -> String {
        self.base.join("note.txt").display().to_string()
    }

    fn squad(&self, args: &[&str]) -> (Option<i32>, String, String) {
        let path = format!(
            "{}:{}",
            self.stub.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(args)
            .env("SQUAD_ROOT", &self.root)
            .env("HOME", &self.root)
            .env("PATH", path)
            .env("CAP", &self.cap)
            .env("STUB", &self.stub)
            .env("APP_GH_TOKEN", TOKEN)
            .env("APP_JIRA_USER", USER)
            .env("APP_JIRA_TOKEN", TOKEN)
            .env_remove("SQUAD_MACHINE")
            .output()
            .unwrap();
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        );
        for secret in [TOKEN, USER] {
            assert!(!out.contains(secret) && !err.contains(secret), "{out}{err}");
        }
        (o.status.code(), out, err)
    }

    fn comment(&self, draft: &str, extra: &[&str]) -> (Option<i32>, String, String) {
        self.squad(&[&["tracker", "comment", "app", draft], extra].concat())
    }

    fn argv(&self) -> String {
        fs::read_to_string(self.cap.join("argv")).unwrap_or_default()
    }

    fn stdin(&self) -> String {
        fs::read_to_string(self.cap.join("stdin")).unwrap_or_default()
    }

    fn calls(&self) -> Vec<String> {
        self.argv()
            .split("--\n")
            .filter(|c| !c.is_empty())
            .map(|c| {
                let method = c.split("-X\n").nth(1).and_then(|m| m.lines().next());
                let url = c.lines().find(|l| l.starts_with("https://")).unwrap_or("");
                format!("{} {url}", method.unwrap_or("GET"))
            })
            .collect()
    }

    fn body(&self) -> String {
        self.argv()
            .split("--data-binary\n")
            .nth(1)
            .and_then(|b| b.split("\n-").next())
            .unwrap_or("")
            .to_string()
    }

    fn assert_credentials_only_on_stdin(&self) {
        let argv = self.argv();
        assert!(!argv.contains(TOKEN) && !argv.contains(USER), "{argv}");
        assert!(argv.contains("-K\n-\n"), "{argv}");
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn a_jira_comment_posts_the_files_text_with_the_credentials_on_stdin() {
    let w = World::new("jira-comment");
    w.answer(
        "POST-rest_api_3_issue_APP-1_comment",
        r#"{"id": "10001"}"#,
        "201",
    );
    let (code, out, err) = w.comment("board-APP-1", &["--text-file", &w.note()]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(out, "commented on APP-1\n");
    assert_eq!(
        w.calls(),
        ["POST https://tracker.example/rest/api/3/issue/APP-1/comment"]
    );
    let body = w.body();
    for want in [
        r#"{"type": "text", "text": "Which browser?"}"#,
        r#"{"type": "text", "text": "Attach a log. [secret removed]"}"#,
        r#""type": "doc""#,
    ] {
        assert!(body.contains(want), "{want} not in {body}");
    }
    assert!(!w.argv().contains("AKIA"), "{}", w.argv());
    w.assert_credentials_only_on_stdin();
    assert_eq!(w.stdin(), format!("user = \"{USER}:{TOKEN}\"\n"));
}

#[test]
fn a_github_comment_posts_to_the_issue_of_the_sources_repo() {
    let w = World::new("gh-comment");
    w.answer(
        "POST-repos_acme_app-web_issues_7_comments",
        r#"{"id": 1, "html_url": "https://github.com/acme/app-web/issues/7#issuecomment-1"}"#,
        "201",
    );
    let (code, out, err) = w.comment("web-app-web-7", &["--text-file", &w.note()]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(out, "commented on acme/app-web#7\n");
    assert_eq!(
        w.calls(),
        ["POST https://api.github.com/repos/acme/app-web/issues/7/comments"]
    );
    assert_eq!(
        w.body(),
        r#"{"body": "Which browser?\n\nAttach a log. [secret removed]"}"#
    );
    w.assert_credentials_only_on_stdin();
    assert_eq!(
        w.stdin(),
        format!("header = \"Authorization: Bearer {TOKEN}\"\n")
    );
}

#[test]
fn status_in_progress_takes_the_transition_whose_target_has_the_sources_name() {
    let w = World::new("jira-move");
    w.answer("GET-rest_api_3_issue_APP-1_transitions", TRANSITIONS, "200");
    w.answer("POST-rest_api_3_issue_APP-1_transitions", "", "204");
    let (code, out, err) = w.comment("board-APP-1", &["--status", "in-progress"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(out, "moved APP-1 to In Progress\n");
    assert_eq!(
        w.calls(),
        [
            "GET https://tracker.example/rest/api/3/issue/APP-1/transitions",
            "POST https://tracker.example/rest/api/3/issue/APP-1/transitions",
        ]
    );
    assert_eq!(w.body(), r#"{"transition": {"id": "11"}}"#);
    w.assert_credentials_only_on_stdin();
}

#[test]
fn a_comment_and_a_move_in_one_call_comment_first() {
    let w = World::new("jira-both");
    w.answer("POST-rest_api_3_issue_APP-1_comment", "{}", "201");
    w.answer("GET-rest_api_3_issue_APP-1_transitions", TRANSITIONS, "200");
    w.answer("POST-rest_api_3_issue_APP-1_transitions", "", "204");
    let note = w.note();
    let args = ["--text-file", &note, "--status", "in-progress"];
    let (code, out, err) = w.comment("board-APP-1", &args);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(out, "commented on APP-1\nmoved APP-1 to In Progress\n");
    assert_eq!(w.calls().len(), 3);
}

#[test]
fn no_transition_to_the_status_fails_and_names_what_the_ticket_offers() {
    let w = World::new("jira-none");
    w.answer(
        "GET-rest_api_3_issue_APP-2_transitions",
        r#"{"transitions": [{"id": "31", "name": "Close", "to": {"name": "Done", "id": "5"}}]}"#,
        "200",
    );
    w.answer(
        "GET-rest_api_3_issue_APP-2_fields_status",
        r#"{"key": "APP-2", "fields": {"status": {"name": "To Do", "id": "1"}}}"#,
        "200",
    );
    let (code, out, err) = w.comment("board-APP-2", &["--status", "in-progress"]);
    assert_eq!(code, Some(1), "{out}{err}");
    let want = "no transition of APP-2 leads to status \"In Progress\" (it offers: Done)";
    assert!(err.contains(want), "{out}{err}");
    let calls = w.calls();
    assert!(calls.iter().all(|c| c.starts_with("GET ")), "{calls:?}");
}

#[test]
fn a_ticket_already_in_the_status_is_left_as_it_is() {
    let w = World::new("jira-already");
    w.answer(
        "GET-rest_api_3_issue_APP-3_transitions",
        r#"{"transitions": []}"#,
        "200",
    );
    w.answer(
        "GET-rest_api_3_issue_APP-3_fields_status",
        r#"{"fields": {"status": {"name": "in progress"}}}"#,
        "200",
    );
    let (code, out, err) = w.comment("board-APP-3", &["--status", "in-progress"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(out, "APP-3 is already in in progress\n");
}

#[test]
fn a_jira_source_with_no_in_progress_status_has_nothing_to_move() {
    let w = World::new("jira-plain");
    let (code, out, err) = w.comment("plain-OPS-4", &["--status", "in-progress"]);
    assert_eq!(code, Some(0), "{out}{err}");
    assert_eq!(out, "plain: no statuses.inProgress set; nothing to move\n");
    assert!(w.calls().is_empty());
}

#[test]
fn status_on_a_github_draft_is_refused_and_nothing_is_sent() {
    let w = World::new("gh-status");
    let (code, out, err) = w.comment("web-app-web-7", &["--status", "in-progress"]);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(err.contains("--status moves only a jira ticket"), "{err}");
    assert!(w.calls().is_empty());
}

#[test]
fn a_refusal_that_echoes_the_credentials_prints_neither() {
    let w = World::new("jira-401");
    w.answer(
        "POST-rest_api_3_issue_APP-9_comment",
        &format!(r#"{{"errorMessages": ["bad credentials for {USER}:{TOKEN}"]}}"#),
        "401",
    );
    let (code, out, err) = w.comment("board-APP-9", &["--text-file", &w.note()]);
    assert_eq!(code, Some(1), "{out}{err}");
    assert!(err.contains("HTTP 401"), "{err}");
}

#[test]
fn a_missing_draft_or_bad_arguments_exit_2_with_the_usage() {
    let w = World::new("usage");
    let note = w.note();
    for args in [
        &["board-APP-404", "--text-file", &note][..],
        &["board-APP-1"],
        &["board-APP-1", "--status", "done"],
        &["../board-APP-1", "--text-file", &note],
    ] {
        let (code, out, err) = w.comment(args[0], &args[1..]);
        assert_eq!(code, Some(2), "{args:?}: {out}{err}");
        let usage = "usage: squad tracker comment <project> <draft-id>";
        assert!(err.contains(usage), "{args:?}: {err}");
    }
    let (code, _, err) = w.squad(&["tracker", "comment", "app"]);
    assert_eq!(code, Some(2), "{err}");
    let (code, _, err) = w.comment("board-APP-1", &["--text-file", "/nonexistent/note.txt"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(w.calls().is_empty());
}

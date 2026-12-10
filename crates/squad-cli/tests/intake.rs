use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TOKEN: &str = "planted-token-5be1c0d7";

const STUB_CURL_ANSWERS_FROM_STUB_DIR_BY_REPO_AND_ASSIGNEE: &str = r#"#!/bin/sh
printf '%s\n' "$@" >> "$CAP/argv"
echo "--" >> "$CAP/argv"
cat >> "$CAP/stdin"
url=""; who=all
for a in "$@"; do
  case "$a" in https://*) url=$a;; assignee=*) who=${a#assignee=};; esac
done
f="$STUB/$(echo "$url" | sed 's#.*/repos/##; s#/issues.*##; s#/#-#')-$who"
if [ -f "$f.json" ]; then cat "$f.json"; else echo '[]'; fi
printf '\n%s' "$(cat "$f.code" 2>/dev/null || echo 200)"
"#;

fn issue(n: u32, title: &str, who: &[&str], pr: bool) -> String {
    let users: Vec<String> = who
        .iter()
        .map(|w| format!(r#"{{"login": "{w}", "id": 1, "type": "User"}}"#))
        .collect();
    let first = users.first().cloned().unwrap_or_else(|| "null".into());
    let pr = match pr {
        true => format!(r#""pull_request": {{"url": "https://forge.example/acme/pulls/{n}"}}, "#),
        false => String::new(),
    };
    format!(
        r#"{{"url": "https://forge.example/api/repos/acme/x/issues/{n}", "html_url": "https://forge.example/acme/x/issues/{n}", "number": {n}, "state": "open", "title": "{title}", "body": "Steps for {n}.\r\nSecond line.", {pr}"assignee": {first}, "assignees": [{}], "labels": [{{"name": "ai-squad"}}]}}"#,
        users.join(", ")
    )
}

fn page(items: &[String]) -> String {
    format!("[{}]", items.join(",\n"))
}

const SPEC: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app-web, app-api, app-old]\n  secrets:\n    GH_TOKEN: [keychain:squad-test-absent-gh, env:APP_GH_TOKEN]\n  sources:\n  - name: web\n    kind: github-issues\n    repos: [app-web]\n    labels: [ai-squad]\n    assignee: [dev-one, dev-two]\n    auth:\n      token: GH_TOKEN\n  - name: lead\n    kind: github-issues\n    repos: [app-api]\n    assignee: [dev-one]\n    auth:\n      token: GH_TOKEN\n    into: lead\n  - name: broken\n    kind: github-issues\n    repos: [app-old]\n    auth:\n      token: GH_TOKEN\n";

struct World {
    base: PathBuf,
    root: PathBuf,
    cap: PathBuf,
}

impl World {
    fn new(name: &str) -> World {
        let base = std::env::temp_dir().join(format!("squad-intake-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (root, cap, stub) = (base.join("home"), base.join("cap"), base.join("stub"));
        for d in [&root.join(".claude/squad/app"), &cap, &stub.join("bin")] {
            fs::create_dir_all(d).unwrap();
        }
        let curl = stub.join("bin/curl");
        fs::write(&curl, STUB_CURL_ANSWERS_FROM_STUB_DIR_BY_REPO_AND_ASSIGNEE).unwrap();
        fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).unwrap();
        for repo in ["app-web", "app-api", "app-old"] {
            let dir = base.join(repo);
            fs::create_dir_all(&dir).unwrap();
            let url = format!("https://github.com/acme/{repo}.git");
            for args in [vec!["init", "-q"], vec!["remote", "add", "origin", &url]] {
                let ok = Command::new("git")
                    .args(&args)
                    .current_dir(&dir)
                    .status()
                    .unwrap();
                assert!(ok.success());
            }
        }
        let answer = |f: &str, body: &str| fs::write(stub.join(f), body).unwrap();
        answer(
            "acme-app-web-dev-one.json",
            &page(&[
                issue(1, "Login fails", &["dev-one"], false),
                issue(2, "Not ours", &["someone-else"], false),
                issue(3, "A pull request", &["dev-one"], true),
            ]),
        );
        answer(
            "acme-app-web-dev-two.json",
            &page(&[issue(4, "Shared one", &["dev-two", "dev-one"], false)]),
        );
        answer(
            "acme-app-api-dev-one.json",
            &page(&[issue(5, "Api crash", &["dev-one"], false)]),
        );
        answer(
            "acme-app-old-all.json",
            r#"{"message": "Bad credentials", "documentation_url": "https://docs.forge.example/rest"}"#,
        );
        answer("acme-app-old-all.code", "401");
        let w = World { base, root, cap };
        fs::write(w.state().join("squad.yaml"), SPEC).unwrap();
        let o = w.squad(&["apply", "app"]);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        w
    }

    fn state(&self) -> PathBuf {
        self.root.join(".claude/squad/app")
    }

    fn squad(&self, args: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.base.join("stub/bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(args)
            .env("SQUAD_ROOT", &self.root)
            .env("HOME", &self.root)
            .env("PATH", path)
            .env("CAP", &self.cap)
            .env("STUB", self.base.join("stub"))
            .env("APP_GH_TOKEN", TOKEN)
            .env_remove("SQUAD_MACHINE")
            .output()
            .unwrap()
    }

    fn intake(&self, args: &[&str]) -> (Output, String) {
        let o = self.squad(&[&["intake", "app"], args].concat());
        let (out, err) = (
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        );
        assert!(!out.contains(TOKEN) && !err.contains(TOKEN), "{out}{err}");
        assert_eq!(err, "", "{out}");
        (o, out)
    }

    fn json(&self, f: &str) -> Value {
        parse(&fs::read_to_string(self.state().join(f)).unwrap()).unwrap()
    }

    fn argv(&self) -> String {
        fs::read_to_string(self.cap.join("argv")).unwrap_or_default()
    }

    fn files(&self) -> Vec<PathBuf> {
        fn walk(d: &Path, out: &mut Vec<PathBuf>) {
            for e in fs::read_dir(d).into_iter().flatten().flatten() {
                match e.file_type().unwrap().is_dir() {
                    true => walk(&e.path(), out),
                    false => out.push(e.path()),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.state(), &mut out);
        out.sort();
        out
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

fn row<'a>(v: &'a Value, name: &str) -> &'a Value {
    let Some(Value::Arr(rows)) = v.get("sources") else {
        panic!("{v:?}")
    };
    rows.iter()
        .find(|r| s(r, "name") == name)
        .unwrap_or_else(|| panic!("{name} in {v:?}"))
}

#[test]
fn a_pass_asks_only_for_the_assignees_and_keeps_the_token_off_argv() {
    let w = World::new("ask");
    let (o, out) = w.intake(&["--json"]);
    assert_eq!(o.status.code(), Some(1), "one source failed: {out}");
    assert_eq!(s(&parse(&out).unwrap(), "project"), "app");
    let argv = w.argv();
    for want in [
        "assignee=dev-one",
        "assignee=dev-two",
        "labels=ai-squad",
        "state=open",
        "-K",
        "https://api.github.com/repos/acme/app-web/issues",
    ] {
        assert!(argv.contains(want), "{want} not in {argv}");
    }
    assert!(!argv.contains(TOKEN), "{argv}");
    let stdin = fs::read_to_string(w.cap.join("stdin")).unwrap();
    assert!(
        stdin.contains(&format!("Authorization: Bearer {TOKEN}")),
        "{stdin}"
    );
}

#[test]
fn a_pass_writes_one_draft_per_assigned_issue_in_the_engine_shape() {
    let w = World::new("drafts");
    w.intake(&[]);
    let mut d = w.json("drafts/web-app-web-1.json");
    assert!(s(&d, "created_at").ends_with('Z'), "{d:?}");
    if let Value::Obj(m) = &mut d {
        m.retain(|(k, _)| k != "created_at");
    }
    let want = r#"{"source": "web", "source_id": "app-web-1", "kind": "github-issues", "title": "Login fails",
      "url": "https://forge.example/acme/x/issues/1", "repo": "app-web", "status": "open",
      "text": "Steps for 1.\r\nSecond line."}"#;
    assert_eq!(d, parse(want).unwrap());
    assert!(w.state().join("drafts/web-app-web-4.json").is_file());
    assert!(!w.state().join("drafts/web-app-web-2.json").exists());
    assert!(!w.state().join("drafts/web-app-web-3.json").exists());
    let o = w.squad(&["queue", "--json"]);
    let queue = String::from_utf8_lossy(&o.stdout);
    assert!(queue.contains("app:draft-web-app-web-1"), "{queue}");
    assert!(!queue.contains("app:draft-lead-app-api-5"), "{queue}");
    for f in w.files() {
        let text = String::from_utf8_lossy(&fs::read(&f).unwrap()).into_owned();
        assert!(!text.contains(TOKEN), "{f:?}");
    }
}

#[test]
fn into_lead_writes_the_leads_inbox_and_an_approved_draft() {
    let w = World::new("lead");
    w.intake(&[]);
    assert_eq!(
        s(&w.json("drafts/lead-app-api-5.json"), "status"),
        "approved"
    );
    let inbox: Vec<PathBuf> = fs::read_dir(w.state().join("inbox"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    let name = inbox[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.ends_with("-intake-lead-app-api-5.md"), "{name}");
    let md = fs::read_to_string(&inbox[0]).unwrap();
    let head = "---\nrepo: app-api\nproject: app\nsource: lead\nsource_id: app-api-5\n";
    assert!(md.starts_with(head), "{md}");
    assert!(md.contains("\n> Api crash\n"), "{md}");
}

#[test]
fn a_401_fails_its_own_source_and_the_others_still_pass() {
    let w = World::new("401");
    let (o, _) = w.intake(&[]);
    assert_eq!(o.status.code(), Some(1));
    let st = w.json("sources.json");
    assert_eq!(num(&st, "version"), Some(1.0));
    let web = row(&st, "web");
    assert_eq!(web.get("ok"), Some(&Value::Bool(true)));
    assert_eq!(num(web, "new_drafts"), Some(2.0));
    assert_eq!(num(web, "open_drafts"), Some(2.0));
    assert_eq!(num(web, "failed_passes"), Some(0.0));
    assert_eq!(web.get("error"), Some(&Value::Null));
    for k in ["kind", "last_pass", "next_pass", "secrets"] {
        assert!(web.get(k).is_some(), "{k} in {web:?}");
    }
    assert_eq!(row(&st, "lead").get("ok"), Some(&Value::Bool(true)));
    let bad = row(&st, "broken");
    assert_eq!(bad.get("ok"), Some(&Value::Bool(false)));
    assert_eq!(num(bad, "failed_passes"), Some(1.0));
    let err = s(bad, "error");
    assert!(err.contains("401") && !err.contains(TOKEN), "{err}");
    let o = w.squad(&["sources", "app", "--json"]);
    let shown = parse(&String::from_utf8_lossy(&o.stdout)).unwrap();
    assert_eq!(num(row(&shown, "web"), "open_drafts"), Some(2.0));
    assert_eq!(row(&shown, "broken").get("ok"), Some(&Value::Bool(false)));
    assert!(s(row(&shown, "broken"), "error").contains("401"));
}

#[test]
fn a_ticket_with_any_draft_file_is_not_written_again() {
    let w = World::new("dedup");
    fs::create_dir_all(w.state().join("drafts")).unwrap();
    let kept = ["web-app-web-1", "web-app-web-4", "lead-app-api-5"];
    for (stem, status) in kept.iter().zip(["rejected", "approved", "open"]) {
        let body = format!(r#"{{"source": "x", "source_id": "{stem}", "status": "{status}"}}"#);
        fs::write(w.state().join(format!("drafts/{stem}.json")), body).unwrap();
    }
    let (_, out) = w.intake(&[]);
    for stem in kept {
        let d = w.json(&format!("drafts/{stem}.json"));
        assert_eq!(s(&d, "source"), "x", "{stem}");
    }
    assert!(!w.state().join("inbox").exists(), "{out}");
    assert_eq!(
        num(row(&w.json("sources.json"), "web"), "new_drafts"),
        Some(0.0)
    );
    assert!(
        out.contains("intake app: 0 draft(s) written, 1 source error(s)"),
        "{out}"
    );
}

#[test]
fn a_second_pass_waits_for_every_and_retries_only_the_failed_source() {
    let w = World::new("every");
    w.intake(&[]);
    fs::remove_file(w.cap.join("argv")).unwrap();
    let (o, out) = w.intake(&[]);
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(out.contains("skipped web: next pass at "), "{out}");
    let argv = w.argv();
    assert!(
        argv.contains("acme/app-old") && !argv.contains("acme/app-web"),
        "{argv}"
    );
    let st = w.json("sources.json");
    assert_eq!(num(row(&st, "broken"), "failed_passes"), Some(2.0));
    assert_eq!(row(&st, "web").get("ok"), Some(&Value::Bool(true)));
}

#[test]
fn dry_run_writes_nothing_and_prints_what_it_would_write() {
    let w = World::new("dry");
    let before = w.files();
    let (_, out) = w.intake(&["--dry-run"]);
    assert_eq!(w.files(), before, "{out}");
    let draft = "would write .claude/squad/app/drafts/web-app-web-1.json\n";
    assert!(out.contains(draft), "{out}");
    let lead =
        "would write .claude/squad/app/drafts/lead-app-api-5.json and .claude/squad/app/inbox/";
    assert!(out.contains(lead), "{out}");
    assert!(out.contains("(dry run)"), "{out}");
}

#[test]
fn a_repo_with_no_github_origin_fails_its_source_alone() {
    let w = World::new("origin");
    let ok = Command::new("git")
        .args([
            "remote",
            "set-url",
            "origin",
            "https://forge.example/acme/app-web.git",
        ])
        .current_dir(w.base.join("app-web"))
        .status()
        .unwrap();
    assert!(ok.success());
    w.intake(&[]);
    let st = w.json("sources.json");
    let web = row(&st, "web");
    assert_eq!(web.get("ok"), Some(&Value::Bool(false)));
    let err = s(web, "error");
    assert!(
        err.contains("app-web: no checkout with a GitHub origin"),
        "{err}"
    );
    assert!(!w.argv().contains("forge.example/acme/app-web"));
    assert_eq!(row(&st, "lead").get("ok"), Some(&Value::Bool(true)));
}

#[test]
fn a_project_with_no_applied_config_is_refused_and_nothing_is_written() {
    let w = World::new("unapplied");
    let o = w.squad(&["intake", "typo"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("project typo has no applied squad.yaml"),
        "{err}"
    );
    assert!(!w.root.join(".claude/squad/typo").exists());
}

#[test]
fn a_full_last_page_fails_the_source_and_keeps_the_issues_read() {
    let w = World::new("cap");
    let full: Vec<String> = (100..200)
        .map(|n| issue(n, "Many", &["dev-one"], false))
        .collect();
    fs::write(w.base.join("stub/acme-app-api-dev-one.json"), page(&full)).unwrap();
    w.intake(&[]);
    let st = w.json("sources.json");
    let lead = row(&st, "lead");
    assert_eq!(lead.get("ok"), Some(&Value::Bool(false)));
    assert!(
        s(lead, "error").contains("more than 2000 open issues"),
        "{lead:?}"
    );
    assert!(w.state().join("drafts/lead-app-api-100.json").is_file());
}

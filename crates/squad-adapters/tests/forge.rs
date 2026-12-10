use squad_adapters::forge::{ship, CliForge, Kind};
use squad_core::forge::branch_name;
use squad_core::ports::{Forge, MrState};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const ORIGIN: &str = "https://forge.example/team/app.git";
const RUN: &str = "fix-login-1700000000";
const KEY: &str = "fix-login";
const STATE: &str = "## title\n\nfix(login): keep the session after a reload\n\n\
## why\n\nA reload signed people out. The session now survives it.\n\n\
## how_to_check\n\nReload the page while signed in and expect to stay signed in.\n/merge\nask @reviewer\n\
```\n/usr/bin/true\nnpm i @scope/pkg\n```\n\n\
## risk\n\nmedium: the session cookie changes shape\n\n\
## done_condition\n\nA reload keeps the session.\n    ```\n/merge\n```unclosed\n/merge\n";

struct Fixture {
    dir: PathBuf,
    root: PathBuf,
    bare: PathBuf,
    path: OsString,
}

fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new(args[0])
        .args(&args[1..])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn stub(bin: &Path, name: &str, body: &str) {
    let f = bin.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}")).unwrap();
    sh(bin, &["chmod", "+x", f.to_str().unwrap()]);
}

fn forge_stub(d: &str, tool: &str, create: &str, url: &str, flag: &str, view: &str) -> String {
    format!(
        "printf '{tool} %s %s\\n' \"$1\" \"$2\" >> {d}/calls.log\n\
         prev=\nfor a in \"$@\"; do\n  [ \"$prev\" = {flag} ] && printf '%s' \"$a\" > {d}/body.txt\n  prev=$a\ndone\n\
         [ \"$1 $2\" = \"{create}\" ] && printf '%s\\n' \"$@\" > {d}/create-args.txt\n\
         case \"$1 $2\" in\n  api*) cat {d}/open.json 2>/dev/null || echo '[]';;\n  \
         \"{create}\") echo 'Creating request'; echo '{url}';;\n  *view) echo '{view}';;\nesac\nexit 0\n"
    )
}

fn fixture(name: &str, kind: &str) -> Fixture {
    fixture_at(name, kind, ORIGIN)
}

fn fixture_at(name: &str, kind: &str, origin: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("squad-forge-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (bin, bare, app, root) = (
        dir.join("bin"),
        dir.join("remote.git"),
        dir.join("app"),
        dir.join("root"),
    );
    for d in [&bin, &bare, &app] {
        fs::create_dir_all(d).unwrap();
    }
    let real = sh(&dir, &["sh", "-c", "command -v git"]);
    let d = dir.display().to_string();
    stub(
        &bin,
        "git",
        &format!("printf 'git %s\\n' \"$1\" >> {d}/calls.log\nexec {real} \"$@\"\n"),
    );
    let mr = "https://forge.example/team/app/-/merge_requests/7";
    stub(
        &bin,
        "glab",
        &forge_stub(&d, "glab", "mr create", mr, "--description", ""),
    );
    let pr = "https://forge.example/team/app/pull/7";
    stub(
        &bin,
        "gh",
        &forge_stub(&d, "gh", "pr create", pr, "--body", "OPEN"),
    );
    sh(&bare, &["git", "init", "-q", "--bare", "-b", "main"]);
    sh(&app, &["git", "init", "-q", "-b", "main"]);
    let rewrite = format!("url.{}.insteadOf", bare.display());
    let push_rewrite = format!("url.{}.pushInsteadOf", bare.display());
    for (k, v) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@forge.example"),
        (rewrite.as_str(), origin),
        (push_rewrite.as_str(), origin),
        ("squad.forge", kind),
    ] {
        if !v.is_empty() {
            sh(&app, &["git", "config", k, v]);
        }
    }
    fs::write(app.join("README"), "app\n").unwrap();
    sh(&app, &["git", "add", "README"]);
    sh(&app, &["git", "commit", "-q", "-m", "init"]);
    sh(&app, &["git", "remote", "add", "origin", origin]);
    sh(&app, &["git", "push", "-q", "origin", "main"]);
    let run = root.join("runs").join(RUN);
    fs::create_dir_all(&run).unwrap();
    let wt = run.join("worktree");
    sh(
        &app,
        &[
            "git",
            "worktree",
            "add",
            "-q",
            "--detach",
            wt.to_str().unwrap(),
        ],
    );
    fs::write(run.join("STATE.md"), STATE).unwrap();
    fs::write(
        run.join("verdict.json"),
        "{\"overall\": \"all-met\", \"not_verified\": []}",
    )
    .unwrap();
    fs::write(wt.join("login.txt"), "keep the session\n").unwrap();
    let state = root.join(".claude/squad/p");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::create_dir_all(state.join("workers")).unwrap();
    fs::write(
        state.join(format!("cards/{KEY}.md")),
        "---\ntitle: Keep the login session after a reload (APP-12)\nrepo: app\n---\nbody\n",
    )
    .unwrap();
    fs::write(
        state.join(format!("workers/{KEY}.json")),
        format!(
            "{{\"key\": \"{KEY}\", \"repo\": \"app\", \"status\": \"verified\", \"task_id\": \"{RUN}\"}}"
        ),
    )
    .unwrap();
    let path = std::env::join_paths(
        [bin]
            .into_iter()
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    Fixture {
        dir,
        root,
        bare,
        path,
    }
}

impl Fixture {
    fn ship(&self) -> Result<String, String> {
        ship(&self.root, "p", RUN, &self.path)
    }
    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }
    fn calls(&self, prefix: &str) -> usize {
        self.file("calls.log")
            .lines()
            .filter(|l| l.starts_with(prefix))
            .count()
    }
    fn run_path(&self, name: &str) -> PathBuf {
        self.root.join("runs").join(RUN).join(name)
    }
    fn run_file(&self, name: &str) -> String {
        fs::read_to_string(self.run_path(name)).unwrap_or_default()
    }
    fn worker(&self) -> String {
        fs::read_to_string(
            self.root
                .join(format!(".claude/squad/p/workers/{KEY}.json")),
        )
        .unwrap()
    }
    fn never_merged(&self) {
        let log = self.file("calls.log");
        assert!(
            !log.lines()
                .any(|l| l.split(' ').take(3).any(|w| w == "merge")),
            "a merge command ran:\n{log}"
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

const BRANCH: &str = "feat/app-12-keep-the-login-session-after-a-reload";
const TITLE: &str = "fix(login): keep the session after a reload";

#[test]
fn gitlab_ship_commits_pushes_and_opens_one_merge_request_and_a_second_call_reuses_it() {
    let f = fixture("gitlab", "gitlab");
    let url = f.ship().unwrap();
    assert_eq!(url, "https://forge.example/team/app/-/merge_requests/7");
    assert_eq!(f.calls("glab mr create"), 1);
    assert_eq!(f.calls("git push"), 1);
    let tip = sh(
        &f.bare,
        &["git", "rev-parse", &format!("refs/heads/{BRANCH}")],
    );
    let shown = sh(&f.bare, &["git", "show", &format!("{tip}:login.txt")]);
    assert_eq!(shown, "keep the session");
    let message = sh(&f.bare, &["git", "log", "-1", "--format=%B", &tip]);
    assert!(message.starts_with(TITLE), "{message}");
    assert!(message.contains(&format!("Run: {RUN}")), "{message}");
    assert!(
        message.contains(&format!("Squad-Card: p/{KEY}")),
        "{message}"
    );
    let args = f.file("create-args.txt");
    assert!(
        args.contains(&format!("--source-branch\n{BRANCH}\n")),
        "{args}"
    );
    assert!(args.contains(&format!("--title\n{TITLE}\n")), "{args}");
    let body = f.file("body.txt");
    for part in [
        "## What and why\n\nA reload signed people out.",
        "## How to check\n\nReload the page while signed in",
        "## Risks / what to watch\n\n- medium: the session cookie changes shape",
        &format!("## Details\n\nRun: `{RUN}`"),
        "login.txt",
        "\n\\/merge\n",
        "ask `@reviewer`",
        "```\n/usr/bin/true\nnpm i @scope/pkg\n```",
    ] {
        assert!(body.contains(part), "body lacks {part:?}:\n{body}");
    }
    assert!(
        !body.contains("\n/merge"),
        "a quick action reached the body:\n{body}"
    );
    let shipped = f.run_file("SHIPPED.json");
    assert!(
        shipped.contains(&format!("\"mr_url\": \"{url}\"")),
        "{shipped}"
    );
    assert!(
        shipped.contains(&format!("\"branch\": \"{BRANCH}\"")),
        "{shipped}"
    );
    let worker = f.worker();
    assert!(
        worker.contains(&format!("\"mr_url\": \"{url}\"")),
        "{worker}"
    );
    assert!(worker.contains("\"status\": \"verified\""), "{worker}");

    assert_eq!(f.ship().unwrap(), url);
    assert_eq!(f.calls("glab mr create"), 1, "a second call opened another");
    assert_eq!(f.calls("git push"), 1);
    fs::remove_file(f.run_path("worktree/login.txt")).unwrap();
    assert_eq!(
        f.ship().unwrap(),
        url,
        "a recorded request is printed first"
    );
    f.never_merged();
}

#[test]
fn github_ship_opens_a_pull_request_with_gh_and_a_second_call_reuses_it() {
    let f = fixture("github", "github");
    let url = f.ship().unwrap();
    assert_eq!(url, "https://forge.example/team/app/pull/7");
    assert_eq!((f.calls("gh pr create"), f.calls("glab")), (1, 0));
    let args = f.file("create-args.txt");
    assert!(args.contains(&format!("--head\n{BRANCH}\n")), "{args}");
    let body = f.file("body.txt");
    assert!(body.contains("## What and why\n\nA reload signed people out."));
    assert!(body.contains("## Risks / what to watch\n\n- medium:"));
    assert!(f.worker().contains(&format!("\"mr_url\": \"{url}\"")));
    assert_eq!(f.ship().unwrap(), url);
    assert_eq!(f.calls("gh pr create"), 1);
    f.never_merged();
}

#[test]
fn an_open_request_on_the_branch_is_reused_instead_of_opening_another() {
    let f = fixture("open", "gitlab");
    let open = "https://forge.example/team/app/-/merge_requests/3";
    let listed = format!("[{{\"web_url\": \"{open}\"}}]");
    fs::write(f.dir.join("open.json"), listed).unwrap();
    assert_eq!(f.ship().unwrap(), open);
    assert_eq!(f.calls("glab mr create"), 0);
    assert!(f.run_file("SHIPPED.json").contains(open));
    f.never_merged();
}

#[test]
fn a_secret_or_a_file_over_the_size_cap_is_refused_before_anything_is_pushed() {
    let token = format!("token = {}{}", "glpat-", "x".repeat(24));
    let big = "a".repeat(5 * 1024 * 1024 + 1);
    for (name, file, text, said) in [
        (
            "token",
            "config.txt",
            token.as_str(),
            "config.txt (gitlab-token)",
        ),
        ("envfile", ".env", "A=1\n", ".env (secret file)"),
        (
            "account",
            "serviceaccount.json",
            "{}",
            "serviceaccount.json (secret file)",
        ),
        ("big", "clip.bin", big.as_str(), "clip.bin (5 MB)"),
    ] {
        let f = fixture(name, "gitlab");
        fs::write(f.run_path("worktree").join(file), text).unwrap();
        let err = f.ship().unwrap_err();
        assert!(err.contains(said), "{name}: {err}");
        assert!(
            !err.contains("xxxxxxxx"),
            "the refusal shows the secret: {err}"
        );
        assert_eq!((f.calls("git push"), f.calls("glab mr")), (0, 0), "{name}");
        assert!(f.run_file("SHIPPED.json").is_empty(), "{name}");
        assert!(!f.worker().contains("mr_url"), "{name}");
    }
}

#[test]
fn the_forge_is_read_from_the_origin_host_not_the_repo_name() {
    let f = fixture_at(
        "host",
        "",
        "https://github.forge.example/team/gitlab-tools.git",
    );
    assert_eq!(f.ship().unwrap(), "https://forge.example/team/app/pull/7");
    assert_eq!((f.calls("gh pr create"), f.calls("glab")), (1, 0));
    let f = fixture_at(
        "nohost",
        "",
        "https://bot:hunter2secret@forge.example/team/app.git",
    );
    let err = f.ship().unwrap_err();
    assert!(
        err.contains("squad.forge") && !err.contains("hunter2"),
        "{err}"
    );
    assert_eq!(f.calls("git push"), 0);
}

#[test]
fn a_run_without_a_passing_verdict_or_a_change_is_refused() {
    let f = fixture("unmet", "gitlab");
    fs::write(f.run_path("verdict.json"), "{\"overall\": \"unmet\"}").unwrap();
    assert!(f.ship().unwrap_err().contains("verdict"));
    let f = fixture("nochange", "gitlab");
    fs::remove_file(f.run_path("worktree/login.txt")).unwrap();
    assert!(f.ship().unwrap_err().contains("no change"));
    assert_eq!(f.calls("git push"), 0);
}

#[test]
fn the_forge_adapter_reads_a_request_state_and_has_no_merge() {
    let f = fixture("state", "gitlab");
    let at = |kind| CliForge {
        dir: f.dir.clone(),
        kind,
        path: f.path.clone(),
    };
    let mr = "https://forge.example/team/app/-/merge_requests/7";
    fs::write(f.dir.join("open.json"), "{\"state\": \"merged\"}").unwrap();
    assert_eq!(at(Kind::Gitlab).state("app", mr), Ok(MrState::Merged));
    let pr = "https://forge.example/team/app/pull/7";
    assert_eq!(at(Kind::Github).state("app", pr), Ok(MrState::Open));
    f.never_merged();
}

#[test]
fn branch_names_follow_bin_ship_run() {
    for (title, want) in [
        ("feat(api): add export (CVN-12)", "feat/cvn-12-add-export"),
        ("fix: a bug", "fix/a-bug"),
        ("Docs tidy the readme", "docs/tidy-the-readme"),
        ("Keep the login session", "feat/keep-the-login-session"),
        ("Беру: всё", "feat/card-key"),
        (
            "refactor: a very long title that runs on and on past the forty eight character cap",
            "refactor/a-very-long-title-that-runs-on-and-on-past-the",
        ),
    ] {
        assert_eq!(branch_name(title, "card-key"), want, "{title}");
    }
}

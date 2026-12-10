use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ORIGIN: &str = "https://forge.example/team/app.git";
const MR: &str = "https://forge.example/team/app/-/merge_requests/7";
const PR: &str = "https://forge.example/team/app/pull/7";
const RUN: &str = "fix-login-1700000000";
const KEY: &str = "fix-login";
const RULES: &str = "merge:\n  owners: [team]\n  max_risk: low\n  ci_timeout_s: 3\n";
const GREEN: &str = r#"{"checks": [{"name": "build", "state": "green"}]}"#;
const PENDING: &str = r#"{"checks": [{"name": "build", "state": "pending"}]}"#;
const RED: &str =
    r#"{"checks": [{"name": "build", "state": "red"}, {"name": "lint", "state": "green"}]}"#;

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    bare: PathBuf,
    path: String,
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

fn fixture(name: &str, rules: Option<&str>, risk: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-ship-{name}-{}", std::process::id()));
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
    let d = dir.display().to_string();
    let real = sh(&dir, &["sh", "-c", "command -v git"]);
    stub(
        &bin,
        "git",
        &format!("printf 'git %s\\n' \"$1\" >> {d}/calls.log\nexec {real} \"$@\"\n"),
    );
    stub(
        &bin,
        "glab",
        &format!(
            "printf 'glab %s %s\\n' \"$1\" \"$2\" >> {d}/calls.log\n\
             case \"$1 $2\" in\n  api*) case \"$*\" in *statuses*) cat {d}/statuses.json;; *) echo '[]';; esac;;\n  \"mr merge\") printf '%s\\n' \"$*\" > {d}/merge-args;;\n  \"mr create\") echo 'Creating request'; echo '{MR}';;\nesac\nexit 0\n"
        ),
    );
    stub(
        &bin,
        "gh",
        &format!(
            "printf 'gh %s %s\\n' \"$1\" \"$2\" >> {d}/calls.log\n\
             case \"$1 $2\" in\n  api*) case \"$*\" in *check-runs*) cat {d}/runs.json;; */status*) cat {d}/status.json;; *) echo '[]';; esac;;\n  \
             \"pr merge\") printf '%s\\n' \"$*\" > {d}/merge-args;;\n  \"pr create\") echo '{PR}';;\nesac\nexit 0\n"
        ),
    );
    stub(
        &bin,
        "adapter",
        &format!(
            "req=$(cat)\nprintf '%s\\n' \"$req\" >> {d}/adapter.log\n\
             case \"$req\" in\n\
             *'\"op\": \"ci-checks\"'*)\n  n=$(cat {d}/ci.n 2>/dev/null || echo 0)\n  echo $((n+1)) > {d}/ci.n\n  \
             if [ -f {d}/ci.$n.json ]; then cat {d}/ci.$n.json; else cat {d}/ci.json; fi;;\n\
             *'\"op\": \"merge\"'*) echo '{{\"state\": \"merged\"}}';;\n\
             *) echo '{{\"error\": \"unknown op\"}}'; exit 2;;\nesac\n"
        ),
    );
    fs::write(dir.join("ci.json"), GREEN).unwrap();
    sh(&bare, &["git", "init", "-q", "--bare", "-b", "main"]);
    sh(&app, &["git", "init", "-q", "-b", "main"]);
    let rewrite = format!("url.{}.insteadOf", bare.display());
    let push_rewrite = format!("url.{}.pushInsteadOf", bare.display());
    for (k, v) in [
        ("user.name", "Fixture"),
        ("user.email", "fixture@forge.example"),
        (rewrite.as_str(), ORIGIN),
        (push_rewrite.as_str(), ORIGIN),
        ("squad.forge", "gitlab"),
    ] {
        sh(&app, &["git", "config", k, v]);
    }
    fs::write(app.join("README"), "app\n").unwrap();
    sh(&app, &["git", "add", "README"]);
    sh(&app, &["git", "commit", "-q", "-m", "init"]);
    sh(&app, &["git", "remote", "add", "origin", ORIGIN]);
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
    fs::write(
        run.join("STATE.md"),
        format!("## title\n\nfix(login): keep the session\n\n## risk\n\n{risk}\n"),
    )
    .unwrap();
    fs::write(
        run.join("verdict.json"),
        r#"{"overall": "all-met", "not_verified": []}"#,
    )
    .unwrap();
    fs::write(wt.join("login.txt"), "keep the session\n").unwrap();
    let state = root.join(".claude/squad/p");
    for sub in ["cards", "workers", "repos"] {
        fs::create_dir_all(state.join(sub)).unwrap();
    }
    fs::write(
        state.join(format!("cards/{KEY}.md")),
        "---\ntitle: Keep the login session\nrepo: app\n---\nbody\n",
    )
    .unwrap();
    fs::write(
        state.join(format!("workers/{KEY}.json")),
        format!(r#"{{"key": "{KEY}", "repo": "app", "status": "verified", "task_id": "{RUN}"}}"#),
    )
    .unwrap();
    if let Some(r) = rules {
        fs::write(state.join("repos/app.yaml"), r).unwrap();
    }
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    Fx {
        dir,
        root,
        bare,
        path,
    }
}

impl Fx {
    fn ship(&self) -> Output {
        Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(["ship", "p", RUN])
            .env("SQUAD_ROOT", &self.root)
            .env("PATH", &self.path)
            .env("SQUAD_FORGE_COMMAND", self.dir.join("bin/adapter"))
            .output()
            .unwrap()
    }
    fn shipped(&self) -> String {
        let out = self.ship();
        assert_eq!(
            out.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
    fn file(&self, name: &str) -> String {
        fs::read_to_string(self.dir.join(name)).unwrap_or_default()
    }
    fn put(&self, name: &str, text: &str) {
        fs::write(self.dir.join(name), text).unwrap();
    }
    fn run_path(&self, name: &str) -> PathBuf {
        self.root.join("runs").join(RUN).join(name)
    }
    fn record(&self) -> Value {
        parse(&fs::read_to_string(self.run_path("SHIPPED.json")).unwrap()).unwrap()
    }
    fn field(&self, k: &str) -> String {
        self.record()
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
    fn calls(&self, prefix: &str) -> usize {
        self.file("calls.log")
            .lines()
            .filter(|l| l.starts_with(prefix))
            .count()
    }
    fn asks(&self, op: &str) -> usize {
        self.file("adapter.log")
            .lines()
            .filter(|l| l.contains(&format!("\"op\": \"{op}\"")))
            .count()
    }
    fn held(&self, why: &str) {
        let out = self.shipped();
        assert!(out.starts_with(&format!("{MR}\nnot merged: ")), "{out}");
        assert!(out.contains(why), "{out}");
        assert_eq!(self.field("merge_state"), "held");
        assert!(self.field("merge_why").contains(why), "{:?}", self.record());
        assert_eq!(self.field("mr_url"), MR);
        assert_eq!(self.asks("merge"), 0, "{}", self.file("adapter.log"));
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn an_allowed_run_opens_its_request_waits_for_green_ci_and_merges() {
    let f = fixture("allowed", Some(RULES), "low: one text file");
    f.put("ci.0.json", PENDING);
    assert_eq!(f.shipped(), format!("{MR}\nmerged\n"));
    assert_eq!(f.calls("glab mr create"), 1);
    assert_eq!(f.asks("ci-checks"), 2, "{}", f.file("adapter.log"));
    assert_eq!(f.asks("merge"), 1);
    let commit = f.field("commit");
    let log = f.file("adapter.log");
    let merge = log
        .lines()
        .find(|l| l.contains("\"op\": \"merge\""))
        .unwrap();
    assert!(merge.contains(&format!("\"sha\": \"{commit}\"")), "{merge}");
    assert!(merge.contains(&format!("\"url\": \"{MR}\"")), "{merge}");
    assert_eq!(f.field("merge_state"), "merged");
    assert_eq!(f.field("merge_why"), "");
}

#[test]
fn with_no_merge_block_it_opens_the_request_and_merges_nothing() {
    let f = fixture("noblock", None, "low: one text file");
    f.held("has no merge: block, so squad merges nothing");
    assert_eq!(f.calls("glab mr create"), 1);
    assert_eq!(f.asks("ci-checks"), 0);
}

#[test]
fn a_held_path_leaves_the_request_open() {
    let f = fixture("held", Some(RULES), "low: one text file");
    let wt = f.run_path("worktree");
    fs::create_dir_all(wt.join("db")).unwrap();
    fs::write(wt.join("db/V2__migration.sql"), "select 1;\n").unwrap();
    f.held("db/V2__migration.sql is a held path (**migration**)");
    assert_eq!(f.asks("ci-checks"), 0);
}

#[test]
fn a_repo_hold_list_replaces_the_default_one() {
    let rules = format!("{RULES}  hold: [deploy/**]\n");
    let f = fixture("ownhold", Some(&rules), "low: one text file");
    let wt = f.run_path("worktree");
    fs::create_dir_all(wt.join("deploy")).unwrap();
    fs::write(wt.join("deploy/app.conf"), "x\n").unwrap();
    f.held("deploy/app.conf is a held path (deploy/**)");
}

#[test]
fn a_risk_above_the_limit_leaves_the_request_open() {
    let f = fixture(
        "risk",
        Some(RULES),
        "medium: the session cookie changes shape",
    );
    f.held("risk medium is above merge.max_risk low");
    assert_eq!(f.asks("ci-checks"), 0);
}

#[test]
fn a_run_with_no_risk_counts_as_high() {
    let rules = "merge:\n  owners: [team]\n  max_risk: medium\n";
    let f = fixture("norisk", Some(rules), "");
    f.held("risk high is above merge.max_risk medium");
}

#[test]
fn red_ci_never_merges_even_when_ci_is_not_required() {
    let rules = format!("{RULES}  ci_required: false\n");
    let f = fixture("red", Some(&rules), "low: one text file");
    f.put("ci.json", RED);
    f.held("CI red: build");
    assert_eq!(f.asks("ci-checks"), 1);
}

#[test]
fn missing_ci_leaves_the_request_open_when_ci_is_required() {
    let rules = "merge:\n  owners: [team]\n  ci_timeout_s: 1\n";
    let f = fixture("noci", Some(rules), "low: one text file");
    f.put("ci.json", r#"{"checks": []}"#);
    f.held("CI required, none reported in 1 s");
}

#[test]
fn ci_that_cannot_be_read_holds_even_when_ci_is_not_required() {
    let rules = "merge:\n  owners: [team]\n  ci_required: false\n  ci_timeout_s: 1\n";
    let f = fixture("unread", Some(rules), "low: one text file");
    f.put("ci.json", r#"{"error": "forge down"}"#);
    f.held("CI could not be read in 1 s");
}

#[test]
fn a_check_that_registers_after_a_green_read_is_still_waited_for() {
    let f = fixture(
        "late",
        Some("merge:\n  owners: [team]\n  ci_timeout_s: 2\n"),
        "low: x",
    );
    f.put(
        "ci.0.json",
        r#"{"checks": [{"name": "lint", "state": "green"}]}"#,
    );
    f.put(
        "ci.json",
        r#"{"checks": [{"name": "lint", "state": "green"}, {"name": "test", "state": "red"}]}"#,
    );
    f.held("CI red: test");
}

#[test]
fn without_required_ci_and_no_checks_it_merges() {
    let rules = "merge:\n  owners: [team]\n  ci_required: false\n  ci_timeout_s: 1\n";
    let f = fixture("ciopt", Some(rules), "low: one text file");
    f.put("ci.json", r#"{"checks": []}"#);
    assert_eq!(f.shipped(), format!("{MR}\nmerged\n"));
}

#[test]
fn ci_still_running_at_the_timeout_leaves_the_request_open() {
    let rules = "merge:\n  owners: [team]\n  ci_timeout_s: 1\n";
    let f = fixture("slow", Some(rules), "low: one text file");
    f.put("ci.json", PENDING);
    f.held("CI not finished in 1 s: build");
    assert!(f.asks("ci-checks") >= 2, "{}", f.file("adapter.log"));
}

#[test]
fn an_unmet_verdict_leaves_the_open_request_open() {
    let f = fixture("unmet", Some(RULES), "low: one text file");
    f.put("ci.json", RED);
    f.held("CI red: build");
    fs::write(f.run_path("verdict.json"), r#"{"overall": "unmet"}"#).unwrap();
    f.put("ci.json", GREEN);
    f.held("the verdict is unmet: only a met run merges by itself");
    assert_eq!((f.calls("glab mr create"), f.calls("git push")), (1, 1));
}

#[test]
fn a_verdict_with_unverified_items_does_not_merge_by_itself() {
    let f = fixture("unverified", Some(RULES), "low: one text file");
    fs::write(
        f.run_path("verdict.json"),
        r#"{"overall": "met-with-unverified", "not_verified": ["external: a phone"]}"#,
    )
    .unwrap();
    f.held("the verdict is met-with-unverified");
}

#[test]
fn a_namespace_not_in_owners_never_merges() {
    let rules = "merge:\n  owners: [someone-else]\n  max_risk: high\n";
    let f = fixture("corporate", Some(rules), "low: one text file");
    f.held("team is not in merge.owners");
}

#[test]
fn a_change_after_the_request_opened_updates_the_same_request() {
    let f = fixture("update", None, "low: one text file");
    f.held("no merge: block");
    let first = f.field("commit");
    let branch = f.field("branch");
    fs::write(f.run_path("worktree/login.txt"), "keep it longer\n").unwrap();
    f.held("no merge: block");
    let second = f.field("commit");
    assert_ne!(first, second);
    assert_eq!((f.calls("glab mr create"), f.calls("git push")), (1, 2));
    let tip = sh(
        &f.bare,
        &["git", "rev-parse", &format!("refs/heads/{branch}")],
    );
    assert_eq!(tip, second);
    assert_eq!(
        sh(&f.bare, &["git", "rev-parse", &format!("{tip}^")]),
        first
    );
    assert_eq!(
        sh(&f.bare, &["git", "show", &format!("{tip}:login.txt")]),
        "keep it longer"
    );
    f.held("no merge: block");
    assert_eq!(f.calls("git push"), 2);
}

#[test]
fn a_bad_merge_block_holds_and_names_its_line() {
    let f = fixture(
        "bad",
        Some("merge:\n  owners: [team]\n  max_risk: huge\n"),
        "low: x",
    );
    f.held("app.yaml:3: merge.max_risk is huge, not low, medium or high");
}

#[test]
fn with_no_forge_adapter_it_reads_ci_and_merges_with_glab() {
    let f = fixture("native", Some(RULES), "low: one text file");
    fs::write(
        f.root.join(".claude/squad/p/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  pipeline: builtin\n  repos: [app]\n",
    )
    .unwrap();
    f.put(
        "statuses.json",
        r#"[{"name": "build", "status": "success"}, {"name": "flaky", "status": "failed", "allow_failure": true}]"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["ship", "p", RUN])
        .env("SQUAD_ROOT", &f.root)
        .env("PATH", &f.path)
        .env_remove("SQUAD_FORGE_COMMAND")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{MR}\nmerged\n"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let commit = f.field("commit");
    assert_eq!(
        f.file("merge-args"),
        format!("mr merge {MR} --squash --yes --sha {commit}\n")
    );
    assert_eq!(f.file("adapter.log"), "");
}

#[test]
fn with_no_forge_adapter_red_ci_on_the_forge_holds_the_merge() {
    let f = fixture("nativered", Some(RULES), "low: one text file");
    fs::write(
        f.root.join(".claude/squad/p/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  pipeline: builtin\n  repos: [app]\n",
    )
    .unwrap();
    f.put(
        "statuses.json",
        r#"[{"name": "build", "status": "failed"}]"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["ship", "p", RUN])
        .env("SQUAD_ROOT", &f.root)
        .env("PATH", &f.path)
        .env_remove("SQUAD_FORGE_COMMAND")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{MR}\nnot merged: CI red: build\n")
    );
    assert_eq!(f.file("merge-args"), "");
}

#[test]
fn the_docs_merge_example_parses_and_names_every_default_hold() {
    let doc = include_str!("../../../docs/config.md");
    let yaml = doc
        .split("```yaml repo\n")
        .find(|b| b.starts_with("merge:"))
        .unwrap()
        .split("```")
        .next()
        .unwrap();
    let r = squad_core::config::merge_rules(squad_adapters::yaml::node, yaml)
        .unwrap()
        .unwrap();
    assert_eq!(r.owners, ["my-name"]);
    assert_eq!(r.hold, ["deploy/**"]);
    assert_eq!(
        (r.max_risk.as_str(), r.ci_required, r.ci_timeout_s),
        ("low", true, 1200)
    );
    for g in squad_adapters::ship::DEFAULT_HOLD {
        assert!(doc.contains(&format!("`{g}`")), "docs/config.md lacks {g}");
    }
}

#[test]
fn a_merged_run_shipped_again_stays_merged_and_merges_nothing_more() {
    let f = fixture("again", Some(RULES), "low: one text file");
    assert_eq!(f.shipped(), format!("{MR}\nmerged\n"));
    fs::write(f.run_path("worktree/login.txt"), "after the merge\n").unwrap();
    assert_eq!(f.shipped(), format!("{MR}\nmerged\n"));
    assert_eq!(f.asks("merge"), 1);
    assert_eq!(f.calls("git push"), 1);
    assert_eq!(f.field("merge_state"), "merged");
}

#[test]
fn a_held_path_committed_inside_the_worktree_still_holds() {
    let f = fixture("committed", Some(RULES), "low: one text file");
    let wt = f.run_path("worktree");
    sh(
        &wt,
        &[
            "git",
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
    );
    fs::write(wt.join("schema.sql"), "create table t (id int);\n").unwrap();
    sh(&wt, &["git", "add", "schema.sql"]);
    sh(&wt, &["git", "commit", "-q", "-m", "local"]);
    f.held("schema.sql is a held path (**.sql)");
}

#[test]
fn with_no_forge_adapter_on_github_it_reads_check_runs_and_statuses_and_merges_with_gh() {
    let f = fixture("github", Some(RULES), "low: one text file");
    sh(
        &f.run_path("worktree"),
        &["git", "config", "squad.forge", "github"],
    );
    fs::write(
        f.root.join(".claude/squad/p/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  pipeline: builtin\n  repos: [app]\n",
    )
    .unwrap();
    f.put(
        "runs.json",
        r#"{"check_runs": [{"name": "test", "status": "completed", "conclusion": "success"}]}"#,
    );
    f.put(
        "status.json",
        r#"{"statuses": [{"context": "deploy-preview", "state": "success"}]}"#,
    );
    let ship = || {
        Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(["ship", "p", RUN])
            .env("SQUAD_ROOT", &f.root)
            .env("PATH", &f.path)
            .env_remove("SQUAD_FORGE_COMMAND")
            .output()
            .unwrap()
    };
    let out = ship();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{PR}\nmerged\n"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let commit = f.field("commit");
    assert_eq!(
        f.file("merge-args"),
        format!("pr merge {PR} --rebase --delete-branch --match-head-commit {commit}\n")
    );
    let f = fixture("githubred", Some(RULES), "low: one text file");
    sh(
        &f.run_path("worktree"),
        &["git", "config", "squad.forge", "github"],
    );
    fs::write(
        f.root.join(".claude/squad/p/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  pipeline: builtin\n  repos: [app]\n",
    )
    .unwrap();
    f.put(
        "runs.json",
        r#"{"check_runs": [{"name": "test", "status": "completed", "conclusion": "success"}]}"#,
    );
    f.put(
        "status.json",
        r#"{"statuses": [{"context": "deploy-preview", "state": "failure"}]}"#,
    );
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["ship", "p", RUN])
        .env("SQUAD_ROOT", &f.root)
        .env("PATH", &f.path)
        .env_remove("SQUAD_FORGE_COMMAND")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{PR}\nnot merged: CI red: deploy-preview\n")
    );
    assert_eq!(f.file("merge-args"), "");
}

#[test]
fn a_full_page_of_checks_counts_as_unreadable_so_a_later_red_one_cannot_slip_through() {
    let f = fixture(
        "page",
        Some("merge:\n  owners: [team]\n  ci_timeout_s: 1\n"),
        "low: x",
    );
    fs::write(
        f.root.join(".claude/squad/p/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  pipeline: builtin\n  repos: [app]\n",
    )
    .unwrap();
    let rows: Vec<String> = (0..100)
        .map(|i| format!(r#"{{"name": "job{i}", "status": "success"}}"#))
        .collect();
    f.put("statuses.json", &format!("[{}]", rows.join(", ")));
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["ship", "p", RUN])
        .env("SQUAD_ROOT", &f.root)
        .env("PATH", &f.path)
        .env_remove("SQUAD_FORGE_COMMAND")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{MR}\nnot merged: CI could not be read in 1 s\n")
    );
    assert_eq!(f.file("merge-args"), "");
}

use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "wt-card";
const TASK: &str = "2026-12-05-brain-9";
const DEAD_PID: i64 = 99_999_999;
const UNMET: &str = r#"{"task_id": "2026-12-05-brain-9", "overall": "unmet", "criteria": [{"name": "check", "status": "UNMET", "why": "red"}]}"#;

fn put(f: &Path, text: &str) {
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn real_git() -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .map(|d| Path::new(d).join("git"))
        .find(|g| g.is_file())
        .map(|g| g.display().to_string())
        .unwrap_or_else(|| "/usr/bin/git".into())
}

fn git(d: &Path, args: &[&str]) {
    let o = Command::new(real_git())
        .arg("-C")
        .arg(d)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {o:?}");
}

fn stub(root: &Path, name: &str, body: &str) {
    let f = root.join("stub").join(name);
    put(&f, &format!("#!/bin/sh\n{body}\n"));
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn record(status: &str, pid: Value) -> Value {
    let mut r = parse(&format!(
        r#"{{"key": "{KEY}", "repo": "brain", "task_id": "{TASK}", "dispatch": "d1", "attempt": 1,
            "session": "00000000-0000-0000-0000-000000000009", "started": "2026-12-05T18:00:00Z",
            "reason": "{TASK}: verdict unmet", "failures": 1}}"#
    ))
    .unwrap();
    r.set("status", Value::str(status));
    r.set("pid", pid);
    r
}

struct Case {
    root: PathBuf,
}

impl Case {
    fn new(name: &str, record: &Value) -> Case {
        let root =
            std::env::temp_dir().join(format!("squad-outcome-wt-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let p = root.join("brain/.claude/squad/p");
        put(&p.join("SQUAD.md"), "# squad: p\n\nrepos: brain\n");
        put(&p.join("watch.pid"), "1\n");
        put(&p.join("main-health.pid"), "1\n");
        put(
            &p.join(format!("cards/{KEY}.md")),
            &format!("# Card {KEY}\n"),
        );
        let rec = squad_core::json::dumps(record, Some(1));
        put(&p.join(format!("workers/{KEY}.json")), &rec);
        put(
            &root.join("brain/merge-policy.json"),
            r#"{"personal_owners": ["me"]}"#,
        );
        put(&root.join("home/.keep"), "");
        put(&root.join("stub/agents.json"), "[]\n");
        stub(
            &root,
            "claude",
            "case \"$1\" in agents) cat \"$(dirname \"$0\")/agents.json\" ;; esac\nexit 0",
        );
        stub(&root, "main-health", "exit 0");
        let only_status = format!(
            "case \"$3 $4\" in 'status --porcelain') exec {} \"$@\" ;; esac\nexit 128",
            real_git()
        );
        stub(&root, "git", &only_status);
        stub(&root, "gh", "exit 1");
        stub(&root, "glab", "exit 1");
        put(
            &root.join("brain/runs").join(TASK).join("verdict.json"),
            UNMET,
        );
        Case { root }
    }

    fn run_file(&self, name: &str, text: &str) {
        put(&self.root.join("brain/runs").join(TASK).join(name), text);
    }

    fn worktree(&self) -> PathBuf {
        let repo = self.root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("a.txt"), "a\n").unwrap();
        git(&repo, &["add", "a.txt"]);
        git(&repo, &["commit", "-q", "-m", "a"]);
        let wt = self.root.join(".wt/brain").join(TASK);
        git(
            &repo,
            &["worktree", "add", "-q", "--detach", wt.to_str().unwrap()],
        );
        self.run_file(
            "STATE.md",
            &format!("## worktree\n../.wt/brain/{TASK}\n\n## approach\nedit a.txt\n"),
        );
        wt
    }

    fn run(&self, args: &[&str]) -> Output {
        let stub = self.root.join("stub");
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(args)
            .current_dir(self.root.join("brain"))
            .env_clear()
            .env("HOME", self.root.join("home"))
            .env("PATH", format!("{}:/usr/bin:/bin", stub.display()))
            .env("SQUAD_ROOT", self.root.join("brain"))
            .env("SQUAD_CLAUDE", stub.join("claude"))
            .env("SQUAD_MAIN_HEALTH", stub.join("main-health"))
            .env("SQUAD_NOW", "2026-12-05T20:00:00Z")
            .env("SQUAD_PID", "4242")
            .env("SQUAD_LOAD_MAX", "1000")
            .env("TZ", "UTC")
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o
    }

    fn labels(&self) -> Vec<Value> {
        let f = self
            .root
            .join(format!("brain/.claude/squad/p/cards/{KEY}.events.jsonl"));
        fs::read_to_string(f)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| parse(l).ok())
            .filter(|e| s(e, "type") == "outcome_label")
            .collect()
    }

    fn label_after_watch(&self) -> (String, String) {
        self.run(&["watch", "p"]);
        let got = self.labels();
        assert_eq!(got.len(), 1, "{got:?}");
        (s(&got[0], "label"), s(&got[0], "why"))
    }

    fn row(&self) -> Value {
        let out = self.run(&["status", "p", "--json"]).stdout;
        let st = parse(&String::from_utf8_lossy(&out)).unwrap();
        match st.get("workers") {
            Some(Value::Arr(ws)) => ws.iter().find(|w| s(w, "key") == KEY).cloned().unwrap(),
            _ => panic!("no workers in status"),
        }
    }
}

#[test]
fn a_change_in_the_worktree_is_progress_even_with_no_diff_patch() {
    let c = Case::new("tracked", &record("failed", Value::Null));
    let wt = c.worktree();
    fs::write(wt.join("a.txt"), "b\n").unwrap();
    let (label, why) = c.label_after_watch();
    assert_eq!(label, "progressed_failed", "{why}");
    assert_eq!(s(&c.row(), "outcome_label"), "progressed_failed");
}

#[test]
fn an_untracked_file_in_the_worktree_is_progress() {
    let c = Case::new("untracked", &record("failed", Value::Null));
    let wt = c.worktree();
    fs::write(wt.join("new.txt"), "n\n").unwrap();
    assert_eq!(c.label_after_watch().0, "progressed_failed");
}

#[test]
fn a_clean_worktree_outranks_a_stale_diff_patch() {
    let c = Case::new("clean", &record("failed", Value::Null));
    c.worktree();
    c.run_file(
        "diff.patch",
        "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+b\n",
    );
    assert_eq!(c.label_after_watch().0, "plan_only");
}

#[test]
fn a_gone_worktree_falls_back_to_diff_patch() {
    let c = Case::new("gone", &record("failed", Value::Null));
    let wt = c.worktree();
    fs::remove_dir_all(wt).unwrap();
    c.run_file(
        "diff.patch",
        "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+b\n",
    );
    assert_eq!(c.label_after_watch().0, "progressed_failed");
}

#[test]
fn a_worker_the_reaper_ended_is_interrupted_even_with_an_unmet_verdict() {
    let c = Case::new("died", &record("running", Value::int(DEAD_PID)));
    c.run_file(
        "diff.patch",
        "--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-a\n+b\n",
    );
    let (label, why) = c.label_after_watch();
    assert_eq!(label, "interrupted", "{why}");
    assert!(why.contains("reaper"), "{why}");
    let row = c.row();
    assert_eq!(s(&row, "status"), "unmet", "{row:?}");
    assert_eq!(s(&row, "outcome_label"), "interrupted", "{row:?}");
    c.run(&["watch", "p"]);
    assert_eq!(c.labels().len(), 1, "a second pass wrote again");
}

#[test]
fn a_waiting_attempt_gets_its_label_only_when_it_ends() {
    let c = Case::new("waits", &record("waits_owner", Value::Null));
    let wt = c.worktree();
    c.run(&["watch", "p"]);
    assert!(c.labels().is_empty(), "{:?}", c.labels());
    fs::write(wt.join("a.txt"), "b\n").unwrap();
    let f = c
        .root
        .join(format!("brain/.claude/squad/p/workers/{KEY}.json"));
    let ended = record("failed", Value::Null);
    put(&f, &squad_core::json::dumps(&ended, Some(1)));
    assert_eq!(c.label_after_watch().0, "progressed_failed");
}

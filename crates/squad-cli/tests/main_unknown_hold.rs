use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const OLD: &str = "0000000000000000000000000000000000000000";

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}");
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

struct Squad {
    root: PathBuf,
    sha: String,
}

impl Squad {
    fn with_queued_card_and_held_run(name: &str, key: &str) -> Squad {
        let root =
            std::env::temp_dir().join(format!("squad-unknown-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let s = root.join(".claude/squad/p");
        for d in ["workers", "cards", "batches"] {
            fs::create_dir_all(s.join(d)).unwrap();
        }
        fs::create_dir_all(root.join("repos/r")).unwrap();
        let rel = format!("{}/repo-r", root.file_name().unwrap().to_string_lossy());
        fs::write(root.join("repos/r/PATH"), format!("{rel}\n")).unwrap();
        let repo = root.join("repo-r");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "c"]);
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let sha = git(&repo, &["rev-parse", "HEAD"]);

        let runner = root.join("runner");
        fs::write(
            &runner,
            "#!/bin/sh\n[ \"$1\" = --then-ship ] && mkdir -p \"$2/runs/$4\" && echo '{\"mr_url\": \"https://forge/mr/9\"}' > \"$2/runs/$4/SHIPPED.json\"\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(s.join("applied")).unwrap();
        fs::write(
            s.join("applied/squad.yaml"),
            format!(
                "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{}\"]\n",
                runner.display()
            ),
        )
        .unwrap();
        fs::write(s.join("SQUAD.md"), "# squad: p\n\nrepos: r\n").unwrap();
        fs::write(
            s.join(format!("cards/{key}.md")),
            format!("---\ntitle: {key}\nrepo: r\ntests: T\nbehaviour: b\nuntouched: db/*\nevidence: default\nnot_verified: none\nwiki: none: q\n---\nbody\n"),
        )
        .unwrap();
        fs::write(
            s.join("batches/1.json"),
            format!(r#"{{"id": 1, "started": "2026-12-03T00:00:00Z", "keys": ["{key}"], "finished": null, "report": null}}"#),
        )
        .unwrap();
        fs::write(
            s.join(format!("workers/{key}.json")),
            format!(r#"{{"key": "{key}", "repo": "r", "status": "queued"}}"#),
        )
        .unwrap();
        fs::write(
            s.join("workers/h.json"),
            r#"{"key": "h", "status": "waits_owner", "waits_main": "main is red", "repo": "r", "task_id": "t-9", "dispatch": "d0"}"#,
        )
        .unwrap();
        Squad { root, sha }
    }

    fn rows(&self, rows: &[(&str, bool)]) {
        let d = self.root.join("runs/.main-health");
        fs::create_dir_all(&d).unwrap();
        let text: String = rows
            .iter()
            .map(|(sha, red)| {
                let sha = if sha.is_empty() { &self.sha } else { *sha };
                format!("{{\"repo\": \"r\", \"sha\": \"{sha}\", \"red\": {red}}}\n")
            })
            .collect();
        fs::write(d.join("r.jsonl"), text).unwrap();
    }

    fn watch(&self) -> String {
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(["watch", "p"])
            .env("SQUAD_ROOT", &self.root)
            .env("HOME", &self.root)
            .env("SQUAD_LOAD_MAX", "1000")
            .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
            .env_remove("SQUAD_MACHINE")
            .env_remove("SQUAD_TICK_SEC")
            .env_remove("SQUAD_FORGE_COMMAND")
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn worker(&self, key: &str) -> String {
        fs::read_to_string(
            self.root
                .join(format!(".claude/squad/p/workers/{key}.json")),
        )
        .unwrap()
    }

    fn sha7(&self) -> &str {
        &self.sha[..7]
    }

    fn assert_held(&self, out: &str, why: &str) {
        assert_eq!(out, "", "{why}: nothing starts and nothing ships");
        let k = self.worker("k");
        assert!(
            k.contains(r#""status": "queued""#) && k.contains(r#""hold": "main""#),
            "{why}: {k}"
        );
        let h = self.worker("h");
        assert!(
            h.contains("waits_main") && !h.contains("mr_url"),
            "{why}: {h}"
        );
        assert!(!self.root.join("runs/t-9").exists(), "{why}");
    }
}

const RELEASED: &str = "h: main is green again, shipped t-9 (https://forge/mr/9)\nstarted k (r)\n";

#[test]
fn a_main_with_no_row_for_its_current_sha_holds_cards_and_runs() {
    let s = Squad::with_queued_card_and_held_run("moved", "k");
    s.rows(&[(OLD, true)]);
    let o = s.watch();
    s.assert_held(&o, "moved off a red main");
    let k = s.worker("k");
    let want = format!("main {} not judged yet", s.sha7());
    assert!(k.contains(&want), "{want}: {k}");
}

#[test]
fn a_green_row_for_the_current_sha_starts_cards_and_ships_runs() {
    let s = Squad::with_queued_card_and_held_run("green", "k");
    s.rows(&[(OLD, true), ("", false)]);
    assert_eq!(s.watch(), RELEASED);
}

#[test]
fn a_red_row_for_the_current_sha_still_holds() {
    let s = Squad::with_queued_card_and_held_run("red", "k");
    s.rows(&[(OLD, false), ("", true)]);
    let o = s.watch();
    s.assert_held(&o, "red now");
    let k = s.worker("k");
    let want = format!("main red at {}", s.sha7());
    assert!(k.contains(&want), "{want}: {k}");
}

#[test]
fn a_fix_main_card_of_the_repo_is_never_held_by_an_unjudged_main() {
    let s = Squad::with_queued_card_and_held_run("fix", "fix-main-r-0000000");
    s.rows(&[(OLD, true)]);
    let o = s.watch();
    assert!(o.starts_with("started fix-main-r-0000000 (r)\n"), "{o}");
    assert!(!s.worker("fix-main-r-0000000").contains("not judged"));
}

#[test]
fn a_red_or_green_row_for_an_older_sha_does_not_judge_the_current_sha() {
    for red in [true, false] {
        let s = Squad::with_queued_card_and_held_run(&format!("older-{red}"), "k");
        s.rows(&[(OLD, red)]);
        let o = s.watch();
        s.assert_held(&o, &format!("older red={red}"));
        assert!(s.worker("k").contains("not judged yet"), "red={red}");
    }
}

#[test]
fn a_repo_with_no_main_health_rows_file_starts_its_cards() {
    let s = Squad::with_queued_card_and_held_run("no-rows", "k");
    let o = s.watch();
    assert!(o.starts_with("started k (r)\n"), "{o}");
    assert!(!s.worker("k").contains("hold"), "{}", s.worker("k"));
}

#[test]
fn a_main_rolled_back_to_a_green_judged_sha_starts_cards_and_ships_runs() {
    let s = Squad::with_queued_card_and_held_run("rollback", "k");
    s.rows(&[("", false), (OLD, true)]);
    assert_eq!(s.watch(), RELEASED);
}

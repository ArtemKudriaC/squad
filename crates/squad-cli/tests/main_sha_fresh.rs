use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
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
    seed: PathBuf,
    clone: PathBuf,
    old: String,
}

impl Squad {
    fn with_a_cloned_repo_a_queued_card_and_a_held_run(name: &str, key: &str) -> Squad {
        let root = std::env::temp_dir().join(format!("squad-fresh-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let s = root.join(".claude/squad/p");
        for d in ["workers", "cards", "batches", "applied"] {
            fs::create_dir_all(s.join(d)).unwrap();
        }
        fs::create_dir_all(root.join("repos/r")).unwrap();
        let rel = format!("{}/repo-r", root.file_name().unwrap().to_string_lossy());
        fs::write(root.join("repos/r/PATH"), format!("{rel}\n")).unwrap();

        let remote = root.join("remote.git");
        let seed = root.join("seed");
        fs::create_dir_all(&remote).unwrap();
        fs::create_dir_all(&seed).unwrap();
        git(&remote, &["init", "-q", "--bare"]);
        git(&seed, &["init", "-q"]);
        git(&seed, &["commit", "-q", "--allow-empty", "-m", "old"]);
        git(
            &seed,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&seed, &["push", "-q", "origin", "HEAD:main"]);
        git(&root, &["clone", "-q", remote.to_str().unwrap(), "repo-r"]);
        let clone = root.join("repo-r");
        let old = git(&clone, &["rev-parse", "origin/main"]);

        let runner = root.join("runner");
        fs::write(
            &runner,
            "#!/bin/sh\n[ \"$1\" = --then-ship ] && mkdir -p \"$2/runs/$4\" && echo '{\"mr_url\": \"https://forge/mr/9\"}' > \"$2/runs/$4/SHIPPED.json\"\nexit 0\n",
        )
        .unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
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
        Squad {
            root,
            seed,
            clone,
            old,
        }
    }

    fn merge_on_the_remote_after_the_last_fetch(&self) -> String {
        git(&self.seed, &["commit", "-q", "--allow-empty", "-m", "new"]);
        git(&self.seed, &["push", "-q", "origin", "HEAD:main"]);
        git(&self.seed, &["rev-parse", "HEAD"])
    }

    fn break_the_remote(&self) {
        let gone = self.root.join("gone.git");
        git(
            &self.clone,
            &["remote", "set-url", "origin", gone.to_str().unwrap()],
        );
    }

    fn rows(&self, rows: &[(&str, bool)]) {
        let d = self.root.join("runs/.main-health");
        fs::create_dir_all(&d).unwrap();
        let text: String = rows
            .iter()
            .map(|(sha, red)| format!("{{\"repo\": \"r\", \"sha\": \"{sha}\", \"red\": {red}}}\n"))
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

    fn assert_held(&self, out: &str, want: &str) {
        assert_eq!(out, "", "{want}: nothing starts and nothing ships");
        let k = self.worker("k");
        assert!(
            k.contains(r#""status": "queued""#) && k.contains(r#""hold": "main""#),
            "{want}: {k}"
        );
        assert!(k.contains(want), "{want}: {k}");
        let h = self.worker("h");
        assert!(
            h.contains("waits_main") && !h.contains("mr_url"),
            "{want}: {h}"
        );
        assert!(!self.root.join("runs/t-9").exists(), "{want}");
    }
}

#[test]
fn a_merge_after_the_last_fetch_holds_cards_on_the_new_main_even_when_the_old_main_is_green() {
    let s = Squad::with_a_cloned_repo_a_queued_card_and_a_held_run("moved", "k");
    let new = s.merge_on_the_remote_after_the_last_fetch();
    s.rows(&[(&s.old, false)]);
    let o = s.watch();
    s.assert_held(&o, &format!("main {} not judged yet", &new[..7]));
    assert_eq!(
        git(&s.clone, &["rev-parse", "origin/main"]),
        new,
        "the tick fetches origin/main before it decides"
    );
}

#[test]
fn a_green_row_for_the_new_main_starts_the_card_and_ships_the_held_run() {
    let s = Squad::with_a_cloned_repo_a_queued_card_and_a_held_run("green", "k");
    let new = s.merge_on_the_remote_after_the_last_fetch();
    s.rows(&[(&s.old, false), (&new, false)]);
    assert_eq!(
        s.watch(),
        "h: main is green again, shipped t-9 (https://forge/mr/9)\nstarted k (r)\n"
    );
}

#[test]
fn a_failed_fetch_holds_cards_as_main_unknown_and_never_uses_the_cached_sha() {
    let s = Squad::with_a_cloned_repo_a_queued_card_and_a_held_run("fetch-fails", "k");
    s.rows(&[(&s.old, false)]);
    s.break_the_remote();
    let o = s.watch();
    s.assert_held(&o, "main unknown: fetch failed");
}

#[test]
fn a_fix_main_card_of_the_repo_is_never_held_by_a_moved_or_unknown_main() {
    let key = "fix-main-r-0000000";
    let moved = Squad::with_a_cloned_repo_a_queued_card_and_a_held_run("fix-moved", key);
    moved.merge_on_the_remote_after_the_last_fetch();
    moved.rows(&[(&moved.old, true)]);
    let o = moved.watch();
    assert!(o.starts_with(&format!("started {key} (r)\n")), "{o}");

    let unknown = Squad::with_a_cloned_repo_a_queued_card_and_a_held_run("fix-unknown", key);
    unknown.rows(&[(&unknown.old, true)]);
    unknown.break_the_remote();
    let o = unknown.watch();
    assert!(o.starts_with(&format!("started {key} (r)\n")), "{o}");
    assert!(!unknown.worker(key).contains("main unknown"));
}

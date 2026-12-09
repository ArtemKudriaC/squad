use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const NOW: &str = "2026-12-05T13:00:00Z";
const SQUAD_YAML: &str = "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [/usr/bin/true]\n  starts:\n    perWeek: 1\n";
const BAD: &str = r#"{"key": "bad", "repo": "app", "status": "unmet", "reason": "", "task_id": "r-1", "attempt": 2, "started": "2026-12-05T11:00:00Z"}"#;

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn batch_with_a_held_card(name: &str, hold: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-week-batch-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    let root = fs::canonicalize(d).unwrap();
    put(
        &root,
        "machine.yaml",
        &format!(
            "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n  coordinator:\n    command: [{}]\n",
            root.join("bin/coord").display()
        ),
    );
    put(&root, "bin/coord", "#!/bin/sh\nexit 0\n");
    fs::set_permissions(root.join("bin/coord"), fs::Permissions::from_mode(0o755)).unwrap();
    put(
        &root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: app\n",
    );
    put(&root, ".claude/squad/p/squad.yaml", SQUAD_YAML);
    put(&root, ".claude/squad/p/applied/squad.yaml", SQUAD_YAML);
    put(
        &root,
        ".claude/squad/p/queue.json",
        r#"[{"project": "p", "key": "held", "priority": 0, "queued_at": "2026-12-05T12:00:00Z"}]"#,
    );
    let held = format!(
        r#"{{"key": "held", "repo": "app", "status": "queued", "hold": "{hold}", "reason": "r", "queued_at": "2026-12-05T12:00:00Z"}}"#
    );
    for (key, json) in [("bad", BAD.to_string()), ("held", held)] {
        put(&root, &format!(".claude/squad/p/workers/{key}.json"), &json);
        put(
            &root,
            &format!(".claude/squad/p/cards/{key}.md"),
            &format!("---\ntitle: {key}\nrepo: app\n---\n{key}\n"),
        );
    }
    put(
        &root,
        ".claude/squad/p/batches/1.json",
        "{\"id\": 1, \"started\": \"2026-12-05T12:00:00Z\", \"keys\": [\"bad\", \"held\"], \"finished\": null, \"report\": null}",
    );
    root
}

fn watch_and_list_wakes(root: &Path) -> Vec<String> {
    let o = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["watch", "p"])
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_MACHINE", root.join("machine.yaml"))
        .env("SQUAD_NOW", NOW)
        .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
        .env("TZ", "UTC")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_FORGE_COMMAND")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
    fs::read_dir(root.join(".claude/squad/p/inbox"))
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.contains("-batch-"))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_batch_ends_and_wakes_the_lead_while_a_card_waits_on_the_weekly_cap() {
    let root = batch_with_a_held_card("week", "week");
    assert_eq!(watch_and_list_wakes(&root).len(), 1);
    let held = fs::read_to_string(root.join(".claude/squad/p/workers/held.json")).unwrap();
    assert!(held.contains("\"hold\": \"week\""), "{held}");
}

#[test]
fn squad_run_holds_a_card_at_the_weekly_cap_and_starts_a_fix_main_card() {
    let root = batch_with_a_held_card("run", "week");
    put(
        &root,
        ".claude/squad/p/cards/fix-main-app-abc.md",
        "---\ntitle: fix\nrepo: app\nkind: fix-main\n---\nfix\n",
    );
    let run = |key: &str| {
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(["run", "p", key])
            .current_dir(&root)
            .env("HOME", &root)
            .env("PATH", "/usr/bin:/bin")
            .env("SQUAD_ROOT", &root)
            .env("SQUAD_MACHINE", root.join("machine.yaml"))
            .env("SQUAD_NOW", NOW)
            .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
            .env("TZ", "UTC")
            .env_remove("SQUAD_PROJECT")
            .env_remove("SQUAD_KEY")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CLAUDE_JOB_DIR")
            .env_remove("SQUAD_FORGE_COMMAND")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    let held = run("held");
    assert!(
        held.contains("waiting held: 1 of 1 card runs started in the last 7 days"),
        "{held}"
    );
    let fix = run("fix-main-app-abc");
    assert!(fix.contains("started fix-main-app-abc"), "{fix}");
}

fn alive(pid: &str) -> bool {
    Command::new("/bin/kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_tied_watcher_ends_with_the_process_that_started_it() {
    // The held card keeps the watch loop busy for 7 days: untied, it outlived the test (2026-12-09, dozens left).
    let root = batch_with_a_held_card("tied", "week");
    put(
        &root,
        ".claude/squad/p/cards/fix-main-app-abc.md",
        "---\ntitle: fix\nrepo: app\nkind: fix-main\n---\nfix\n",
    );
    let o = Command::new("/bin/sh")
        .args([
            "-c",
            "\"$0\" run p fix-main-app-abc > /dev/null; true",
            env!("CARGO_BIN_EXE_squad"),
        ])
        .current_dir(&root)
        .env("HOME", &root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", &root)
        .env("SQUAD_MACHINE", root.join("machine.yaml"))
        .env("SQUAD_NOW", NOW)
        .env("SQUAD_MAIN_HEALTH", "/usr/bin/true")
        .env("SQUAD_WATCH_TIED", "1")
        .env("TZ", "UTC")
        .env_remove("SQUAD_WATCH_UNTIL_PID")
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CLAUDE_JOB_DIR")
        .env_remove("SQUAD_FORGE_COMMAND")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let pid = fs::read_to_string(root.join(".claude/squad/p/watch.pid")).unwrap();
    let pid = pid.trim().to_string();
    let gone = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(100));
        !alive(&pid)
    });
    if !gone {
        let _ = Command::new("/bin/kill").arg(&pid).status();
    }
    assert!(
        gone,
        "watcher {pid} outlived the shell that started it by 10 s"
    );
}

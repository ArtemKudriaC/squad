use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad/p").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn status(root: &Path) {
    status_at(root, "2026-12-03T12:00:00Z");
}

fn status_at(root: &Path, now: &str) {
    let o = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["status", "p", "--json"])
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_NOW", now)
        .env("LAUNCH_AGENTS_DIR", root.join("agents"))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

#[test]
fn a_second_status_does_not_rewrite_the_unchanged_sync_file() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("squad-status-norewrite-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    put(&root, "SQUAD.md", "# squad: p\n\nrepos: r\n");
    for k in ["a", "b"] {
        put(
            &root,
            &format!("cards/{k}.md"),
            &format!("---\ntitle: {k}\nrepo: r\n---\nbody\n"),
        );
        put(
            &root,
            &format!("workers/{k}.json"),
            &format!("{{\"key\": \"{k}\", \"status\": \"done\", \"mr_url\": \"https://example.org/mr/{k}\"}}"),
        );
    }
    let sync = root.join(".claude/squad/p/journal-sync.json");
    status(&root);
    let first = fs::metadata(&sync).unwrap();
    let bytes = fs::read(&sync).unwrap();
    status(&root);
    let second = fs::metadata(&sync).unwrap();
    let again = fs::read(&sync).unwrap();
    let _ = fs::remove_dir_all(&root);
    assert!(
        String::from_utf8_lossy(&bytes).contains("\"a\""),
        "the first status records the workers"
    );
    assert_eq!(bytes, again);
    assert_eq!(
        (first.ino(), first.mtime_nsec()),
        (second.ino(), second.mtime_nsec()),
        "an unchanged file is rewritten"
    );
}

#[test]
fn an_unchanged_worker_takes_no_lock_on_the_sync_file() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("squad-status-nolock-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    put(&root, "SQUAD.md", "# squad: p\n\nrepos: r\n");
    for k in ["a", "b"] {
        put(
            &root,
            &format!("cards/{k}.md"),
            &format!("---\ntitle: {k}\nrepo: r\n---\nbody\n"),
        );
        put(
            &root,
            &format!("workers/{k}.json"),
            &format!("{{\"key\": \"{k}\", \"status\": \"done\"}}"),
        );
    }
    let lock = root.join(".claude/squad/p/journal-sync.json.lock");
    status(&root);
    assert!(
        lock.exists(),
        "the first status records the workers under the lock"
    );
    fs::remove_file(&lock).unwrap();
    status(&root);
    let taken = lock.exists();
    let _ = fs::remove_dir_all(&root);
    assert!(!taken, "an unchanged status took the lock");
}

#[test]
fn a_later_status_does_not_rewrite_state_json_when_only_updated_changed() {
    let root: PathBuf = std::env::temp_dir().join(format!(
        "squad-status-norewrite-state-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    put(&root, "SQUAD.md", "# squad: p\n\nrepos: r\n");
    put(&root, "cards/a.md", "---\ntitle: a\nrepo: r\n---\nbody\n");
    let state = root.join(".claude/squad/p/state.json");
    status_at(&root, "2026-12-03T12:00:00Z");
    let first = fs::metadata(&state).unwrap();
    let bytes = fs::read(&state).unwrap();
    status_at(&root, "2026-12-03T12:00:09Z");
    let second = fs::metadata(&state).unwrap();
    let again = fs::read(&state).unwrap();
    put(&root, "cards/b.md", "---\ntitle: b\nrepo: r\n---\nbody\n");
    status_at(&root, "2026-12-03T12:00:19Z");
    let changed = fs::read_to_string(&state).unwrap();
    let _ = fs::remove_dir_all(&root);
    assert!(String::from_utf8_lossy(&bytes).contains("2026-12-03T12:00:00Z"));
    assert_eq!(bytes, again);
    assert_eq!(
        (first.ino(), first.mtime_nsec()),
        (second.ino(), second.mtime_nsec()),
        "state.json is rewritten for a new updated time alone"
    );
    assert!(
        changed.contains("2026-12-03T12:00:19Z") && changed.contains("\"b\""),
        "a real change is still written: {changed}"
    );
}

use squad_adapters::FileStore;
use squad_core::fence::{put, read, FenceError, Want};
use squad_core::json::Value;
use squad_core::Store;
use std::fs::{self, File, TryLockError};
use std::path::PathBuf;
use std::process::Command;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-store-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn write_is_atomic_in_the_same_dir_and_leaves_no_tmp() {
    let dir = tmp("write");
    let s = FileStore::new(dir.clone());
    s.write("p/leases/k.json", b"one").unwrap();
    s.write("p/leases/k.json", b"two").unwrap();
    assert_eq!(fs::read(dir.join("p/leases/k.json")).unwrap(), b"two");
    let names: Vec<String> = fs::read_dir(dir.join("p/leases"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["k.json"]);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_lock_is_a_flock_on_the_record_lock_file() {
    let dir = tmp("lock");
    let s = FileStore::new(dir.clone());
    let held = s.lock("p/workers/k.json").unwrap();
    let other = File::options()
        .append(true)
        .open(dir.join("p/workers/k.json.lock"))
        .unwrap();
    assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
    drop(held);
    other.try_lock().unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn take_moves_the_file_away_and_returns_it_once() {
    let dir = tmp("take");
    let s = FileStore::new(dir.clone());
    assert_eq!(s.take("p/news/k.md").unwrap(), None);
    s.write("p/news/k.md", b"words").unwrap();
    assert_eq!(s.take("p/news/k.md").unwrap(), Some(b"words".to_vec()));
    assert_eq!(s.take("p/news/k.md").unwrap(), None);
    assert_eq!(fs::read_dir(dir.join("p/news")).unwrap().count(), 0);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_take_that_cannot_read_puts_the_news_back() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("take-unreadable");
    let s = FileStore::new(dir.clone());
    s.write("p/news/k.md", b"words").unwrap();
    let news = dir.join("p/news/k.md");
    fs::set_permissions(&news, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&news).is_ok() {
        return eprintln!("skipped: this user reads a mode 000 file (root)");
    }
    assert!(s.take("p/news/k.md").is_err());
    let names: Vec<String> = fs::read_dir(dir.join("p/news"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["k.md"]);
    fs::set_permissions(&news, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(s.take("p/news/k.md").unwrap(), Some(b"words".to_vec()));
    fs::remove_dir_all(&dir).unwrap();
}

const ROUNDS: i64 = 60;

fn bump(dir: PathBuf) {
    let s = FileStore::new(dir);
    let mut done = 0;
    while done < ROUNDS {
        let mut rec = read(&s, "p/workers/k.json");
        let n = rec.get("n").cloned().unwrap();
        let next = n.as_f64().unwrap() as i64 + 1;
        rec.set("n", Value::int(next));
        match put(&s, "p/workers/k.json", rec, &[("n", Want::Is(n))]) {
            Ok(_) => done += 1,
            Err(FenceError::Refused(_)) => {}
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn two_processes_writing_one_record_never_lose_an_update() {
    if let Some(dir) = std::env::var_os("SQUAD_STORE_CHILD") {
        return bump(dir.into());
    }
    let dir = tmp("race");
    let s = FileStore::new(dir.clone());
    s.write(
        "p/workers/k.json",
        b"{\"key\": \"k\", \"status\": \"running\", \"n\": 0}",
    )
    .unwrap();
    let kids: Vec<_> = (0..2)
        .map(|_| {
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "two_processes_writing_one_record_never_lose_an_update",
                    "--quiet",
                ])
                .env("SQUAD_STORE_CHILD", &dir)
                .spawn()
                .unwrap()
        })
        .collect();
    for mut k in kids {
        assert!(k.wait().unwrap().success());
    }
    let rec = read(&s, "p/workers/k.json");
    assert_eq!(rec.get("n"), Some(&Value::int(2 * ROUNDS)));
    assert_eq!(rec.get("status"), Some(&Value::str("running")));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_chiefs_files_and_a_review_cache_are_owner_only() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tmp("private");
    let s = FileStore::new(dir.clone());
    s.write("chief/drafts/d1.json", b"x").unwrap();
    s.write("app/reviews/k.json", b"x").unwrap();
    s.write("app/leases/k.json", b"x").unwrap();
    let mode = |p: &str| fs::metadata(dir.join(p)).unwrap().permissions().mode() & 0o777;
    for d in ["chief", "chief/drafts", "app/reviews"] {
        assert_eq!(mode(d), 0o700, "{d}");
    }
    for f in ["chief/drafts/d1.json", "app/reviews/k.json"] {
        assert_eq!(mode(f), 0o600, "{f}");
    }
    assert_ne!(
        mode("app/leases/k.json"),
        0o600,
        "other state keeps its mode"
    );
    fs::remove_dir_all(&dir).unwrap();
}

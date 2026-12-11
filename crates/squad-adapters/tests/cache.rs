use squad_adapters::cache::CachedStore;
use squad_core::json::parse;
use squad_core::Store;
use std::fs;
use std::io::ErrorKind;
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-cache-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_read_is_served_from_the_cache_until_this_store_changes_the_path() {
    let dir = tmp("read");
    let s = CachedStore::new(dir.clone());
    fs::create_dir_all(dir.join("p")).unwrap();
    fs::write(dir.join("p/a.json"), b"one").unwrap();
    assert_eq!(s.read("p/a.json").unwrap(), b"one");
    fs::write(dir.join("p/a.json"), b"two").unwrap();
    assert_eq!(
        s.read("p/a.json").unwrap(),
        b"one",
        "the second read hits disk"
    );
    s.write("p/a.json", b"three").unwrap();
    assert_eq!(s.read("p/a.json").unwrap(), b"three");
    assert_eq!(s.take("p/a.json").unwrap().unwrap(), b"three");
    assert_eq!(s.read("p/a.json").unwrap_err().kind(), ErrorKind::NotFound);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_missing_file_stays_missing_and_a_write_makes_it_appear() {
    let dir = tmp("missing");
    let s = CachedStore::new(dir.clone());
    assert_eq!(s.read("p/a").unwrap_err().kind(), ErrorKind::NotFound);
    fs::create_dir_all(dir.join("p")).unwrap();
    fs::write(dir.join("p/a"), b"x").unwrap();
    assert_eq!(s.read("p/a").unwrap_err().kind(), ErrorKind::NotFound);
    s.write("p/a", b"y").unwrap();
    assert_eq!(s.read("p/a").unwrap(), b"y");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_change_drops_the_listings_and_the_directory_answers() {
    let dir = tmp("list");
    let s = CachedStore::new(dir.clone());
    assert!(s.list("p").unwrap().is_empty());
    assert!(!s.is_dir("p"));
    s.write("p/a", b"1").unwrap();
    assert_eq!(s.list("p").unwrap(), vec!["a".to_string()]);
    assert!(s.is_dir("p"));
    s.take("p/a").unwrap();
    assert!(s.list("p").unwrap().is_empty());
    s.append("p/log", &mut |_| b"x".to_vec()).unwrap();
    assert_eq!(s.read("p/log").unwrap(), b"x");
    s.append("p/log", &mut |have| {
        assert_eq!(have, b"x");
        b"y".to_vec()
    })
    .unwrap();
    assert_eq!(s.read("p/log").unwrap(), b"xy");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn taking_a_lock_forgets_what_was_read_before_it() {
    let dir = tmp("lock");
    let s = CachedStore::new(dir.clone());
    fs::create_dir_all(dir.join("p")).unwrap();
    fs::write(dir.join("p/a.json"), b"one").unwrap();
    assert_eq!(s.read("p/a.json").unwrap(), b"one");
    fs::write(dir.join("p/a.json"), b"two").unwrap();
    let _held = s.lock("p/a.json").unwrap();
    assert_eq!(s.read("p/a.json").unwrap(), b"two");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn json_strings_with_plain_runs_escapes_and_bad_bytes_parse_as_before() {
    let v = parse("{\"a\": \"x\\ny\\u00e9z\", \"b\": \"caf\u{e9} \u{1f600}\"}").unwrap();
    assert_eq!(v.get("a").and_then(|a| a.as_str()), Some("x\nyéz"));
    assert_eq!(v.get("b").and_then(|a| a.as_str()), Some("café \u{1f600}"));
    assert!(parse("\"a\u{1}b\"").is_err());
    assert!(parse("\"abc").is_err());
}

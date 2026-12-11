use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGx3ZVh2bGZxUWJrSmZ5T1lXcUtBZ2hNd0pKcmhQ";
const OTHER: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIHRoaXNpc2Fub3RoZXJrZXlmb3J0ZXN0aW5nb25seQ";

fn home(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-devices-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn run(home: &Path, args: &[&str], extra: &[&str]) -> Output {
    run_bin(home, env!("CARGO_BIN_EXE_squad"), args, extra)
}

fn run_bin(home: &Path, bin: &str, args: &[&str], extra: &[&str]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let t = home.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    fs::write(t.join("in"), "").unwrap();
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" <\"$T/in\" >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .arg(format!("SQUAD_ROOT={}", home.display()))
        .arg(format!("HOME={}", home.display()))
        .arg("SQUAD_NOW=2026-12-03T12:00:00Z")
        .args(extra)
        .arg(bin)
        .args(args)
        .env_clear()
        .env("T", &t)
        .env("PATH", "/usr/bin:/bin")
        .status()
        .unwrap();
    assert!(started.success());
    let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !t.join("rc").is_file() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let code: i32 = fs::read_to_string(t.join("rc"))
        .unwrap_or_default()
        .trim()
        .parse()
        .unwrap_or(255);
    Output {
        status: std::process::ExitStatus::from_raw(code << 8),
        stdout: fs::read(t.join("out")).unwrap_or_default(),
        stderr: fs::read(t.join("err")).unwrap_or_default(),
    }
}

fn squad(home: &Path, args: &[&str]) -> Output {
    run(home, args, &[])
}

fn as_agent(home: &Path, args: &[&str]) -> Output {
    run(home, args, &["CLAUDECODE=1"])
}

fn keys(home: &Path) -> Vec<u8> {
    fs::read(home.join(".ssh/authorized_keys")).unwrap_or_default()
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn exe() -> String {
    fs::canonicalize(env!("CARGO_BIN_EXE_squad"))
        .unwrap()
        .display()
        .to_string()
}

fn line(name: &str, key: &str) -> String {
    format!(
        "restrict,command=\"{} remote-serve --device {name}\" ssh-ed25519 {key} squad-device:{name}\n",
        exe()
    )
}

fn key_arg(key: &str) -> String {
    format!("ssh-ed25519 {key}")
}

#[test]
fn add_creates_the_ssh_folder_and_file_private_and_writes_one_forced_command_line() {
    let h = home("add");
    let o = squad(&h, &["devices", "add", "laptop", &key_arg(KEY)]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(mode(&h.join(".ssh")), 0o700);
    assert_eq!(mode(&h.join(".ssh/authorized_keys")), 0o600);
    assert_eq!(
        String::from_utf8(keys(&h)).unwrap(),
        line("laptop", KEY),
        "one line, the absolute path of the running binary, restrict, the tag"
    );
    let mut names: Vec<String> = fs::read_dir(h.join(".ssh"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["authorized_keys", "authorized_keys.lock"]);
}

#[test]
fn a_trailing_comment_is_dropped_and_the_key_may_arrive_as_separate_words() {
    let h = home("comment");
    let with_comment = format!("ssh-ed25519 {KEY} me@laptop \"quoted\"");
    assert!(squad(&h, &["devices", "add", "a", &with_comment])
        .status
        .success());
    assert_eq!(String::from_utf8(keys(&h)).unwrap(), line("a", KEY));
    let o = squad(&h, &["devices", "add", "b", "ssh-ed25519", OTHER, "note"]);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(
        String::from_utf8(keys(&h)).unwrap(),
        line("a", KEY) + &line("b", OTHER)
    );
}

#[test]
fn other_lines_survive_byte_for_byte_through_add_replace_and_rm() {
    let h = home("bytes");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    let mut before: Vec<u8> = b"# my own keys\nssh-rsa AAAAB3Nza me@home\r\n".to_vec();
    before.extend_from_slice(b"from=\"10.0.0.1\" ssh-ed25519 AAAAxyz \xff\xfe odd bytes\n\n  \n");
    fs::write(h.join(".ssh/authorized_keys"), &before).unwrap();
    assert!(squad(&h, &["devices", "add", "one", &key_arg(KEY)])
        .status
        .success());
    assert!(squad(&h, &["devices", "add", "two", &key_arg(OTHER)])
        .status
        .success());
    let mut want = before.clone();
    want.extend_from_slice(line("one", KEY).as_bytes());
    want.extend_from_slice(line("two", OTHER).as_bytes());
    assert_eq!(keys(&h), want);
    assert!(squad(&h, &["devices", "add", "one", &key_arg(OTHER)])
        .status
        .success());
    let mut replaced = before.clone();
    replaced.extend_from_slice(line("one", OTHER).as_bytes());
    replaced.extend_from_slice(line("two", OTHER).as_bytes());
    assert_eq!(keys(&h), replaced, "an existing name is replaced in place");
    assert!(squad(&h, &["devices", "rm", "one"]).status.success());
    assert!(squad(&h, &["devices", "rm", "two"]).status.success());
    assert_eq!(keys(&h), before);
    assert_eq!(mode(&h.join(".ssh/authorized_keys")), 0o600);
}

#[test]
fn a_last_line_without_a_newline_gets_one_before_the_new_line() {
    let h = home("nonl");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    fs::write(h.join(".ssh/authorized_keys"), "ssh-rsa AAAAB3Nza me").unwrap();
    assert!(squad(&h, &["devices", "add", "x", &key_arg(KEY)])
        .status
        .success());
    assert_eq!(
        String::from_utf8(keys(&h)).unwrap(),
        format!("ssh-rsa AAAAB3Nza me\n{}", line("x", KEY))
    );
}

#[test]
fn a_hand_written_line_that_only_mentions_a_device_name_is_not_touched() {
    let h = home("lookalike");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    let theirs = "ssh-ed25519 AAAAother squad-device:laptop squad-device:x extra\n";
    fs::write(h.join(".ssh/authorized_keys"), theirs).unwrap();
    assert!(squad(&h, &["devices", "add", "laptop", &key_arg(KEY)])
        .status
        .success());
    assert!(squad(&h, &["devices", "rm", "laptop"]).status.success());
    assert_eq!(String::from_utf8(keys(&h)).unwrap(), theirs);
}

#[test]
fn rm_of_an_unknown_name_exits_1_and_changes_nothing() {
    let h = home("rmnone");
    assert!(squad(&h, &["devices", "add", "a", &key_arg(KEY)])
        .status
        .success());
    let before = keys(&h);
    let o = squad(&h, &["devices", "rm", "b"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(stderr(&o).contains("no device named b"), "{}", stderr(&o));
    assert_eq!(keys(&h), before);
}

#[test]
fn a_bad_name_is_refused_with_a_reason_and_the_file_is_unchanged() {
    let h = home("badname");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    let before = b"ssh-rsa AAAAB3Nza me\n".to_vec();
    fs::write(h.join(".ssh/authorized_keys"), &before).unwrap();
    let long = "a".repeat(33);
    for name in [
        "", "Upper", "a b", "a\"b", "a,b", "a\nb", "a\tb", "a/b", "../x", "a_b", "a:b", "é", &long,
        "a;b", "a'b", "a\\b",
    ] {
        let o = squad(&h, &["devices", "add", name, &key_arg(KEY)]);
        assert_eq!(o.status.code(), Some(1), "{name:?}: {}", stderr(&o));
        assert!(
            stderr(&o).contains("the name is"),
            "{name:?}: {}",
            stderr(&o)
        );
        assert_eq!(keys(&h), before, "{name:?}");
    }
    let longest = "a".repeat(32);
    assert!(squad(&h, &["devices", "add", &longest, &key_arg(KEY)])
        .status
        .success());
}

#[test]
fn a_bad_key_is_refused_with_a_reason_and_the_file_is_unchanged() {
    let h = home("badkey");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    let before = b"ssh-rsa AAAAB3Nza me\n".to_vec();
    fs::write(h.join(".ssh/authorized_keys"), &before).unwrap();
    let cases = [
        String::new(),
        "ssh-ed25519".to_string(),
        format!("ssh-rsa {KEY}"),
        format!("ecdsa-sha2-nistp256 {KEY}"),
        KEY.to_string(),
        format!("ssh-ed25519 {KEY}\""),
        format!("ssh-ed25519 {KEY}\" command=\"touch x"),
        "ssh-ed25519 AAAA\"BBBBCCCCDDDDEEEEFFFFGGGG".to_string(),
        format!("ssh-ed25519 {KEY},x"),
        format!("ssh-ed25519 {KEY}\\"),
        format!("ssh-ed25519 {KEY}\nssh-ed25519 {OTHER}"),
        format!("ssh-ed25519 {KEY}\rx"),
        format!("ssh-ed25519\t{KEY}"),
        format!("ssh-ed25519 {}\n{}", &KEY[..10], &KEY[10..]),
        "ssh-ed25519 short".to_string(),
        format!("ssh-ed25519 {}", "A".repeat(200)),
        format!("command=\"touch x\" ssh-ed25519 {KEY}"),
        format!("restrict ssh-ed25519 {KEY}"),
        format!("ssh-ed25519 {KEY} \n# comment with newline"),
    ];
    for key in &cases {
        let o = squad(&h, &["devices", "add", "dev", key]);
        assert_eq!(o.status.code(), Some(1), "{key:?}: {}", stderr(&o));
        assert!(stderr(&o).contains("the key"), "{key:?}: {}", stderr(&o));
        assert_eq!(keys(&h), before, "{key:?}");
    }
}

#[test]
fn an_agent_may_not_add_or_remove_a_device_and_the_file_stays_as_it_was() {
    let h = home("agent");
    assert!(squad(&h, &["devices", "add", "mine", &key_arg(KEY)])
        .status
        .success());
    let before = keys(&h);
    let add = as_agent(&h, &["devices", "add", "evil", &key_arg(OTHER)]);
    assert_eq!(add.status.code(), Some(1));
    assert_eq!(
        stderr(&add),
        "squad: devices add: only the owner pairs a device; an agent may not\n"
    );
    let rm = as_agent(&h, &["devices", "rm", "mine"]);
    assert_eq!(rm.status.code(), Some(1));
    assert_eq!(
        stderr(&rm),
        "squad: devices rm: only the owner removes a device; an agent may not\n"
    );
    assert_eq!(keys(&h), before);
    let list = as_agent(&h, &["devices"]);
    assert!(list.status.success(), "{}", stderr(&list));
}

#[test]
fn the_list_shows_names_and_the_last_call_in_text_and_json() {
    let h = home("list");
    let none = squad(&h, &["devices"]);
    assert!(none.status.success());
    assert_eq!(stdout(&none), "no devices paired\n");
    assert_eq!(
        stdout(&squad(&h, &["devices", "--json"])),
        "{\"devices\": []}\n"
    );
    for (n, k) in [("laptop", KEY), ("phone", OTHER)] {
        assert!(squad(&h, &["devices", "add", n, &key_arg(k)])
            .status
            .success());
    }
    fs::create_dir_all(h.join(".config/squad/devices")).unwrap();
    fs::write(
        h.join(".config/squad/devices/laptop"),
        "2026-12-03T10:00:00Z\n",
    )
    .unwrap();
    assert_eq!(
        stdout(&squad(&h, &["devices"])),
        "laptop\tlast call 2026-12-03T10:00:00Z\nphone\tlast call never\n"
    );
    let v = parse(&stdout(&squad(&h, &["devices", "--json"]))).unwrap();
    let Some(Value::Arr(rows)) = v.get("devices") else {
        panic!("{v:?}")
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].get("name").and_then(Value::as_str), Some("laptop"));
    assert_eq!(
        rows[0].get("lastCall").and_then(Value::as_str),
        Some("2026-12-03T10:00:00Z")
    );
    assert_eq!(rows[1].get("lastCall"), Some(&Value::Null));
    assert!(squad(&h, &["devices", "rm", "laptop"]).status.success());
    assert!(!h.join(".config/squad/devices/laptop").exists());
    assert_eq!(stdout(&squad(&h, &["devices"])), "phone\tlast call never\n");
}

#[test]
fn a_wrong_shape_is_a_usage_error() {
    let h = home("usage");
    for a in [
        vec!["devices", "add"],
        vec!["devices", "add", "x"],
        vec!["devices", "rm"],
        vec!["devices", "rm", "a", "b"],
        vec!["devices", "--bogus"],
        vec!["devices", "list"],
    ] {
        assert_eq!(squad(&h, &a).status.code(), Some(2), "{a:?}");
    }
    assert!(!h.join(".ssh").exists());
}

#[test]
fn a_foreign_line_with_the_tag_is_not_listed_removed_or_replaced() {
    let h = home("foreign");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    let theirs = format!("ssh-ed25519 {OTHER} owner@laptop squad-device:phone\n");
    fs::write(h.join(".ssh/authorized_keys"), &theirs).unwrap();
    assert_eq!(stdout(&squad(&h, &["devices"])), "no devices paired\n");
    let o = squad(&h, &["devices", "rm", "phone"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(keys(&h), theirs.as_bytes());
    assert!(squad(&h, &["devices", "add", "phone", &key_arg(KEY)])
        .status
        .success());
    assert_eq!(
        String::from_utf8(keys(&h)).unwrap(),
        theirs.clone() + &line("phone", KEY)
    );
    assert!(squad(&h, &["devices", "rm", "phone"]).status.success());
    assert_eq!(keys(&h), theirs.as_bytes());
}

#[test]
fn a_binary_path_the_forced_command_cannot_carry_is_refused() {
    let h = home("path");
    let dir = h.join("odd dir");
    fs::create_dir_all(&dir).unwrap();
    let copy = dir.join("squad");
    fs::copy(env!("CARGO_BIN_EXE_squad"), &copy).unwrap();
    let copy = copy.to_str().unwrap().to_string();
    let o = run_bin(&h, &copy, &["devices", "add", "x", &key_arg(KEY)], &[]);
    assert_eq!(o.status.code(), Some(1), "{}", stderr(&o));
    assert!(stderr(&o).contains("odd dir"), "{}", stderr(&o));
    assert!(keys(&h).is_empty());
}

#[test]
fn a_symlinked_authorized_keys_is_written_through_and_stays_a_link() {
    use std::os::unix::fs::symlink;
    let h = home("link");
    fs::create_dir_all(h.join(".ssh")).unwrap();
    fs::create_dir_all(h.join("real")).unwrap();
    let target = h.join("real/keys");
    fs::write(&target, "ssh-rsa AAAAB3Nza me\n").unwrap();
    symlink(&target, h.join(".ssh/authorized_keys")).unwrap();
    assert!(squad(&h, &["devices", "add", "x", &key_arg(KEY)])
        .status
        .success());
    assert!(fs::symlink_metadata(h.join(".ssh/authorized_keys"))
        .unwrap()
        .is_symlink());
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        format!("ssh-rsa AAAAB3Nza me\n{}", line("x", KEY))
    );
    assert!(squad(&h, &["devices", "rm", "x"]).status.success());
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        "ssh-rsa AAAAB3Nza me\n"
    );
    assert!(fs::symlink_metadata(h.join(".ssh/authorized_keys"))
        .unwrap()
        .is_symlink());
}

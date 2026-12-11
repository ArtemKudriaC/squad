use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGx3ZVh2bGZxUWJrSmZ5T1lXcUtBZ2hNd0pKcmhQ";

fn lab(name: &str) -> PathBuf {
    let d = PathBuf::from("/tmp").join(format!("sqp{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("bin")).unwrap();
    let log = d.display();
    let body = format!(
        "for a in \"$@\"; do printf '[%s]\\n' \"$a\"; done >> '{log}/keygen.argv'\necho call >> '{log}/keygen.calls'\n[ -f '{log}/keygen.fail' ] && exit 1\nf=\nprev=\nfor a in \"$@\"; do [ \"$prev\" = -f ] && f=$a; prev=$a; done\nif [ \"$1\" = -y ]; then echo 'ssh-ed25519 {KEY}'; exit 0; fi\nprintf 'PRIVATE\\n' > \"$f\"\nchmod 644 \"$f\"\nprintf 'ssh-ed25519 {KEY} comment\\n' > \"$f.pub\"\necho 'Generating public/private ed25519 key pair.'"
    );
    let f = d.join("bin/ssh-keygen");
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn run(home: &Path, args: &[&str], extra: &[&str]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let t = home.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" </dev/null >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .arg(format!("HOME={}", home.display()))
        .arg(format!("SQUAD_MACHINE={}", home.join("machine.yaml").display()))
        .arg(format!("SQUAD_ROOT={}", home.display()))
        .arg(format!("PATH={}:/usr/bin:/bin", home.join("bin").display()))
        .args(extra)
        .arg(env!("CARGO_BIN_EXE_squad"))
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

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn keygen_calls(home: &Path) -> usize {
    fs::read_to_string(home.join("keygen.calls")).map_or(0, |t| t.lines().count())
}

fn mode(p: &Path) -> u32 {
    fs::metadata(p).unwrap().permissions().mode() & 0o777
}

fn line() -> String {
    format!("squad devices add laptop ssh-ed25519 {KEY}\n")
}

#[test]
fn the_key_is_made_once_with_the_right_modes_and_the_line_is_printed() {
    let h = lab("once");
    let o = run(&h, &["pair", "laptop"], &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), line());
    assert_eq!(text(&o.stderr), "");
    let id = h.join(".config/squad/device_ed25519");
    let want = [
        "-t",
        "ed25519",
        "-N",
        "",
        "-C",
        "",
        "-f",
        &id.display().to_string(),
    ]
    .map(|a| format!("[{a}]\n"))
    .concat();
    assert_eq!(fs::read_to_string(h.join("keygen.argv")).unwrap(), want);
    assert_eq!(mode(&id), 0o600);
    assert_eq!(mode(id.parent().unwrap()), 0o700);

    fs::write(&id, "MINE\n").unwrap();
    let again = run(&h, &["pair", "phone"], &[]);
    assert!(again.status.success(), "{}", text(&again.stderr));
    assert_eq!(
        text(&again.stdout),
        format!("squad devices add phone ssh-ed25519 {KEY}\n")
    );
    assert_eq!(keygen_calls(&h), 1);
    assert_eq!(fs::read_to_string(&id).unwrap(), "MINE\n");
}

#[test]
fn a_key_without_its_public_half_is_read_back_with_ssh_keygen_y_and_not_replaced() {
    let h = lab("nopub");
    assert!(run(&h, &["pair", "laptop"], &[]).status.success());
    let id = h.join(".config/squad/device_ed25519");
    fs::remove_file(h.join(".config/squad/device_ed25519.pub")).unwrap();
    fs::write(&id, "MINE\n").unwrap();
    let o = run(&h, &["pair", "laptop"], &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), line());
    assert_eq!(keygen_calls(&h), 2);
    let log = fs::read_to_string(h.join("keygen.argv")).unwrap();
    assert!(
        log.ends_with(&format!("[-y]\n[-f]\n[{}]\n", id.display())),
        "{log}"
    );
    assert_eq!(fs::read_to_string(&id).unwrap(), "MINE\n");
}

#[test]
fn the_identity_in_machine_yaml_is_used_and_an_existing_folder_keeps_its_mode() {
    let h = lab("identity");
    fs::write(
        h.join("machine.yaml"),
        "apiVersion: squad/v1\nkind: Machine\nspec:\n  remote:\n    host: squad.example.net\n    identity: ~/shared/k\n",
    )
    .unwrap();
    fs::create_dir_all(h.join("shared")).unwrap();
    fs::set_permissions(h.join("shared"), fs::Permissions::from_mode(0o755)).unwrap();
    let o = run(&h, &["pair", "laptop"], &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(mode(&h.join("shared/k")), 0o600);
    assert_eq!(mode(&h.join("shared")), 0o755);
    assert!(!h.join(".config/squad/device_ed25519").exists());
}

#[test]
fn json_gives_the_name_the_public_key_and_the_command() {
    let h = lab("json");
    let o = run(&h, &["pair", "laptop", "--json"], &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let v = parse(&text(&o.stdout)).unwrap();
    assert_eq!(v.get("name"), Some(&Value::str("laptop")));
    assert_eq!(
        v.get("publicKey"),
        Some(&Value::str(&format!("ssh-ed25519 {KEY}")))
    );
    assert_eq!(v.get("command"), Some(&Value::str(line().trim_end())));
}

#[test]
fn the_printed_line_is_accepted_by_devices_add_on_the_server() {
    let h = lab("paste");
    let o = run(&h, &["pair", "laptop"], &[]);
    let out = text(&o.stdout);
    let words: Vec<&str> = out.split_whitespace().collect();
    assert_eq!(&words[..2], ["squad", "devices"]);
    let srv = PathBuf::from("/tmp").join(format!("sqp{}-paste-srv", std::process::id()));
    let _ = fs::remove_dir_all(&srv);
    fs::create_dir_all(&srv).unwrap();
    let o = run(&srv, &words[1..], &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let keys = fs::read_to_string(srv.join(".ssh/authorized_keys")).unwrap();
    assert!(
        keys.contains(&format!("ssh-ed25519 {KEY} squad-device:laptop")),
        "{keys}"
    );
}

#[test]
fn a_bad_name_is_refused_and_no_key_is_made() {
    let h = lab("name");
    let long = "a".repeat(33);
    for name in ["Bad", "", "a b", "a_b", "../x", "x\ny", &long] {
        let o = run(&h, &["pair", name], &[]);
        assert_eq!(o.status.code(), Some(1), "{name:?}");
        assert_eq!(text(&o.stdout), "", "{name:?}");
        assert!(
            text(&o.stderr)
                .starts_with("squad: pair: the name is 1 to 32 characters of a-z, 0-9 and -"),
            "{name:?}: {}",
            text(&o.stderr)
        );
    }
    assert_eq!(keygen_calls(&h), 0);
    assert!(!h.join(".config/squad/device_ed25519").exists());
}

#[test]
fn an_agent_is_refused_and_a_wrong_shape_is_a_usage_error() {
    let h = lab("agent");
    let o = run(&h, &["pair", "laptop"], &["CLAUDECODE=1"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(text(&o.stdout), "");
    assert_eq!(
        text(&o.stderr),
        "squad: pair: only the owner pairs a device; an agent may not\n"
    );
    assert_eq!(keygen_calls(&h), 0);
    assert!(!h.join(".config/squad").exists());
    for args in [
        vec!["pair"],
        vec!["pair", "a", "b"],
        vec!["pair", "a", "--json", "x"],
    ] {
        let o = run(&h, &args, &[]);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert_eq!(text(&o.stderr), "usage: squad pair <name> [--json]\n");
    }
}

#[test]
fn a_key_that_is_not_ed25519_is_not_replaced_and_a_failing_ssh_keygen_is_reported() {
    let h = lab("other");
    let dir = h.join(".config/squad");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("device_ed25519"), "RSA PRIVATE\n").unwrap();
    fs::write(dir.join("device_ed25519.pub"), "ssh-rsa AAAAB3Nza me\n").unwrap();
    let o = run(&h, &["pair", "laptop"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o.stderr).contains("is not an ed25519 key"),
        "{}",
        text(&o.stderr)
    );
    assert_eq!(
        fs::read_to_string(dir.join("device_ed25519")).unwrap(),
        "RSA PRIVATE\n"
    );
    assert_eq!(keygen_calls(&h), 0);

    let bad = lab("fails");
    fs::write(bad.join("keygen.fail"), "").unwrap();
    let o = run(&bad, &["pair", "laptop"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o.stderr).starts_with("squad: pair: ssh-keygen failed"),
        "{}",
        text(&o.stderr)
    );
    assert_eq!(text(&o.stdout), "");
}

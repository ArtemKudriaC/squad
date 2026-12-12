use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGx3ZVh2bGZxUWJrSmZ5T1lXcUtBZ2hNd0pKcmhQ";
const HOST: &str = "squad.example.net";
const REMOTE: &str = "  remote:\n    host: squad.example.net\n    user: squad\n";

fn lab(name: &str) -> PathBuf {
    let d = PathBuf::from("/tmp").join(format!("sqf{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("bin")).unwrap();
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::write(d.join(".claude/squad/p/SQUAD.md"), "# p\n").unwrap();
    let log = d.display();
    stub(
        &d,
        "ssh",
        &format!(
            "echo called >> '{log}/ssh.calls'\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done > '{log}/ssh.argv'\ncat > '{log}/ssh.stdin'\ncat '{log}/ssh.out' 2>/dev/null\ncat '{log}/ssh.err' >&2 2>/dev/null\nrc=0\n[ -f '{log}/ssh.rc' ] && rc=$(cat '{log}/ssh.rc')\nexit $rc"
        ),
    );
    machine(&d, REMOTE);
    d
}

fn stub(home: &Path, name: &str, body: &str) {
    let f = home.join("bin").join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn machine(home: &Path, spec: &str) {
    fs::write(
        home.join("machine.yaml"),
        format!("apiVersion: squad/v1\nkind: Machine\nspec:\n{spec}"),
    )
    .unwrap();
}

fn run(dir: &Path, env: &[String], args: &[&str], stdin: &[u8]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let t = dir.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    fs::write(t.join("in"), stdin).unwrap();
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" <\"$T/in\" >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .args(env)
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

fn laptop_env(home: &Path, extra: &[&str]) -> Vec<String> {
    let mut env = vec![
        format!("HOME={}", home.display()),
        format!("SQUAD_ROOT={}", home.display()),
        format!("SQUAD_MACHINE={}", home.join("machine.yaml").display()),
        format!("PATH={}:/usr/bin:/bin", home.join("bin").display()),
        "USER=tester".to_string(),
        "SQUAD_NOW=2026-12-03T12:00:00Z".to_string(),
    ];
    env.extend(extra.iter().map(|e| e.to_string()));
    env
}

fn squad(home: &Path, args: &[&str]) -> Output {
    run(home, &laptop_env(home, &[]), args, b"")
}

fn squad_in(home: &Path, args: &[&str], stdin: &[u8]) -> Output {
    run(home, &laptop_env(home, &[]), args, stdin)
}

fn as_agent(home: &Path, args: &[&str]) -> Output {
    run(home, &laptop_env(home, &["CLAUDECODE=1"]), args, b"")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn calls(home: &Path) -> usize {
    fs::read_to_string(home.join("ssh.calls")).map_or(0, |t| t.lines().count())
}

fn argv(home: &Path) -> Vec<String> {
    fs::read_to_string(home.join("ssh.argv"))
        .unwrap()
        .lines()
        .map(String::from)
        .collect()
}

fn request(home: &Path) -> (Value, Vec<u8>) {
    let raw = fs::read(home.join("ssh.stdin")).unwrap();
    let at = raw.iter().position(|b| *b == b'\n').expect("a header line");
    let head = parse(&text(&raw[..at])).unwrap();
    (head, raw[at + 1..].to_vec())
}

fn words(v: &Value) -> Vec<String> {
    let Some(Value::Arr(items)) = v.get("argv") else {
        panic!("{v:?}")
    };
    items
        .iter()
        .map(|i| i.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn without_a_remote_host_nothing_goes_to_ssh() {
    let h = lab("none");
    machine(&h, "  workers:\n    max: 2\n");
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    machine(&h, "  remote:\n    user: squad\n    port: 2200\n");
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    fs::remove_file(h.join("machine.yaml")).unwrap();
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(calls(&h), 0);
}

#[test]
fn ssh_gets_exactly_these_arguments() {
    let h = lab("argv");
    machine(
        &h,
        "  remote:\n    host: squad.example.net\n    user: squad\n    port: 2222\n    identity: ~/keys/laptop\n",
    );
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let home = h.display();
    let want = [
        "-T".to_string(),
        "-o".into(),
        "BatchMode=yes".into(),
        "-o".into(),
        "IdentitiesOnly=yes".into(),
        "-i".into(),
        format!("{home}/keys/laptop"),
        "-o".into(),
        "ControlMaster=auto".into(),
        "-o".into(),
        "ControlPersist=5m".into(),
        "-o".into(),
        format!("ControlPath={home}/.config/squad/ssh/%C"),
        "-p".into(),
        "2222".into(),
        "--".into(),
        format!("squad@{HOST}"),
        "squad-remote".into(),
    ];
    assert_eq!(argv(&h), want);
}

#[test]
fn the_user_and_the_identity_have_defaults_and_no_port_means_no_p() {
    let h = lab("defaults");
    machine(&h, "  remote:\n    host: 10.0.0.7\n");
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let a = argv(&h);
    let home = h.display();
    assert_eq!(a[5], "-i");
    assert_eq!(a[6], format!("{home}/.config/squad/device_ed25519"));
    assert!(!a.contains(&"-p".to_string()));
    assert_eq!(a[a.len() - 2], "tester@10.0.0.7");
}

#[test]
fn the_header_carries_a_title_with_spaces_quotes_and_a_newline_whole() {
    let h = lab("header");
    let title = "a b \"quoted\" 'single' \\ back\nsecond line";
    let o = squad(&h, &["card", "new", "p", "--title", title, "--key", "k1"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let raw = fs::read_to_string(h.join("ssh.stdin")).unwrap();
    assert_eq!(raw.matches('\n').count(), 1, "{raw:?}");
    let (head, rest) = request(&h);
    assert_eq!(head.get("v"), Some(&Value::int(1)));
    assert_eq!(head.get("agent"), Some(&Value::Bool(false)));
    assert_eq!(
        words(&head),
        ["card", "new", "p", "--title", title, "--key", "k1"]
    );
    assert!(rest.is_empty());
}

#[test]
fn the_agent_flag_is_true_for_an_agent_caller_and_false_for_the_owner() {
    let h = lab("agent");
    assert!(as_agent(&h, &["status", "--json"]).status.success());
    assert_eq!(request(&h).0.get("agent"), Some(&Value::Bool(true)));
    assert!(squad(&h, &["status", "--json"]).status.success());
    assert_eq!(request(&h).0.get("agent"), Some(&Value::Bool(false)));
}

#[test]
fn stdout_stderr_and_the_exit_code_come_back_unchanged() {
    let h = lab("relay");
    fs::write(h.join("ssh.out"), "{\"x\": 1}\nsecond").unwrap();
    fs::write(h.join("ssh.err"), "squad: warn\n").unwrap();
    fs::write(h.join("ssh.rc"), "3").unwrap();
    let o = squad(&h, &["status", "--json"]);
    assert_eq!(o.status.code(), Some(3));
    assert_eq!(text(&o.stdout), "{\"x\": 1}\nsecond");
    assert_eq!(text(&o.stderr), "squad: warn\n");
}

#[test]
fn a_body_file_is_read_here_and_sent_after_the_header_as_dash() {
    let h = lab("body");
    let body = "line one\nline two \u{e9}\n\n";
    let file = h.join("body.md");
    fs::write(&file, body).unwrap();
    let path = file.display().to_string();
    for args in [
        vec!["card", "new", "p", "--title", "t", "--body-file", &path],
        vec![
            "card",
            "new",
            "p",
            "--title",
            "t",
            &format!("--body-file={path}"),
        ],
    ] {
        let o = squad(&h, &args);
        assert!(o.status.success(), "{}", text(&o.stderr));
        let (head, rest) = request(&h);
        assert_eq!(
            words(&head),
            ["card", "new", "p", "--title", "t", "--body-file", "-"]
        );
        assert_eq!(rest, body.as_bytes());
    }
}

#[test]
fn a_body_file_dash_sends_the_callers_stdin_and_other_calls_send_none() {
    let h = lab("stdin");
    let o = squad_in(
        &h,
        &["card", "new", "p", "--title", "t", "--body-file", "-"],
        b"typed text\n",
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    let (head, rest) = request(&h);
    assert_eq!(
        words(&head),
        ["card", "new", "p", "--title", "t", "--body-file", "-"]
    );
    assert_eq!(rest, b"typed text\n");
    let o = squad_in(&h, &["status", "--json"], b"junk");
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(request(&h).1.is_empty());
}

#[test]
fn a_missing_body_file_is_refused_with_the_reason_and_nothing_is_sent() {
    let h = lab("nobody");
    let gone = h.join("gone.md").display().to_string();
    let o = squad(
        &h,
        &["card", "new", "p", "--title", "t", "--body-file", &gone],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(text(&o.stdout), "");
    let e = text(&o.stderr);
    assert!(e.contains("--body-file") && e.contains(&gone), "{e}");
    assert!(e.contains("No such file"), "{e}");
    assert_eq!(calls(&h), 0);
}

#[test]
fn an_attach_path_is_refused_on_this_machine_and_nothing_is_sent() {
    let h = lab("attach");
    let o = squad(
        &h,
        &["post", "general", "see this", "--attach", "/tmp/x.png"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(text(&o.stdout), "");
    let e = text(&o.stderr);
    assert!(e.contains("--attach") && e.contains("squad --local"), "{e}");
    assert_eq!(e.matches('\n').count(), 1, "{e}");
    assert_eq!(calls(&h), 0);
}

#[test]
fn a_chief_ask_attach_is_refused_on_this_machine_like_a_post_attach() {
    let h = lab("chief-attach");
    let o = squad(&h, &["chief", "ask", "see this", "--attach", "/tmp/x.txt"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(text(&o.stdout), "");
    let e = text(&o.stderr);
    assert!(e.contains("--attach") && e.contains("squad --local"), "{e}");
    assert_eq!(e.matches('\n').count(), 1, "{e}");
    assert_eq!(calls(&h), 0);
}

#[test]
fn local_skips_the_forward() {
    let h = lab("local");
    let o = squad(&h, &["--local", "status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(parse(&text(&o.stdout)).is_ok());
    assert_eq!(calls(&h), 0);
}

#[test]
fn machine_level_commands_run_here_and_are_not_forwarded() {
    let h = lab("machine");
    let o = squad(&h, &["devices", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), "{\"devices\": []}\n");
    let o = squad(&h, &["remote-serve", "--device", "ghost"]);
    assert!(text(&o.stderr).starts_with("squad: remote-serve: "));
    let o = squad(&h, &["update", "--check", "--source", "/nonexistent/none"]);
    assert!(!text(&o.stderr).contains("runs on the server"));
    let o = squad(&h, &["pair", "Bad Name"]);
    assert!(text(&o.stderr).starts_with("squad: pair: "));
    assert_eq!(calls(&h), 0);
}

#[test]
fn a_command_off_the_allow_list_is_refused_and_says_where_it_runs() {
    let h = lab("off");
    for args in [
        vec!["watch", "p"],
        vec!["work", "p"],
        vec!["apply", "p"],
        vec!["chief", "wake"],
        vec!["chief"],
        vec!["bogus"],
    ] {
        let o = squad(&h, &args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert_eq!(text(&o.stdout), "", "{args:?}");
        let e = text(&o.stderr);
        assert!(
            e.starts_with(&format!(
                "squad: {} runs on the server; this machine forwards to {HOST}.",
                args[0]
            )),
            "{args:?}: {e}"
        );
        assert!(e.contains(&format!("squad --local {}", args[0])), "{e}");
        assert_eq!(e.matches('\n').count(), 1, "{e}");
    }
    assert_eq!(calls(&h), 0);
}

#[test]
fn when_ssh_cannot_connect_one_line_names_the_host_and_ssh_keeps_its_message() {
    let h = lab("down");
    fs::write(
        h.join("ssh.err"),
        "ssh: connect to host squad.example.net port 22: Connection refused\n",
    )
    .unwrap();
    fs::write(h.join("ssh.rc"), "255").unwrap();
    let o = squad(&h, &["status", "--json"]);
    assert_eq!(o.status.code(), Some(255));
    assert_eq!(text(&o.stdout), "");
    let e = text(&o.stderr);
    let lines: Vec<&str> = e.lines().collect();
    assert_eq!(lines.len(), 2, "{e}");
    assert!(lines[0].contains("Connection refused"), "{e}");
    assert!(lines[1].contains(&format!("could not reach {HOST}")), "{e}");
}

#[test]
fn a_host_user_or_identity_that_could_pass_an_ssh_option_is_refused_before_ssh_runs() {
    let h = lab("hostile");
    let cases = [
        (
            "host: -oProxyCommand=x",
            "spec.remote.host is \"-oProxyCommand=x\"",
        ),
        ("host: \"a b\"", "spec.remote.host is \"a b\""),
        ("host: \"a;b\"", "spec.remote.host is \"a;b\""),
        ("host: \"a\\tb\"", "spec.remote.host is "),
        (
            "host: ok.example\n    user: -x",
            "spec.remote.user is \"-x\"",
        ),
        (
            "host: ok.example\n    user: \"a b\"",
            "spec.remote.user is \"a b\"",
        ),
        (
            "host: ok.example\n    user: \"a@b\"",
            "spec.remote.user is \"a@b\"",
        ),
        (
            "host: ok.example\n    identity: -x",
            "spec.remote.identity is \"-x\"",
        ),
        (
            "host: ok.example\n    identity: \"/a b\"",
            "spec.remote.identity is \"/a b\"",
        ),
        (
            "host: ok.example\n    identity: key",
            "spec.remote.identity is \"key\"",
        ),
        ("host: ok.example\n    port: 0", "spec.remote.port is 0"),
        (
            "host: ok.example\n    port: 70000",
            "spec.remote.port is 70000",
        ),
        (
            "host: ok.example\n    hostt: x",
            "unknown key spec.remote.hostt",
        ),
    ];
    for (block, want) in cases {
        machine(&h, &format!("  remote:\n    {block}\n"));
        let o = squad(&h, &["status", "--json"]);
        assert_eq!(o.status.code(), Some(1), "{block}");
        assert_eq!(text(&o.stdout), "", "{block}");
        let e = text(&o.stderr);
        let file = h.join("machine.yaml").display().to_string();
        assert!(
            e.starts_with(&format!("{file}:5: ")) || e.starts_with(&format!("{file}:6: ")),
            "{block}: {e}"
        );
        assert!(e.contains(want), "{block}: {e}");
        assert_eq!(calls(&h), 0, "{block}");
    }
}

#[test]
fn the_control_socket_directory_is_made_private_and_a_long_home_skips_multiplexing() {
    let h = lab("ctl");
    let dir = h.join(".config/squad/ssh");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(squad(&h, &["status", "--json"]).status.success());
    assert_eq!(
        fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(argv(&h).iter().any(|a| a.starts_with("ControlPath=")));

    let long = lab(&format!("{}-long", "x".repeat(40)));
    assert!(squad(&long, &["status", "--json"]).status.success());
    let a = argv(&long);
    assert!(!a.iter().any(|a| a.contains("Control")), "{a:?}");
    assert_eq!(a[a.len() - 3], "--");
}

#[test]
fn squad_returns_as_soon_as_ssh_exits_even_when_its_own_stdin_stays_open() {
    use std::process::Stdio;
    let h = lab("early");
    stub(&h, "ssh", "exit 255");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_squad"));
    cmd.env_clear();
    for e in laptop_env(&h, &[]) {
        let (k, v) = e.split_once('=').unwrap();
        cmd.env(k, v);
    }
    let mut child = cmd
        .args(["card", "new", "p", "--title", "t", "--body-file", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let held = child.stdin.take();
    let start = std::time::Instant::now();
    let mut code = None;
    while start.elapsed() < std::time::Duration::from_secs(5) {
        if let Some(st) = child.try_wait().unwrap() {
            code = st.code();
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let took = start.elapsed();
    drop(held);
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(code, Some(255));
    assert!(took < std::time::Duration::from_secs(2), "{took:?}");
}

#[test]
fn version_and_help_behave_the_same_with_and_without_a_host() {
    let h = lab("help");
    let with: Vec<Output> = ["--version", "help", "--help", "-h"]
        .iter()
        .map(|a| squad(&h, &[a]))
        .collect();
    fs::remove_file(h.join("machine.yaml")).unwrap();
    for (a, w) in ["--version", "help", "--help", "-h"].iter().zip(&with) {
        let without = squad(&h, &[a]);
        assert_eq!(w.status.code(), without.status.code(), "{a}");
        assert_eq!(text(&w.stdout), text(&without.stdout), "{a}");
        assert_eq!(text(&w.stderr), text(&without.stderr), "{a}");
        assert!(!text(&w.stderr).contains("runs on the server"), "{a}");
    }
    assert_eq!(calls(&h), 0);
}

#[test]
fn a_comment_that_mentions_remote_changes_nothing_and_an_empty_host_means_local() {
    let h = lab("comment");
    let base = "  workers:\n    max: -1\n";
    machine(&h, base);
    let plain = squad(&h, &["status", "--json"]);
    machine(&h, &format!("{base}# not remote: a comment\n"));
    let commented = squad(&h, &["status", "--json"]);
    assert_eq!(plain.status.code(), commented.status.code());
    assert_eq!(text(&plain.stdout), text(&commented.stdout));
    assert_eq!(text(&plain.stderr), text(&commented.stderr));
    machine(&h, "  remote:\n    host:\n    user: squad\n");
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let r = squad(&h, &["remote", "--json"]);
    assert_eq!(
        parse(&text(&r.stdout)).unwrap().get("remote"),
        Some(&Value::Bool(false))
    );
    assert_eq!(calls(&h), 0);
}

#[test]
fn every_spelling_of_the_remote_key_the_parser_accepts_turns_remote_mode_on() {
    let h = lab("spelling");
    for key in ["\"remote\":", "'remote':", "remote :"] {
        machine(&h, &format!("  {key}\n    host: h.example\n"));
        let v = parse(&text(&squad(&h, &["remote", "--json"]).stdout)).unwrap();
        assert_eq!(v.get("remote"), Some(&Value::Bool(true)), "{key}");
    }
    machine(&h, "\tremote:\n\t\thost: h.example\n");
    let o = squad(&h, &["status"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(text(&o.stderr).contains("tab"), "{}", text(&o.stderr));
    assert_eq!(calls(&h), 0);
}

#[test]
fn remote_says_whether_remote_mode_is_on_and_the_key_exists() {
    let h = lab("mode");
    machine(&h, "  workers:\n    max: 2\n");
    let o = squad(&h, &["remote"]);
    assert_eq!(text(&o.stdout), "remote: off\n");
    let v = parse(&text(&squad(&h, &["remote", "--json"]).stdout)).unwrap();
    let key = format!("{}/.config/squad/device_ed25519", h.display());
    assert_eq!(v.get("remote"), Some(&Value::Bool(false)));
    assert_eq!(v.get("host"), Some(&Value::Null));
    assert_eq!(v.get("user"), Some(&Value::Null));
    assert_eq!(v.get("port"), Some(&Value::Null));
    assert_eq!(v.get("identity"), Some(&Value::str(&key)));
    assert_eq!(v.get("paired"), Some(&Value::Bool(false)));

    machine(
        &h,
        "  remote:\n    host: squad.example.net\n    port: 2222\n    identity: ~/k\n",
    );
    let v = parse(&text(&as_agent(&h, &["remote", "--json"]).stdout)).unwrap();
    assert_eq!(v.get("remote"), Some(&Value::Bool(true)));
    assert_eq!(v.get("host"), Some(&Value::str(HOST)));
    assert_eq!(v.get("user"), Some(&Value::str("tester")));
    assert_eq!(v.get("port"), Some(&Value::int(2222)));
    assert_eq!(
        v.get("identity"),
        Some(&Value::str(&format!("{}/k", h.display())))
    );
    assert_eq!(v.get("paired"), Some(&Value::Bool(false)));
    let o = squad(&h, &["remote"]);
    assert_eq!(
        text(&o.stdout),
        format!(
            "remote: on, tester@{HOST}\ndevice key: missing ({}/k)\n",
            h.display()
        )
    );
    fs::write(h.join("k"), "KEY\n").unwrap();
    let v = parse(&text(&squad(&h, &["remote", "--json"]).stdout)).unwrap();
    assert_eq!(v.get("paired"), Some(&Value::Bool(true)));
    let o = squad(&h, &["remote"]);
    assert!(
        text(&o.stdout).contains("device key: present"),
        "{}",
        text(&o.stdout)
    );
    assert_eq!(calls(&h), 0);

    machine(&h, "  remote:\n    host: -x\n");
    let o = squad(&h, &["remote", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        text(&o.stderr).contains(":5: spec.remote.host is"),
        "{}",
        text(&o.stderr)
    );
    assert_eq!(squad(&h, &["remote", "a"]).status.code(), Some(2));
}

fn server(name: &str) -> PathBuf {
    let d = PathBuf::from("/tmp").join(format!("sqf{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::write(d.join(".claude/squad/p/SQUAD.md"), "# p\n").unwrap();
    d
}

fn server_env(srv: &Path) -> Vec<String> {
    vec![
        format!("HOME={}", srv.display()),
        format!("SQUAD_ROOT={}", srv.display()),
        "PATH=/usr/bin:/bin".to_string(),
        "SQUAD_NOW=2026-12-03T12:00:00Z".to_string(),
    ]
}

fn wired(name: &str) -> (PathBuf, PathBuf) {
    let srv = server(&format!("{name}-srv"));
    let o = run(
        &srv,
        &server_env(&srv),
        &["devices", "add", "laptop", &format!("ssh-ed25519 {KEY}")],
        b"",
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    let h = lab(&format!("{name}-lap"));
    let line = format!(
        "exec /usr/bin/env -i HOME='{0}' SQUAD_ROOT='{0}' PATH=/usr/bin:/bin SQUAD_NOW=2026-12-03T12:00:00Z '{1}' remote-serve --device laptop",
        srv.display(),
        env!("CARGO_BIN_EXE_squad")
    );
    stub(&h, "ssh", &line);
    (h, srv)
}

fn card(root: &Path, key: &str) -> PathBuf {
    root.join(".claude/squad/p/cards").join(format!("{key}.md"))
}

#[test]
fn a_card_made_on_the_laptop_lands_in_the_server_state() {
    let (h, srv) = wired("new");
    let o = squad_in(
        &h,
        &[
            "card",
            "new",
            "p",
            "--title",
            "from the laptop \"q\"",
            "--key",
            "e2e",
            "--body-file",
            "-",
        ],
        b"body from the laptop\n",
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    let made = fs::read_to_string(card(&srv, "e2e")).unwrap();
    assert!(made.contains("from the laptop \"q\""), "{made}");
    assert!(made.contains("body from the laptop"), "{made}");
    assert!(!card(&h, "e2e").exists());
}

#[test]
fn status_on_the_laptop_is_the_status_of_the_server() {
    let (h, srv) = wired("status");
    let there = run(&srv, &server_env(&srv), &["status", "--json"], b"");
    assert!(there.status.success(), "{}", text(&there.stderr));
    let o = squad(&h, &["status", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), text(&there.stdout));
    assert!(text(&o.stdout).contains("\"p\""), "{}", text(&o.stdout));
}

#[test]
fn the_server_refuses_an_agent_on_the_laptop_what_it_refuses_an_agent_there() {
    let (h, srv) = wired("agent");
    assert!(
        squad(&h, &["card", "new", "p", "--title", "t", "--key", "keep"])
            .status
            .success()
    );
    let o = as_agent(&h, &["card", "rm", "p", "keep"]);
    assert_eq!(o.status.code(), Some(1), "{}", text(&o.stdout));
    assert!(
        text(&o.stderr).contains("an agent may not"),
        "{}",
        text(&o.stderr)
    );
    assert!(card(&srv, "keep").is_file());
    let o = squad(&h, &["card", "rm", "p", "keep"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(!card(&srv, "keep").exists());
}

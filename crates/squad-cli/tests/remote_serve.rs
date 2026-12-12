use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGx3ZVh2bGZxUWJrSmZ5T1lXcUtBZ2hNd0pKcmhQ";

fn world(name: &str) -> PathBuf {
    let base = PathBuf::from("/tmp").canonicalize().unwrap();
    let d = base.join(format!("squad-remote-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    assert!(d.ancestors().all(|a| !a.join(".claude/squad").exists()));
    let bin = outside(&d);
    let _ = fs::remove_dir_all(&bin);
    fs::create_dir_all(&bin).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_squad"), bin.join("squad")).unwrap();
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    fs::write(d.join(".claude/squad/p/SQUAD.md"), "# p\n").unwrap();
    let o = run(
        &d,
        &["devices", "add", "laptop", &format!("ssh-ed25519 {KEY}")],
        b"",
        &[],
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    d
}

fn outside(home: &Path) -> PathBuf {
    PathBuf::from(format!("{}-bin", home.display()))
}

fn run(home: &Path, args: &[&str], stdin: &[u8], extra: &[&str]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let t = home.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    fs::write(t.join("in"), stdin).unwrap();
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" <\"$T/in\" >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .arg(format!("SQUAD_ROOT={}", home.display()))
        .arg(format!("HOME={}", home.display()))
        .arg("SQUAD_NOW=2026-12-03T12:00:00Z")
        .args(extra)
        .arg(outside(home).join("squad"))
        .args(args)
        .current_dir(outside(home))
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

fn header(argv: &[&str], agent: bool) -> String {
    let list: Vec<Value> = argv.iter().map(|a| Value::str(a)).collect();
    let v = Value::Obj(vec![
        ("v".into(), Value::int(1)),
        ("argv".into(), Value::Arr(list)),
        ("agent".into(), Value::Bool(agent)),
    ]);
    format!("{}\n", squad_core::json::dumps(&v, None))
}

fn serve(home: &Path, device: &str, stdin: &[u8], extra: &[&str]) -> Output {
    run(home, &["remote-serve", "--device", device], stdin, extra)
}

fn call(home: &Path, argv: &[&str], agent: bool) -> Output {
    serve(home, "laptop", header(argv, agent).as_bytes(), &[])
}

fn card(home: &Path, key: &str) -> PathBuf {
    home.join(".claude/squad/p/cards").join(format!("{key}.md"))
}

fn new_card(home: &Path, key: &str) {
    let o = run(
        home,
        &["card", "new", "p", "--title", "t", "--key", key],
        b"",
        &[],
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(card(home, key).is_file());
}

fn refused(o: &Output) -> String {
    assert_eq!(o.status.code(), Some(1), "{}", text(&o.stdout));
    assert!(o.stdout.is_empty(), "{}", text(&o.stdout));
    let e = text(&o.stderr);
    assert!(e.starts_with("squad: remote-serve: "), "{e}");
    assert_eq!(e.matches('\n').count(), 1, "one line: {e}");
    e
}

fn last_call(home: &Path) -> Value {
    let o = run(home, &["devices", "--json"], b"", &[]);
    let v = parse(&text(&o.stdout)).unwrap();
    let Some(Value::Arr(rows)) = v.get("devices") else {
        panic!("{v:?}")
    };
    rows[0].get("lastCall").cloned().unwrap()
}

#[test]
fn a_read_runs_and_its_stdout_and_exit_code_come_back() {
    let h = world("read");
    let o = call(&h, &["status", "p", "--json"], false);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(parse(&text(&o.stdout)).is_ok(), "{}", text(&o.stdout));
    let miss = call(&h, &["card", "show", "p", "nope"], false);
    assert_eq!(miss.status.code(), Some(1));
    assert!(
        text(&miss.stderr).contains("squad: card show"),
        "{}",
        text(&miss.stderr)
    );
}

#[test]
fn with_no_root_set_the_call_runs_in_the_project_folder_machine_yaml_names() {
    let h = world("root");
    let ask = |argv: &[&str]| {
        serve(
            &h,
            "laptop",
            header(argv, false).as_bytes(),
            &["SQUAD_ROOT="],
        )
    };
    let machine = |projects: &str| {
        fs::create_dir_all(h.join(".config/squad")).unwrap();
        fs::write(
            h.join(".config/squad/machine.yaml"),
            format!("apiVersion: squad/v1\nkind: Machine\nspec:\n{projects}"),
        )
        .unwrap();
    };
    let lost = ask(&["status", "p", "--json"]);
    assert_eq!(lost.status.code(), Some(1), "{}", text(&lost.stdout));

    let b = h.join("b");
    fs::create_dir_all(b.join(".claude/squad/q")).unwrap();
    fs::write(b.join(".claude/squad/q/SQUAD.md"), "# q\n").unwrap();
    machine(&format!(
        "  projects:\n  - name: p\n    path: {}\n  - name: q\n    path: {}\n",
        h.display(),
        b.display()
    ));
    let o = ask(&["status", "p", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(parse(&text(&o.stdout)).is_ok(), "{}", text(&o.stdout));
    let first = ask(&["tell", "q", "p"]);
    assert!(first.status.success(), "{}", text(&first.stderr));
    assert!(b.join(".claude/squad/q").read_dir().unwrap().count() > 1);
    assert!(!h.join(".claude/squad/q").exists());

    machine("  projects:\n  - name: p\n    path: /nonexistent-squad-path\n");
    let gone = ask(&["status", "p", "--json"]);
    assert_eq!(gone.status.code(), Some(1));
    assert!(
        text(&gone.stderr).contains("project p: path /nonexistent-squad-path"),
        "{}",
        text(&gone.stderr)
    );
    machine("  bogus: 1\n");
    let bad = ask(&["status", "p", "--json"]);
    assert_eq!(bad.status.code(), Some(1));
    assert!(
        text(&bad.stderr).contains("machine.yaml"),
        "{}",
        text(&bad.stderr)
    );
}

#[test]
fn the_project_in_machine_yaml_wins_over_a_state_folder_above_the_binary() {
    use std::io::Write;
    use std::process::Stdio;
    let h = world("above");
    let decoy = h.join("x");
    fs::create_dir_all(decoy.join(".claude/squad")).unwrap();
    fs::create_dir_all(decoy.join("bin")).unwrap();
    let bin = decoy.join("bin/squad");
    fs::copy(env!("CARGO_BIN_EXE_squad"), &bin).unwrap();
    fs::create_dir_all(h.join(".config/squad")).unwrap();
    fs::write(
        h.join(".config/squad/machine.yaml"),
        format!(
            "apiVersion: squad/v1\nkind: Machine\nspec:\n  projects:\n  - name: p\n    path: {}\n",
            h.display()
        ),
    )
    .unwrap();
    let mut child = Command::new(&bin)
        .args(["remote-serve", "--device", "laptop"])
        .env_clear()
        .env("HOME", &h)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(&decoy)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let ask = header(&["card", "list", "p", "--json"], true);
    child
        .stdin
        .take()
        .unwrap()
        .write_all(ask.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", text(&o.stderr));
}

#[test]
fn the_last_call_is_recorded_for_a_call_that_ran_and_not_for_a_refused_one() {
    let h = world("last");
    assert_eq!(last_call(&h), Value::Null);
    refused(&call(&h, &["update"], false));
    refused(&serve(&h, "laptop", b"garbage\n", &[]));
    assert_eq!(last_call(&h), Value::Null);
    assert!(call(&h, &["status", "p", "--json"], false).status.success());
    assert_eq!(last_call(&h), Value::str("2026-12-03T12:00:00Z"));
}

#[test]
fn a_device_not_in_the_list_and_a_removed_device_are_refused_and_nothing_runs() {
    let h = world("device");
    let req = header(&["card", "new", "p", "--title", "t", "--key", "c1"], false);
    for name in ["ghost", "Laptop", "", "../x", "lap top"] {
        let e = refused(&serve(&h, name, req.as_bytes(), &[]));
        assert!(e.contains("no device named"), "{name:?}: {e}");
    }
    assert!(!card(&h, "c1").exists());
    let rm = run(&h, &["devices", "rm", "laptop"], b"", &[]);
    assert!(rm.status.success());
    let e = refused(&serve(&h, "laptop", req.as_bytes(), &[]));
    assert!(e.contains("no device named laptop"), "{e}");
    assert!(!card(&h, "c1").exists());
}

#[test]
fn an_empty_stdin_is_refused_as_an_interactive_login() {
    let h = world("empty");
    for stdin in [&b""[..], b"\n"] {
        refused(&serve(&h, "laptop", stdin, &[]));
    }
}

#[test]
fn a_missing_malformed_or_hostile_header_is_refused_and_nothing_runs() {
    let h = world("hostile");
    let big = format!("{}\n", "x".repeat(2 << 20));
    let cases: Vec<(&str, String)> = vec![
        (
            "no newline",
            "{\"v\":1,\"argv\":[\"status\"],\"agent\":false}".into(),
        ),
        ("not json", "status p\n".into()),
        ("an array", "[1]\n".into()),
        ("a string", "\"card rm p c1\"\n".into()),
        (
            "v missing",
            "{\"argv\":[\"status\"],\"agent\":false}\n".into(),
        ),
        (
            "v is 2",
            "{\"v\":2,\"argv\":[\"status\"],\"agent\":false}\n".into(),
        ),
        (
            "v is 0",
            "{\"v\":0,\"argv\":[\"status\"],\"agent\":false}\n".into(),
        ),
        (
            "v is text",
            "{\"v\":\"1\",\"argv\":[\"status\"],\"agent\":false}\n".into(),
        ),
        (
            "v is 1.0",
            "{\"v\":1.0,\"argv\":[\"status\"],\"agent\":false}\n".into(),
        ),
        ("agent missing", "{\"v\":1,\"argv\":[\"status\"]}\n".into()),
        (
            "agent is text",
            "{\"v\":1,\"argv\":[\"status\"],\"agent\":\"false\"}\n".into(),
        ),
        (
            "agent is a number",
            "{\"v\":1,\"argv\":[\"status\"],\"agent\":0}\n".into(),
        ),
        (
            "agent is null",
            "{\"v\":1,\"argv\":[\"status\"],\"agent\":null}\n".into(),
        ),
        ("argv missing", "{\"v\":1,\"agent\":false}\n".into()),
        (
            "argv is text",
            "{\"v\":1,\"argv\":\"status\",\"agent\":false}\n".into(),
        ),
        (
            "argv empty",
            "{\"v\":1,\"argv\":[],\"agent\":false}\n".into(),
        ),
        (
            "argv holds a number",
            "{\"v\":1,\"argv\":[\"status\",1],\"agent\":false}\n".into(),
        ),
        (
            "argv holds a nul",
            "{\"v\":1,\"argv\":[\"status\",\"a\\u0000b\"],\"agent\":false}\n".into(),
        ),
        (
            "unknown field",
            "{\"v\":1,\"argv\":[\"status\"],\"agent\":false,\"env\":{}}\n".into(),
        ),
        ("shell text", "sh -c 'touch pwned'\n".into()),
        ("header too big", big),
    ];
    for (what, header) in &cases {
        let e = refused(&serve(&h, "laptop", header.as_bytes(), &[]));
        assert!(!e.is_empty(), "{what}");
    }
    assert!(!h.join("pwned").exists());
}

#[test]
fn the_original_command_of_the_ssh_session_is_never_read() {
    let h = world("orig");
    new_card(&h, "c1");
    let o = serve(
        &h,
        "laptop",
        header(&["status", "p", "--json"], false).as_bytes(),
        &["SSH_ORIGINAL_COMMAND=card rm p c1", "SHELL=/bin/sh"],
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(card(&h, "c1").is_file());
    refused(&serve(
        &h,
        "laptop",
        b"",
        &["SSH_ORIGINAL_COMMAND=card rm p c1"],
    ));
    assert!(card(&h, "c1").is_file());
}

#[test]
fn a_command_off_the_allow_list_is_refused_and_nothing_runs() {
    let h = world("offlist");
    let keys_before = fs::read(h.join(".ssh/authorized_keys")).unwrap();
    let off: Vec<Vec<&str>> = vec![
        vec!["update"],
        vec!["update", "--check"],
        vec!["setup"],
        vec!["doctor"],
        vec!["apply"],
        vec!["plan"],
        vec!["validate", "p"],
        vec!["gc"],
        vec!["gc", "--apply"],
        vec!["work", "p", "c1"],
        vec!["watch", "p"],
        vec!["tick", "p"],
        vec!["run", "p", "c1"],
        vec!["lease", "p", "c1"],
        vec!["record", "p", "c1", "--json", "{}"],
        vec!["ship", "p", "r1"],
        vec!["chief"],
        vec!["chief", "--once"],
        vec!["chief", "wake"],
        vec!["chief", "bogus"],
        vec!["devices"],
        vec!["devices", "--json"],
        vec!["devices", "add", "evil", "ssh-ed25519", KEY],
        vec!["devices", "rm", "laptop"],
        vec!["pair", "x"],
        vec!["remote-serve", "--device", "laptop"],
        vec!["--local", "status"],
        vec!["sh", "-c", "touch pwned"],
        vec!["/bin/sh"],
        vec!["Status"],
        vec![""],
        vec!["status;touch pwned"],
        vec!["unknown-command"],
        vec!["evidence", "p", "t"],
        vec!["verdict", "p", "t"],
        vec!["intake", "p"],
        vec!["propose", "r", "s", "t"],
        vec!["end", "p", "c1", "done"],
    ];
    for argv in &off {
        let e = refused(&call(&h, argv, false));
        assert!(e.contains("not allowed remotely"), "{argv:?}: {e}");
        let e = refused(&call(&h, argv, true));
        assert!(e.contains("not allowed remotely"), "{argv:?}: {e}");
    }
    assert!(!h.join("pwned").exists());
    assert_eq!(
        fs::read(h.join(".ssh/authorized_keys")).unwrap(),
        keys_before
    );
}

#[test]
fn every_allowed_entry_is_one_row_of_the_table_and_a_listed_command() {
    let doc = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/integrations/app-contract.md"),
    )
    .unwrap();
    for e in squad_adapters::remote::ALLOWED {
        let cell = format!("| `{}` |", e.words.join(" "));
        assert!(doc.contains(&cell), "app-contract.md has no row {cell}");
    }
}

#[test]
fn a_local_path_argument_is_refused_and_a_dash_reads_the_body_from_stdin() {
    let h = world("paths");
    for argv in [
        vec![
            "card",
            "new",
            "p",
            "--title",
            "t",
            "--key",
            "c1",
            "--body-file",
            "/etc/hosts",
        ],
        vec![
            "card",
            "new",
            "p",
            "--title",
            "t",
            "--key",
            "c1",
            "--body-file=/etc/hosts",
        ],
        vec![
            "card",
            "new",
            "p",
            "--title",
            "t",
            "--key",
            "c1",
            "--body-file",
        ],
        vec!["card", "edit", "p", "c1", "--body-file", "body.md"],
        vec!["post", "p", "-", "text", "--attach", "-"],
        vec!["post", "p", "-", "text", "--attach", "/tmp/x"],
        vec!["post", "p", "-", "text", "--attach=/tmp/x"],
        vec!["chief", "ask", "q", "--attach", "/tmp/x"],
        vec!["chief", "ask", "q", "--attach=/tmp/x"],
    ] {
        let e = refused(&call(&h, &argv, false));
        assert!(e.contains("local path"), "{argv:?}: {e}");
    }
    assert!(!card(&h, "c1").exists());
    let body = "line one\n{\"v\":1,\"argv\":[\"card\",\"rm\",\"p\",\"c1\"],\"agent\":false}\nlast line, no newline";
    let req = header(
        &[
            "card",
            "new",
            "p",
            "--title",
            "From stdin",
            "--key",
            "c1",
            "--body-file",
            "-",
        ],
        false,
    ) + body;
    let o = serve(&h, "laptop", req.as_bytes(), &[]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let written = fs::read_to_string(card(&h, "c1")).unwrap();
    assert!(written.contains(body), "{written}");
}

#[test]
fn an_agent_request_gets_every_agent_refusal() {
    let h = world("agent");
    new_card(&h, "c1");
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (
            vec!["card", "rm", "p", "c1"],
            "only the owner removes a card; an agent may not",
        ),
        (
            vec!["chief", "ask", "what now"],
            "only the owner asks; an agent may not",
        ),
        (
            vec!["chief", "goals", "ship it"],
            "only the owner sets the goals; an agent may not",
        ),
        (
            vec!["chief", "goals", "--clear"],
            "only the owner sets the goals; an agent may not",
        ),
        (
            vec!["chief", "memory", "--clear"],
            "only the owner edits the memory; an agent may not",
        ),
        (
            vec!["chief", "memory", "--forget-id", "0123456789abcdef"],
            "only the owner edits the memory; an agent may not",
        ),
        (
            vec!["chief", "send", "d1"],
            "only the owner sends a draft; an agent may not",
        ),
    ];
    for (argv, why) in cases {
        let o = call(&h, &argv, true);
        assert_eq!(o.status.code(), Some(1), "{argv:?}: {}", text(&o.stderr));
        assert!(
            text(&o.stderr).contains(why),
            "{argv:?}: {}",
            text(&o.stderr)
        );
    }
    assert!(card(&h, "c1").is_file());
    let o = call(&h, &["chief", "goals"], true);
    assert!(o.status.success(), "{}", text(&o.stderr));
}

#[test]
fn an_owner_request_passes_from_a_plain_environment_and_an_agent_environment_stays_an_agent() {
    let h = world("owner");
    new_card(&h, "c1");
    let ask = call(&h, &["chief", "ask", "what now"], false);
    assert!(
        !text(&ask.stderr).contains("an agent may not"),
        "{}",
        text(&ask.stderr)
    );
    let goals = call(&h, &["chief", "goals", "ship it", "--json"], false);
    assert!(goals.status.success(), "{}", text(&goals.stderr));
    assert!(text(&goals.stdout).contains("ship it"));
    let agent_env = [
        "CLAUDECODE=1",
        "CLAUDE_CODE_SESSION_ID=abc",
        "CLAUDE_CODE_ENTRYPOINT=cli",
    ];
    for argv in [vec!["card", "rm", "p", "c1"], vec!["chief", "ask", "q"]] {
        let o = serve(&h, "laptop", header(&argv, false).as_bytes(), &agent_env);
        assert_eq!(o.status.code(), Some(1), "{argv:?}: {}", text(&o.stderr));
        assert!(text(&o.stderr).contains("an agent may not"), "{argv:?}");
    }
    assert!(card(&h, "c1").is_file());
    let agent_plain_env = call(&h, &["card", "rm", "p", "c1"], true);
    assert_eq!(agent_plain_env.status.code(), Some(1));
    assert!(card(&h, "c1").is_file());
    let owner = call(&h, &["card", "rm", "p", "c1"], false);
    assert!(owner.status.success(), "{}", text(&owner.stderr));
    assert!(!card(&h, "c1").exists());
}

fn lead_since(o: &Output) -> Value {
    assert!(o.status.success(), "{}", text(&o.stderr));
    let v = parse(&text(&o.stdout)).unwrap();
    let Some(Value::Arr(leads)) = v.get("leads") else {
        panic!("{}", text(&o.stdout))
    };
    let lead = leads
        .iter()
        .find(|l| l.get("project").and_then(Value::as_str) == Some("p"))
        .unwrap_or_else(|| panic!("{}", text(&o.stdout)));
    lead.get("since").cloned().unwrap_or(Value::Null)
}

#[test]
fn spec_path_in_machine_yaml_is_the_path_the_call_runs_with() {
    use std::os::unix::fs::PermissionsExt;
    let h = world("path");
    fs::write(h.join(".claude/squad/p/lead.id"), "sid1\n").unwrap();
    let tools = h.join("tools");
    fs::create_dir_all(&tools).unwrap();
    let claude = tools.join("claude");
    fs::write(
        &claude,
        "#!/bin/sh\necho '[{\"id\": \"sid1\", \"pid\": 1, \"startedAt\": 1796299200000}]'\n",
    )
    .unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    let machine = |path: &str| {
        fs::create_dir_all(h.join(".config/squad")).unwrap();
        fs::write(
            h.join(".config/squad/machine.yaml"),
            format!(
                "apiVersion: squad/v1\nkind: Machine\nspec:\n{path}  projects:\n  - name: p\n    path: {}\n",
                h.display()
            ),
        )
        .unwrap();
    };
    let ask = || {
        serve(
            &h,
            "laptop",
            header(&["status", "--json"], false).as_bytes(),
            &["SQUAD_ROOT="],
        )
    };
    machine("");
    assert_eq!(lead_since(&ask()), Value::Null);
    machine(&format!("  path: {}\n", tools.display()));
    assert_eq!(lead_since(&ask()), Value::str("2026-12-03T12:00:00Z"));
    let pinned = serve(
        &h,
        "laptop",
        header(&["status", "--json"], false).as_bytes(),
        &[],
    );
    assert_eq!(lead_since(&pinned), Value::str("2026-12-03T12:00:00Z"));
}

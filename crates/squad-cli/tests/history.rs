use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const KEY: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIGx3ZVh2bGZxUWJrSmZ5T1lXcUtBZ2hNd0pKcmhQ";
const TOKEN: &str = concat!("sk", "-abcdefghijklmnopqrstuvwxyz0123");

fn world(name: &str) -> PathBuf {
    let d = PathBuf::from("/tmp").join(format!("sqh{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("bin")).unwrap();
    put(&d, "p/SQUAD.md", "# p\n\nrepos: p\n");
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn env(root: &Path, extra: &[&str]) -> Vec<String> {
    let mut e = vec![
        format!("HOME={}", root.display()),
        format!("SQUAD_ROOT={}", root.display()),
        format!("SQUAD_MACHINE={}", root.join("machine.yaml").display()),
        format!("PATH={}:/usr/bin:/bin", root.join("bin").display()),
        "USER=tester".to_string(),
        "SQUAD_NOW=2026-12-03T12:00:00Z".to_string(),
    ];
    e.extend(extra.iter().map(|x| x.to_string()));
    e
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

fn squad(root: &Path, args: &[&str]) -> Output {
    run(root, &env(root, &[]), args, b"")
}

fn as_agent(root: &Path, args: &[&str]) -> Output {
    run(root, &env(root, &["CLAUDECODE=1"]), args, b"")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn json(o: &Output) -> Value {
    assert!(o.status.success(), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    assert_eq!(out.matches('\n').count(), 1, "one line: {out}");
    parse(&out).unwrap()
}

fn items(v: &Value, k: &str) -> Vec<Value> {
    match v.get(k) {
        Some(Value::Arr(a)) => a.clone(),
        other => panic!("{k}: {other:?}"),
    }
}

fn numbers(v: &[Value], k: &str) -> Vec<f64> {
    v.iter()
        .map(|e| e.get(k).unwrap().as_f64().unwrap())
        .collect()
}

fn event(n: u32, said: &str) -> String {
    format!(
        "{{\"n\": {n}, \"ts\": \"2026-12-03T12:00:0{n}Z\", \"thread\": \"t1\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"{said}\"}}\n"
    )
}

fn threads(root: &Path) {
    let all = format!(
        "{}{}{}",
        event(1, "one"),
        event(2, "two"),
        event(3, "three")
    );
    put(root, "p/threads/t1.events.jsonl", &all);
    put(root, "p/cards/k1.md", "---\nkey: k1\n---\nbody\n");
    put(
        root,
        "p/cards/k1.events.jsonl",
        &event(1, "card one").replace("\"t1\"", "\"k1\""),
    );
}

fn chief(root: &Path) {
    let turn = |n: u32, q: &str, a: &str| {
        format!("{{\"id\": \"t{n}\", \"ts\": \"2026-12-03T12:00:{n:02}Z\", \"kind\": \"ask\", \"question\": \"{q}\", \"answer\": \"{a}\", \"drafts\": []}}\n")
    };
    put(
        root,
        "chief/conversation.jsonl",
        &format!(
            "{}{}{}",
            turn(1, "q1", "a1"),
            turn(2, "q2", "a2"),
            turn(10, "q10", "a10")
        ),
    );
    for (id, status) in [("d2", "draft"), ("d10", "sent"), ("d1", "unknown")] {
        put(
            root,
            &format!("chief/drafts/{id}.json"),
            &format!("{{\"id\": \"{id}\", \"project\": \"p\", \"text\": \"say {id}\", \"created_at\": \"2026-12-03T12:00:00Z\", \"status\": \"{status}\"}}\n"),
        );
    }
}

fn tells(root: &Path) {
    put(root, "p/inbox/20261203T120000-111.md", "first line\n");
    put(root, "p/inbox/20261203T120100-222.md", "second line\n");
    put(root, "p/inbox/odd-name.md", "no stamp\n");
    put(root, "p/inbox/.read", "20261203T120000-111.md\n");
}

#[test]
fn history_prints_every_event_of_a_thread_and_the_last_number() {
    let r = world("all");
    threads(&r);
    let v = json(&squad(&r, &["history", "p", "t1", "--json"]));
    assert_eq!(v.get("project"), Some(&Value::str("p")));
    assert_eq!(v.get("thread"), Some(&Value::str("t1")));
    let evs = items(&v, "events");
    assert_eq!(numbers(&evs, "n"), vec![1.0, 2.0, 3.0]);
    assert_eq!(evs[1].get("text"), Some(&Value::str("two")));
    assert_eq!(v.get("last").unwrap().as_f64(), Some(3.0));
    let stored = fs::read_to_string(r.join(".claude/squad/p/threads/t1.events.jsonl")).unwrap();
    let lines: Vec<String> = evs
        .iter()
        .map(|e| squad_core::json::dumps(e, None))
        .collect();
    assert_eq!(format!("{}\n", lines.join("\n")), stored);
}

#[test]
fn since_keeps_the_events_after_n_and_last_stays_the_newest() {
    let r = world("since");
    threads(&r);
    let v = json(&squad(
        &r,
        &["history", "p", "t1", "--since", "1", "--json"],
    ));
    assert_eq!(numbers(&items(&v, "events"), "n"), vec![2.0, 3.0]);
    assert_eq!(v.get("last").unwrap().as_f64(), Some(3.0));
    let v = json(&squad(&r, &["history", "p", "t1", "--since=3", "--json"]));
    assert!(items(&v, "events").is_empty());
    assert_eq!(v.get("last").unwrap().as_f64(), Some(3.0));
}

#[test]
fn a_card_key_names_the_cards_own_thread() {
    let r = world("card");
    threads(&r);
    let v = json(&squad(&r, &["history", "p", "k1", "--json"]));
    let evs = items(&v, "events");
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].get("text"), Some(&Value::str("card one")));
    put(&r, "p/cards/k2.md", "---\nkey: k2\n---\nbody\n");
    let none = json(&squad(&r, &["history", "p", "k2", "--json"]));
    assert!(items(&none, "events").is_empty());
    assert_eq!(none.get("last").unwrap().as_f64(), Some(0.0));
}

#[test]
fn the_text_form_prints_a_block_per_event() {
    let r = world("plain");
    threads(&r);
    let o = squad(&r, &["history", "p", "t1"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert_eq!(
        text(&o.stdout).lines().next(),
        Some("#1 2026-12-03T12:00:01Z owner message")
    );
    assert!(text(&o.stdout).contains("\n  three"), "{}", text(&o.stdout));
}

#[test]
fn an_unknown_thread_an_unknown_project_and_bad_arguments_are_refused() {
    let r = world("bad");
    threads(&r);
    let o = squad(&r, &["history", "p", "nope", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
    assert_eq!(text(&o.stderr), "squad: no thread nope in #p\n");
    let o = squad(&r, &["history", "zz", "t1", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
    assert!(
        text(&o.stderr).starts_with("squad: no project zz: "),
        "{}",
        text(&o.stderr)
    );
    for a in [
        vec!["history"],
        vec!["history", "p"],
        vec!["history", "p", "t1", "extra"],
        vec!["history", "p", "t1", "--since", "x"],
        vec!["history", "p", "t1", "--since", "-1"],
        vec!["history", "p", "t1", "--since"],
    ] {
        let o = squad(&r, &a);
        assert_eq!(o.status.code(), Some(2), "{a:?}");
        assert!(o.stdout.is_empty(), "{a:?}");
        assert!(
            text(&o.stderr).starts_with("usage: squad history "),
            "{a:?}"
        );
    }
}

#[test]
fn an_agent_caller_may_read_a_thread_and_the_chief_talk() {
    let r = world("agent");
    threads(&r);
    chief(&r);
    let v = json(&as_agent(&r, &["history", "p", "t1", "--json"]));
    assert_eq!(items(&v, "events").len(), 3);
    let v = json(&as_agent(&r, &["chief", "history", "--json"]));
    assert_eq!(items(&v, "turns").len(), 3);
}

#[test]
fn chief_history_has_the_turns_all_the_drafts_and_the_last_turn() {
    let r = world("chief");
    chief(&r);
    let v = json(&squad(&r, &["chief", "history", "--json"]));
    let turns = items(&v, "turns");
    let ids: Vec<&str> = turns
        .iter()
        .map(|t| t.get("id").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["t1", "t2", "t10"]);
    assert_eq!(turns[2].get("question"), Some(&Value::str("q10")));
    let drafts = items(&v, "drafts");
    let ids: Vec<&str> = drafts
        .iter()
        .map(|t| t.get("id").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(ids, vec!["d1", "d2", "d10"]);
    assert_eq!(drafts[2].get("status"), Some(&Value::str("sent")));
    assert_eq!(v.get("last").unwrap().as_f64(), Some(10.0));
}

#[test]
fn chief_history_since_cuts_the_turns_and_never_the_drafts() {
    let r = world("chief-since");
    chief(&r);
    let v = json(&squad(&r, &["chief", "history", "--since", "2", "--json"]));
    let turns = items(&v, "turns");
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].get("id"), Some(&Value::str("t10")));
    assert_eq!(items(&v, "drafts").len(), 3);
    assert_eq!(v.get("last").unwrap().as_f64(), Some(10.0));
    let v = json(&squad(&r, &["chief", "history", "--since", "10", "--json"]));
    assert!(items(&v, "turns").is_empty());
    assert_eq!(v.get("last").unwrap().as_f64(), Some(10.0));
    assert_eq!(
        squad(&r, &["chief", "history", "--since", "x"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(
        squad(&r, &["chief", "history", "extra"]).status.code(),
        Some(2)
    );
}

#[test]
fn chief_history_of_an_empty_state_is_empty_lists_and_zero() {
    let r = world("chief-empty");
    let v = json(&squad(&r, &["chief", "history", "--json"]));
    assert!(items(&v, "turns").is_empty());
    assert!(items(&v, "drafts").is_empty());
    assert_eq!(v.get("last").unwrap().as_f64(), Some(0.0));
    let o = squad(&r, &["chief", "history"]);
    assert_eq!(text(&o.stdout), "no turns\n");
}

#[test]
fn chief_history_text_form_prints_turns_and_drafts() {
    let r = world("chief-text");
    chief(&r);
    let o = squad(&r, &["chief", "history", "--since", "9"]);
    let out = text(&o.stdout);
    assert!(out.starts_with("t10 2026-12-03T12:00:10Z ask\n"), "{out}");
    assert!(out.contains("  answer:\n  a10"), "{out}");
    assert!(out.contains("draft d1 for p (unknown):\n  say d1"), "{out}");
}

#[test]
fn inbox_json_lists_every_tell_with_its_read_flag_and_marks_nothing_read() {
    let r = world("tells");
    tells(&r);
    let before = fs::read_to_string(r.join(".claude/squad/p/inbox/.read")).unwrap();
    let o = squad(&r, &["inbox", "p", "--json"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    let Value::Arr(rows) = parse(&text(&o.stdout)).unwrap() else {
        panic!("{}", text(&o.stdout))
    };
    let got: Vec<(String, Value, Value, String)> = rows
        .iter()
        .map(|t| {
            (
                t.get("file").unwrap().as_str().unwrap().to_string(),
                t.get("ts").unwrap().clone(),
                t.get("read").unwrap().clone(),
                t.get("text").unwrap().as_str().unwrap().to_string(),
            )
        })
        .collect();
    assert_eq!(
        got,
        vec![
            (
                "20261203T120000-111.md".to_string(),
                Value::str("2026-12-03T12:00:00Z"),
                Value::Bool(true),
                "first line".to_string()
            ),
            (
                "20261203T120100-222.md".to_string(),
                Value::str("2026-12-03T12:01:00Z"),
                Value::Bool(false),
                "second line".to_string()
            ),
            (
                "odd-name.md".to_string(),
                Value::Null,
                Value::Bool(false),
                "no stamp".to_string()
            ),
        ]
    );
    assert_eq!(
        fs::read_to_string(r.join(".claude/squad/p/inbox/.read")).unwrap(),
        before
    );
    let empty = squad(&r, &["inbox", "nope", "--json"]);
    assert_eq!(text(&empty.stdout), "[]\n");
}

#[test]
fn the_text_form_of_inbox_still_marks_what_it_prints_read() {
    let r = world("tells-text");
    tells(&r);
    let o = squad(&r, &["inbox", "p"]);
    assert!(
        text(&o.stdout).contains("## 20261203T120100-222.md"),
        "{}",
        text(&o.stdout)
    );
    let v = parse(&text(&squad(&r, &["inbox", "p", "--json"]).stdout)).unwrap();
    let Value::Arr(rows) = v else { panic!() };
    assert!(rows
        .iter()
        .all(|t| t.get("read") == Some(&Value::Bool(true))));
}

#[test]
fn a_secret_in_a_stored_event_a_turn_a_draft_or_a_tell_never_reaches_the_output() {
    let r = world("secret");
    let said = format!("deploy with {TOKEN} now");
    put(&r, "p/threads/t1.events.jsonl", &event(1, &said));
    put(
        &r,
        "chief/conversation.jsonl",
        &format!("{{\"id\": \"t1\", \"ts\": \"2026-12-03T12:00:01Z\", \"kind\": \"ask\", \"question\": \"{said}\", \"answer\": \"{said}\", \"drafts\": [\"d1\"]}}\n"),
    );
    put(
        &r,
        "chief/drafts/d1.json",
        &format!("{{\"id\": \"d1\", \"project\": \"p\", \"text\": \"{said}\", \"created_at\": \"2026-12-03T12:00:00Z\", \"status\": \"draft\"}}\n"),
    );
    put(&r, "p/inbox/20261203T120000-1.md", &format!("{said}\n"));
    for a in [
        vec!["history", "p", "t1", "--json"],
        vec!["history", "p", "t1"],
        vec!["chief", "history", "--json"],
        vec!["chief", "history"],
        vec!["inbox", "p", "--json"],
    ] {
        let o = squad(&r, &a);
        assert!(o.status.success(), "{a:?}: {}", text(&o.stderr));
        let out = text(&o.stdout);
        assert!(!out.contains(TOKEN), "{a:?}: {out}");
        assert!(out.contains("[secret removed]"), "{a:?}: {out}");
        assert!(out.contains("deploy with"), "{a:?}: {out}");
    }
    let stored = fs::read_to_string(r.join(".claude/squad/p/threads/t1.events.jsonl")).unwrap();
    assert!(stored.contains(TOKEN));

    put(
        &r,
        "p/threads/t2.events.jsonl",
        &format!("{{\"n\": 1, \"ts\": \"2026-12-03T12:00:01Z\", \"thread\": \"t2\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"see\", \"attachments\": [{{\"name\": \"{TOKEN}\", \"bytes\": 1}}], \"mentions\": [\"{TOKEN}\"]}}\n"),
    );
    put(
        &r,
        "chief/drafts/d2.json",
        &format!("{{\"id\": \"d2\", \"project\": \"p\", \"text\": \"x\", \"status\": \"unknown\", \"error\": \"failed with {TOKEN}\"}}\n"),
    );
    for a in [
        vec!["history", "p", "t2", "--json"],
        vec!["chief", "history", "--json"],
    ] {
        let out = text(&squad(&r, &a).stdout);
        assert!(!out.contains(TOKEN), "{a:?}: {out}");
    }
    put(
        &r,
        "p/threads/t3.events.jsonl",
        "{\"ts\": \"x\", \"thread\": \"t3\", \"type\": \"state\", \"text\": \"no number\"}\n",
    );
    let all = json(&squad(&r, &["history", "p", "t3", "--json"]));
    assert_eq!(items(&all, "events").len(), 1);
    let bad = squad(&r, &["inbox", "p", "--json", "extra"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(r
        .join(".claude/squad/p/inbox/20261203T120000-1.md")
        .is_file());
}

fn stub(home: &Path, name: &str, body: &str) {
    let f = home.join("bin").join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn wired(name: &str) -> (PathBuf, PathBuf) {
    let srv = world(&format!("{name}-srv"));
    let o = run(
        &srv,
        &env(&srv, &[]),
        &["devices", "add", "laptop", &format!("ssh-ed25519 {KEY}")],
        b"",
    );
    assert!(o.status.success(), "{}", text(&o.stderr));
    let h = world(&format!("{name}-lap"));
    fs::write(
        h.join("machine.yaml"),
        "apiVersion: squad/v1\nkind: Machine\nspec:\n  remote:\n    host: squad.example.net\n    user: squad\n",
    )
    .unwrap();
    let line = format!(
        "exec /usr/bin/env -i HOME='{0}' SQUAD_ROOT='{0}' PATH=/usr/bin:/bin SQUAD_NOW=2026-12-03T12:00:00Z '{1}' remote-serve --device laptop",
        srv.display(),
        env!("CARGO_BIN_EXE_squad")
    );
    stub(&h, "ssh", &line);
    (h, srv)
}

#[test]
fn through_the_forward_the_output_is_byte_for_byte_the_servers_own() {
    let (h, srv) = wired("fwd");
    threads(&srv);
    chief(&srv);
    tells(&srv);
    put(
        &srv,
        "p/threads/t2.events.jsonl",
        &event(1, &format!("leak {TOKEN} \\u00e9 \\\"q\\\"")),
    );
    for a in [
        vec!["history", "p", "t1", "--json"],
        vec!["history", "p", "t1", "--since", "2", "--json"],
        vec!["history", "p", "k1", "--json"],
        vec!["history", "p", "t2", "--json"],
        vec!["history", "p", "t1"],
        vec!["chief", "history", "--json"],
        vec!["chief", "history", "--since", "2", "--json"],
        vec!["chief", "history"],
        vec!["inbox", "p", "--json"],
    ] {
        let there = run(&srv, &env(&srv, &[]), &a, b"");
        let o = run(&h, &env(&h, &[]), &a, b"");
        assert!(there.status.success(), "{a:?}: {}", text(&there.stderr));
        assert!(!there.stdout.is_empty(), "{a:?}");
        assert_eq!(
            o.status.code(),
            there.status.code(),
            "{a:?}: {}",
            text(&o.stderr)
        );
        assert_eq!(o.stdout, there.stdout, "{a:?}");
        assert!(!text(&o.stdout).contains(TOKEN), "{a:?}");
    }
    let miss = run(&h, &env(&h, &[]), &["history", "p", "nope", "--json"], b"");
    assert_eq!(miss.status.code(), Some(1));
    assert_eq!(text(&miss.stderr), "squad: no thread nope in #p\n");
    let agent = run(
        &h,
        &env(&h, &["CLAUDECODE=1"]),
        &["chief", "history", "--json"],
        b"",
    );
    assert!(agent.status.success(), "{}", text(&agent.stderr));
}

#[test]
fn an_old_stamp_named_thread_is_known_by_its_exact_file_name() {
    let r = world("stamp");
    threads(&r);
    put(
        &r,
        "p/threads/20261210T110339-16776.events.jsonl",
        &event(1, "old").replace("\"t1\"", "\"20261210T110339-16776\""),
    );
    let o = squad(&r, &["history", "p", "20261210T110339-16776", "--json"]);
    let v = json(&o);
    assert_eq!(items(&v, "events").len(), 1);
    let o = squad(&r, &["post", "p", "20261210T110339-16776", "more"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let o = squad(&r, &["history", "p", "20261210T110339-16776", "--json"]);
    assert_eq!(items(&json(&o), "events").len(), 2);
    for bad in ["../x", "a/b", "A.B", "20261210T110339-99999", "K1", "T1"] {
        let o = squad(&r, &["history", "p", bad, "--json"]);
        assert_eq!(o.status.code(), Some(1), "{bad}");
        assert_eq!(text(&o.stderr), format!("squad: no thread {bad} in #p\n"));
        let o = squad(&r, &["post", "p", bad, "x"]);
        assert_eq!(o.status.code(), Some(1), "{bad}");
    }
}

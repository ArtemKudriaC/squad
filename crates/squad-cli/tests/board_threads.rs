use squad_adapters::secrets::secret_kinds;
use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ORPHANED: &str = r#"(/usr/bin/env -i "$@" </dev/null >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;
const LEAD: [(&str, &str); 2] = [
    ("SQUAD_PROJECT", "app"),
    (
        "CLAUDE_CODE_SESSION_ID",
        "5e55e55e-0000-4000-8000-00000000000a",
    ),
];

struct Ran {
    code: String,
    out: String,
    err: String,
}

fn world(name: &str) -> PathBuf {
    let d = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("squad-board-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("t")).unwrap();
    put(&d, "app/SQUAD.md", "# squad: app\n\nrepos: app\n");
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn state(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(".claude/squad").join(rel)).unwrap_or_default()
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Ran {
    let t = root.join("t");
    let _ = fs::remove_file(t.join("rc"));
    let mut vars = vec![
        format!("SQUAD_ROOT={}", root.display()),
        format!("HOME={}", root.display()),
        "PATH=/usr/bin:/bin".to_string(),
        "TZ=UTC".to_string(),
    ];
    vars.extend(env.iter().map(|(k, v)| format!("{k}={v}")));
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED)
        .arg("sh")
        .args(vars)
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env_clear()
        .env("T", &t)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(root)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(started.success());
    let end = Instant::now() + Duration::from_secs(60);
    while !t.join("rc").is_file() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let read = |f: &str| fs::read_to_string(t.join(f)).unwrap_or_default();
    Ran {
        code: read("rc").trim().to_string(),
        out: read("out"),
        err: read("err"),
    }
}

fn json(r: &Ran) -> Value {
    parse(r.out.trim()).unwrap_or_else(|e| panic!("{e}: {} {}", r.out, r.err))
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn woke(v: &Value) -> Vec<String> {
    match v.get("woke") {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => panic!("no woke list"),
    }
}

#[test]
fn a_dash_opens_a_new_thread_and_the_owner_post_wakes_the_lead() {
    let root = world("dash");
    put(
        &root,
        "app/lead.id",
        "5e55e55e-0000-4000-8000-0000000000aa\n",
    );
    let r = squad(&root, &["post", "app", "-", "Сделай экспорт"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let v = json(&r);
    let t = s(&v, "thread");
    let b = t.as_bytes();
    assert!(
        t.starts_with("t-") && b.len() == 22 && b[10] == b'-' && b[17] == b'-',
        "{t}"
    );
    assert_eq!(
        (s(&v, "actor"), s(&v, "type")),
        ("owner".into(), "message".into())
    );
    let journal = state(&root, &format!("app/threads/{t}.events.jsonl"));
    assert_eq!(journal.lines().count(), 1);
    assert!(journal.starts_with("{\"n\": 1, \"ts\": \""), "{journal}");
    assert!(journal.ends_with(&format!("\"thread\": \"{t}\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"Сделай экспорт\"}}\n")));
    let w = woke(&v);
    assert_eq!(w.len(), 1, "{w:?}");
    let inbox = w[0].strip_prefix("lead-app: ").unwrap();
    assert!(
        inbox.starts_with(".claude/squad/app/inbox/") && inbox.contains(&format!("-app-{t}-1-")),
        "{inbox}"
    );
    assert_eq!(
        fs::read_to_string(root.join(inbox)).unwrap(),
        format!("squad: owner in #app, thread {t}, message 1:\n\nСделай экспорт\n\nAnswer in the thread: bin/squad post app {t} \"<reply>\"\n")
    );
    let turn = fs::read_to_string(root.join("runs/.turns/squad-tell-app.jsonl")).unwrap();
    let row = parse(turn.trim()).unwrap();
    assert_eq!(
        (s(&row, "source"), s(&row, "inbox"), s(&row, "prompt")),
        ("squad-post".into(), inbox.into(), "Сделай экспорт".into())
    );
    assert!(state(&root, "app/reads.json").contains(&format!("\"{t}\": 1")));
}

#[test]
fn an_owner_post_with_no_lead_waits_in_the_coordinator_inbox() {
    let root = world("nolead");
    let r = squad(&root, &["post", "app", "-", "hello"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let w = woke(&json(&r));
    assert_eq!(w.len(), 1);
    assert!(
        w[0].starts_with("coordinator-app: .claude/squad/app/inbox/"),
        "{}",
        w[0]
    );
    assert!(w[0].ends_with("; no session started, the message waits in inbox/: the Rust squad starts no coordinator yet"));
}

#[test]
fn an_attachment_over_max_bytes_is_refused_with_one_stderr_line() {
    let root = world("big");
    put(&root, "app/applied/squad.yaml", "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  attachments:\n    maxBytes: 1024\n");
    put(&root, "app/threads/t1.events.jsonl", "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"t1\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"hi\"}\n");
    fs::write(root.join("big.bin"), vec![b'x'; 1025]).unwrap();
    fs::write(root.join("fits.bin"), vec![b'x'; 1024]).unwrap();
    let before = state(&root, "app/threads/t1.events.jsonl");
    let r = squad(
        &root,
        &["post", "app", "t1", "logs", "--attach", "big.bin"],
        &LEAD,
    );
    assert_eq!(r.code, "1");
    assert_eq!(
        r.err,
        "squad: big.bin is over 1024 bytes; attach the part that matters\n"
    );
    assert_eq!(r.out, "");
    assert_eq!(state(&root, "app/threads/t1.events.jsonl"), before);
    let r = squad(
        &root,
        &["post", "app", "t1", "logs", "--attach", "fits.bin"],
        &LEAD,
    );
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(state(&root, "app/threads/t1/fits.bin").len(), 1024);
    assert!(r.out.contains("\"attachments\": [{\"name\": \"fits.bin\", \"path\": \".claude/squad/app/threads/t1/fits.bin\", \"bytes\": 1024}]"), "{}", r.out);
}

#[test]
fn the_owner_local_path_in_the_text_becomes_an_attachment() {
    let root = world("local");
    put(&root, "app/lead.id", "s\n");
    let f = root.join("shot.png");
    fs::write(&f, b"png").unwrap();
    let said = format!("see {} please", f.display());
    let r = squad(&root, &["post", "app", "-", &said], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let v = json(&r);
    assert_eq!(s(&v, "text"), "see  please");
    let t = s(&v, "thread");
    assert_eq!(state(&root, &format!("app/threads/{t}/shot.png")), "png");
}

#[test]
fn what_the_binary_does_not_run_yet_is_refused_before_any_write() {
    let root = world("refused");
    let decision = "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"t1\", \"actor\": \"lead-app\", \"type\": \"message\", \"text\": \"merge?\", \"mentions\": [\"owner\"], \"schema\": \"decision@1\", \"data\": {\"id\": \"app:mr-7\", \"actions\": [\"approve\", \"rework\"]}}\n";
    put(&root, "app/threads/t1.events.jsonl", decision);
    put(
        &root,
        "free/SQUAD.md",
        "# squad: free\n\nchannel: free\n\nchat\n",
    );
    put(&root, "free/threads/f1.events.jsonl", "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"f1\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"hi\"}\n");
    for (args, said) in [
        (
            vec!["post", "app", "t1", "/approve"],
            "a slash command is not supported by this binary",
        ),
        (
            vec!["post", "app", "t1", "use the other column"],
            "thread t1 waits on your decision",
        ),
        (
            vec!["post", "free", "f1", "and then?"],
            "a free channel's thread session is not supported by this binary",
        ),
        (
            vec!["post", "app", "t1", "x", "--schema", "finding@1"],
            "post --schema: not supported by this binary",
        ),
    ] {
        let r = squad(&root, &args, &[]);
        assert_eq!(r.code, "1", "{args:?}");
        assert!(
            r.err.contains(said) && r.err.lines().count() == 1,
            "{args:?}: {}",
            r.err
        );
    }
    assert_eq!(state(&root, "app/threads/t1.events.jsonl"), decision);
    assert_eq!(
        state(&root, "free/threads/f1.events.jsonl").lines().count(),
        1
    );
    let r = squad(&root, &["post", "app", "t1", "approve, thanks"], &[]);
    assert_eq!(r.code, "0", "a decision word is no rework reply: {}", r.err);
}

#[test]
fn a_reaction_to_a_lead_wakes_the_lead() {
    let root = world("react");
    put(&root, "app/lead.id", "s\n");
    put(&root, "app/threads/t1.events.jsonl", "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"t1\", \"actor\": \"lead-app\", \"type\": \"message\", \"text\": \"ok?\", \"mentions\": [\"owner\"]}\n");
    let r = squad(&root, &["react", "app", "t1", "1", "👍"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let v = json(&r);
    assert_eq!(
        s(&v, "text"),
        "👍 on your message 1 «ok?»: a yes to your question, go ahead"
    );
    let w = woke(&v);
    assert!(
        w.len() == 1 && w[0].starts_with("lead-app: .claude/squad/app/inbox/"),
        "{w:?}"
    );
    assert!(
        !root.join("runs/.turns/squad-tell-app.jsonl").exists(),
        "a reaction is no owner's words"
    );
}

#[test]
fn secret_kinds_match_the_secret_scan_patterns() {
    // ponytail: each token is split in two, so no source line holds a secret shape the forge scan refuses.
    let cases: [(&[&str], Vec<&str>); 19] = [
        (
            &["bot 123456789", ":AAbbCCddEEffGGhhIIjjKKllMMnnOOppQQr end"],
            vec!["telegram-bot-token"],
        ),
        (
            &["key s", "k-abcdefghijklmnopqrstu"],
            vec!["anthropic/openai-key"],
        ),
        (&["gl", "pat-abcdefghijklmnopqrst"], vec!["gitlab-token"]),
        (&["xo", "xb-1234567890"], vec!["slack-token"]),
        (&["AK", "IAABCDEFGHIJKLMNOP"], vec!["aws-access-key"]),
        (
            &["github", "_pat_abcdefghijklmnopqrst"],
            vec!["github-fine-grained-token"],
        ),
        (&["wh", "sec_abcdefghijklmnop"], vec!["stripe-key"]),
        (
            &["AI", "zaabcdefghijklmnopqrstuvwxyz0123"],
            vec!["google-api-key"],
        ),
        (
            &["GOC", "SPX-abcdefghijklmnop"],
            vec!["google-oauth-secret"],
        ),
        (
            &["np", "m_abcdefghijklmnopqrstuvwxyz0123"],
            vec!["npm-token"],
        ),
        (
            &["-----BEGIN RSA PRIVATE", " KEY-----"],
            vec!["private-key"],
        ),
        (
            &["api_key = \"abcdefgh", "ijklmnop\""],
            vec!["credential-literal"],
        ),
        (
            &["Password: 'abcdefgh", "ijklmnopqr'"],
            vec!["credential-literal"],
        ),
        (
            &["bot 123456789", ":AAbbCCddEEffGGhhIIjjKKllMMnnOOppQQrr"],
            vec![],
        ),
        (&["xs", "k-abcdefghijklmnopqrstu"], vec![]),
        (&["AK", "IAABCDEFGHIJKLMNOPQ"], vec![]),
        (&["api_key = \"short\""], vec![]),
        (&["secrets = \"abcdefgh", "ijklmnop\""], vec![]),
        (&["kind: Secret"], vec![]),
    ];
    for (parts, want) in cases {
        let body = parts.concat();
        assert_eq!(secret_kinds(&body), want, "{body}");
    }
}

#[test]
fn a_wake_that_fails_is_reported_in_woke_and_the_post_stands() {
    let root = world("wakefail");
    put(&root, "app/lead.id", "s\n");
    put(&root, "app/inbox", "a file where the inbox dir would be\n");
    let r = squad(&root, &["post", "app", "-", "hello"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let v = json(&r);
    let w = woke(&v);
    assert!(
        w.len() == 1 && w[0].starts_with("lead-app: not woken: "),
        "{w:?}"
    );
    let t = s(&v, "thread");
    assert_eq!(
        state(&root, &format!("app/threads/{t}.events.jsonl"))
            .lines()
            .count(),
        1
    );
}

#[test]
fn as_inside_the_text_is_text_and_as_at_the_end_is_refused() {
    let root = world("as");
    put(&root, "app/lead.id", "s\n");
    let r = squad(
        &root,
        &["post", "app", "-", "use", "--as", "the", "name"],
        &[],
    );
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(s(&json(&r), "text"), "use --as the name");
    let r = squad(&root, &["post", "app", "-", "hi", "--as", "Desk"], &[]);
    assert_eq!(r.code, "1");
    assert_eq!(r.err, "squad: post --as: not supported by this binary\n");
}

#[test]
fn an_owner_reaction_in_a_free_channel_is_refused_before_any_write() {
    let root = world("freereact");
    put(
        &root,
        "free/SQUAD.md",
        "# squad: free\n\nchannel: free\n\nchat\n",
    );
    let said = "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"f1\", \"actor\": \"lead-free\", \"type\": \"message\", \"text\": \"go?\", \"mentions\": [\"owner\"]}\n";
    put(&root, "free/threads/f1.events.jsonl", said);
    let r = squad(&root, &["react", "free", "f1", "1", "👍"], &[]);
    assert_eq!(r.code, "1");
    assert_eq!(
        r.err,
        "squad: react: a free channel's thread session is not supported by this binary\n"
    );
    assert_eq!(state(&root, "free/threads/f1.events.jsonl"), said);
}

#[test]
fn a_lead_or_coordinator_may_not_open_a_thread_but_the_owner_may() {
    let root = world("leadopen");
    for env in [
        &LEAD[..],
        &[
            ("SQUAD_PROJECT", "app"),
            ("SQUAD_ROLE", "coordinator"),
            (
                "CLAUDE_CODE_SESSION_ID",
                "5e55e55e-0000-4000-8000-00000000000a",
            ),
        ][..],
    ] {
        let r = squad(&root, &["post", "app", "-", "hello"], env);
        assert_eq!(r.code, "1");
        assert_eq!(r.out, "");
        let first = r.err.lines().next().unwrap();
        assert_eq!(first, "ERROR [squad-lead-thread]: a lead answers in the thread it was addressed in; only the owner or the chief opens a topic.");
        assert!(r
            .err
            .lines()
            .nth(1)
            .unwrap()
            .starts_with("FIX: find the lead chat with squad lead-chat <p>"));
        assert!(
            r.err.lines().nth(2).unwrap().starts_with("REF: "),
            "{}",
            r.err
        );
        assert!(!root.join(".claude/squad/app/threads").exists());
    }
    let r = squad(&root, &["post", "app", "-", "hello"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert!(root.join(".claude/squad/app/threads").is_dir());
}

fn ev(n: u32, t: &str) -> String {
    format!("{{\"n\": {n}, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"{t}\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"hi\"}}\n")
}

#[test]
fn an_ask_in_a_thread_carries_the_thread_and_posts_its_options_as_an_event() {
    let root = world("askthread");
    put(&root, "app/threads/t1.events.jsonl", &ev(1, "t1"));
    let r = squad(
        &root,
        &[
            "ask",
            "app",
            "Which",
            "port?",
            "--option",
            "80",
            "--option",
            "81",
            "--default",
            "80",
            "--thread",
            "t1",
        ],
        &LEAD,
    );
    assert_eq!(r.code, "0", "{}", r.err);
    let line = json(&r);
    assert_eq!(
        (s(&line, "id"), s(&line, "thread")),
        ("q1".into(), "t1".into())
    );
    assert_eq!(state(&root, "needs-you.jsonl").lines().count(), 1);
    let journal = state(&root, "app/threads/t1.events.jsonl");
    assert_eq!(journal.lines().count(), 2);
    let e = parse(journal.lines().nth(1).unwrap()).unwrap();
    assert_eq!(
        (s(&e, "actor"), s(&e, "type"), s(&e, "text")),
        ("lead-app".into(), "message".into(), "Which port?".into())
    );
    assert_eq!(e.get("mentions"), Some(&parse(r#"["owner"]"#).unwrap()));
    assert_eq!(
        e.get("ask"),
        Some(&parse(r#"{"id": "q1", "options": ["80", "81"], "default": "80"}"#).unwrap())
    );
    let r = squad(&root, &["answer", "q1", "81"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let journal = state(&root, "app/threads/t1.events.jsonl");
    assert_eq!(journal.lines().count(), 3);
    let a = parse(journal.lines().nth(2).unwrap()).unwrap();
    assert_eq!(
        (
            s(&a, "actor"),
            s(&a, "type"),
            s(&a, "text"),
            s(&a, "answers")
        ),
        ("owner".into(), "message".into(), "81".into(), "q1".into())
    );
    assert!(state(&root, "needs-you.jsonl").contains("\"status\": \"answered\""));
    assert_eq!(json(&r).get("project").and_then(Value::as_str), Some("app"));
}

#[test]
fn an_ask_without_a_thread_has_no_thread_field_and_an_unknown_thread_writes_nothing() {
    let root = world("askplain");
    put(&root, "app/threads/t1.events.jsonl", &ev(1, "t1"));
    let r = squad(&root, &["ask", "app", "plain?"], &LEAD);
    assert_eq!(r.code, "0", "{}", r.err);
    assert!(!r.out.contains("thread"), "{}", r.out);
    let before = state(&root, "needs-you.jsonl");
    let r = squad(&root, &["ask", "app", "x?", "--thread", "nope"], &LEAD);
    assert_eq!(r.code, "1");
    assert_eq!(r.err, "squad: ask: no thread nope in #app\n");
    assert_eq!(state(&root, "needs-you.jsonl"), before);
    assert_eq!(
        state(&root, "app/threads/t1.events.jsonl").lines().count(),
        1
    );
    let r = squad(&root, &["answer", "q1", "ok"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(
        state(&root, "app/threads/t1.events.jsonl").lines().count(),
        1
    );
}

#[test]
fn a_lead_schedule_needs_a_known_thread_and_the_owner_does_not() {
    let root = world("sched");
    put(&root, "app/threads/t1.events.jsonl", &ev(1, "t1"));
    let r = squad(
        &root,
        &["schedule", "app", "add", "in", "1m", "hello"],
        &LEAD,
    );
    assert_eq!(r.code, "1");
    assert!(
        r.err.starts_with("ERROR [squad-lead-thread]: "),
        "{}",
        r.err
    );
    assert!(r.err.contains("--thread <thread>"), "{}", r.err);
    assert!(!root.join(".claude/squad/app/schedules.json").exists());
    let r = squad(
        &root,
        &[
            "schedule", "app", "add", "in", "1m", "hello", "--thread", "nope",
        ],
        &LEAD,
    );
    assert_eq!(r.code, "1");
    assert_eq!(r.err, "squad: no thread nope in #app\n");
    assert!(!root.join(".claude/squad/app/schedules.json").exists());
    let r = squad(
        &root,
        &[
            "schedule", "app", "add", "in", "1m", "hello", "--thread", "t1",
        ],
        &LEAD,
    );
    assert_eq!(r.code, "0", "{}", r.err);
    let v = json(&r);
    assert_eq!(
        (s(&v, "thread"), s(&v, "text")),
        ("t1".into(), "hello".into())
    );
    let r = squad(&root, &["schedule", "app", "add", "in", "1m", "owner"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert!(json(&r).get("thread") == Some(&Value::Null));
}

#[test]
fn an_ask_and_an_answer_reopen_a_resolved_thread() {
    let root = world("askreopen");
    put(&root, "app/threads/t1.events.jsonl", &ev(1, "t1"));
    let r = squad(&root, &["resolve", "app", "t1"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let r = squad(&root, &["ask", "app", "again?", "--thread", "t1"], &LEAD);
    assert_eq!(r.code, "0", "{}", r.err);
    let types = |root: &Path| -> Vec<String> {
        state(root, "app/threads/t1.events.jsonl")
            .lines()
            .map(|l| s(&parse(l).unwrap(), "type"))
            .collect()
    };
    assert_eq!(types(&root), ["message", "resolve", "reopen", "message"]);
    let r = squad(&root, &["resolve", "app", "t1"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let r = squad(&root, &["answer", "q1", "yes"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(
        types(&root),
        ["message", "resolve", "reopen", "message", "resolve", "reopen", "message"]
    );
}

#[test]
fn an_answer_does_not_recreate_a_thread_whose_file_is_gone() {
    let root = world("answergone");
    put(&root, "app/threads/t1.events.jsonl", &ev(1, "t1"));
    let r = squad(&root, &["ask", "app", "which?", "--thread", "t1"], &LEAD);
    assert_eq!(r.code, "0", "{}", r.err);
    fs::remove_file(root.join(".claude/squad/app/threads/t1.events.jsonl")).unwrap();
    let r = squad(&root, &["answer", "q1", "this"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert!(!root
        .join(".claude/squad/app/threads/t1.events.jsonl")
        .exists());
    assert!(state(&root, "needs-you.jsonl").contains("\"status\": \"answered\""));
    assert_eq!(
        fs::read_dir(root.join(".claude/squad/app/inbox"))
            .unwrap()
            .count(),
        1
    );
}

#[test]
fn a_failed_thread_event_leaves_no_ask_line_and_no_answered_line() {
    let root = world("order");
    put(&root, "app/threads/t1.events.jsonl", &ev(1, "t1"));
    put(&root, "app/threads/t2.events.jsonl", &ev(1, "t2"));
    let r = squad(&root, &["ask", "app", "one?", "--thread", "t2"], &LEAD);
    assert_eq!(r.code, "0", "{}", r.err);
    let before = state(&root, "needs-you.jsonl");
    let lock = |f: &str| {
        use std::os::unix::fs::PermissionsExt;
        let f = root.join(".claude/squad/app/threads").join(f);
        fs::set_permissions(f, fs::Permissions::from_mode(0o444)).unwrap();
    };
    lock("t1.events.jsonl");
    let r = squad(&root, &["ask", "app", "two?", "--thread", "t1"], &LEAD);
    assert_eq!(r.code, "1");
    assert!(r.err.starts_with("squad: ask: "), "{}", r.err);
    assert_eq!(state(&root, "needs-you.jsonl"), before);
    lock("t2.events.jsonl");
    let r = squad(&root, &["answer", "q1", "yes"], &[]);
    assert_eq!(r.code, "1");
    assert_eq!(state(&root, "needs-you.jsonl"), before);
}

#[test]
fn the_lead_chat_command_creates_the_file_once_and_names_the_thread() {
    let root = world("chatnew");
    let r = squad(&root, &["lead-chat", "app", "--json"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(
        json(&r),
        parse(r#"{"project": "app", "thread": "lead", "created": true}"#).unwrap()
    );
    assert_eq!(state(&root, "app/lead-thread"), "lead\n");
    assert!(!root.join(".claude/squad/app/threads").exists());
    let r = squad(&root, &["lead-chat", "app"], &LEAD);
    assert_eq!((r.code.as_str(), r.out.as_str()), ("0", "lead\n"));
    let r = squad(&root, &["lead-chat", "app", "--json"], &[]);
    assert!(r.out.contains("\"created\": false"), "{}", r.out);
    let r = squad(&root, &["lead-chat", "nope"], &[]);
    assert_eq!(r.code, "1");
    let r = squad(&root, &["lead-chat"], &[]);
    assert_eq!(r.code, "2");
}

#[test]
fn the_lead_chat_adopts_the_oldest_unresolved_thread_and_snapshot_only_reads() {
    let root = world("chatadopt");
    put(
        &root,
        "app/threads/t-b.events.jsonl",
        &ev(1, "t-b").replace("11:00:00", "12:00:00"),
    );
    put(&root, "app/threads/t-a.events.jsonl", &ev(1, "t-a"));
    put(&root, "app/threads/t-0.events.jsonl", &ev(1, "t-0"));
    let r = squad(&root, &["resolve", "app", "t-0"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let r = squad(&root, &["snapshot", "--json"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let snap = json(&r);
    let Some(Value::Arr(ps)) = snap.get("projects") else {
        panic!("{}", r.out)
    };
    assert_eq!(s(&ps[0], "lead_thread"), "t-a");
    assert!(!root.join(".claude/squad/app/lead-thread").exists());
    let r = squad(&root, &["status", "app", "--json"], &[]);
    assert!(json(&r).get("lead_thread").is_none());
    let r = squad(&root, &["lead-chat", "app", "--json"], &[]);
    assert_eq!(
        json(&r),
        parse(r#"{"project": "app", "thread": "t-a", "created": true}"#).unwrap()
    );
    assert_eq!(state(&root, "app/lead-thread"), "t-a\n");
}

#[test]
fn tell_posts_into_the_lead_chat_only_when_the_file_exists() {
    let root = world("chattell");
    put(&root, "app/lead.id", "s\n");
    let r = squad(&root, &["tell", "app", "before"], &[]);
    assert!(r.code == "0" || r.code == "3", "{}", r.err);
    assert!(!r.out.contains("\"thread\""), "{}", r.out);
    assert!(!root.join(".claude/squad/app/lead-thread").exists());
    assert!(!root.join(".claude/squad/app/threads").exists());
    let r = squad(&root, &["lead-chat", "app"], &[]);
    assert!(r.code == "0" || r.code == "3", "{}", r.err);
    let r = squad(&root, &["tell", "app", "hello lead"], &[]);
    assert!(r.code == "0" || r.code == "3", "{}", r.err);
    assert!(!r.out.contains("\"thread\""), "{}", r.out);
    let inbox = s(&json(&r), "inbox");
    let journal = state(&root, "app/threads/lead.events.jsonl");
    assert_eq!(journal.lines().count(), 1);
    let e = parse(journal.lines().next().unwrap()).unwrap();
    assert_eq!(
        (s(&e, "actor"), s(&e, "type"), s(&e, "text")),
        ("owner".into(), "message".into(), "hello lead".into())
    );
    assert_eq!(s(&e, "tell"), inbox.rsplit('/').next().unwrap());
}

#[test]
fn a_lead_cannot_resolve_the_lead_chat_and_the_refusal_names_it() {
    let root = world("chatresolve");
    let r = squad(&root, &["post", "app", "-", "x"], &LEAD);
    assert_eq!(r.code, "1");
    assert!(
        r.err
            .contains("FIX: find the lead chat with squad lead-chat <p>"),
        "{}",
        r.err
    );
    put(&root, "app/threads/lead.events.jsonl", &ev(1, "lead"));
    let r = squad(&root, &["resolve", "app", "lead"], &LEAD);
    assert!(r.code == "0" || r.code == "3", "{}", r.err);
    let root = world("chatresolve2");
    squad(&root, &["lead-chat", "app"], &[]);
    let r = squad(&root, &["post", "app", "-", "x"], &LEAD);
    assert!(
        r.err
            .contains("FIX: answer the owner in the lead chat: squad post <p> lead \"<text>\";"),
        "{}",
        r.err
    );
    let r = squad(&root, &["post", "app", "lead", "first answer"], &LEAD);
    assert!(r.code == "0" || r.code == "3", "{}", r.err);
    let r = squad(&root, &["resolve", "app", "lead"], &LEAD);
    assert_eq!(r.code, "1");
    assert_eq!(r.err, "squad: resolve: the lead chat stays open\n");
    let r = squad(&root, &["resolve", "app", "lead"], &[]);
    assert!(r.code == "0" || r.code == "3", "{}", r.err);
}

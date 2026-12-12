use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const NOW: &str = "2026-12-11T12:00:00Z";

fn world(name: &str) -> PathBuf {
    let d = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("squad-chief-ask-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let app = d.join(".claude/squad/app");
    fs::create_dir_all(&app).unwrap();
    fs::write(app.join("SQUAD.md"), "# squad: app\n\nrepos: app\n").unwrap();
    fs::create_dir_all(d.join("stub")).unwrap();
    // The stub agent prints stub/reply.txt and keeps the prompt it was given; any other call fails.
    let stub = d.join("stub/claude");
    fs::write(
        &stub,
        "#!/bin/sh\nd=$(dirname \"$0\")\n[ \"$1\" = -p ] || exit 1\ncat > \"$d/prompt.txt\"\necho x >> \"$d/calls.txt\"\nprintf '%s\\n' \"$@\" > \"$d/argv.txt\"\npwd > \"$d/cwd.txt\"\nls -ld . | cut -c1-10 > \"$d/mode.txt\"\n[ -f \"$d/grandchild\" ] && sleep 20 &\n[ -f \"$d/hang\" ] && sleep 30\ncat \"$d/reply.txt\"\n",
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

/// Writes machine.yaml with the given `spec.chief` lines and returns the variable that names it.
fn machine(root: &Path, chief: &str) -> (&'static str, String) {
    let f = root.join("machine.yaml");
    let lines: String = chief.lines().map(|l| format!("    {l}\n")).collect();
    fs::write(
        &f,
        format!(
            "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n  chief:\n{lines}"
        ),
    )
    .unwrap();
    ("SQUAD_MACHINE", f.display().to_string())
}

fn reply(root: &Path, text: &str) {
    fs::write(root.join("stub/reply.txt"), text).unwrap();
}

fn squad(root: &Path, args: &[&str]) -> Output {
    squad_env(root, args, &[])
}

fn squad_env(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    use std::os::unix::process::ExitStatusExt;
    let (code, so, se) = detached(root, args, env);
    Output {
        status: std::process::ExitStatus::from_raw(code.parse::<i32>().unwrap_or(255) << 8),
        stdout: so.into_bytes(),
        stderr: se.into_bytes(),
    }
}

fn owner(root: &Path, args: &[&str]) -> (String, String, String) {
    detached(root, args, &[])
}

fn detached(root: &Path, args: &[&str], extra: &[(&str, &str)]) -> (String, String, String) {
    let t = root.join("t");
    fs::create_dir_all(&t).unwrap();
    let _ = fs::remove_file(t.join("rc"));
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg("(/usr/bin/env -i \"$@\" </dev/null >\"$T/out\" 2>\"$T/err\"; echo $? >\"$T/rc.t\"; mv \"$T/rc.t\" \"$T/rc\") &")
        .arg("sh")
        .args([
            format!("SQUAD_ROOT={}", root.display()),
            format!("HOME={}", root.display()),
            "PATH=/usr/bin:/bin".to_string(),
            format!("SQUAD_NOW={NOW}"),
            format!("SQUAD_CLAUDE={}", root.join("stub/claude").display()),
            format!("LAUNCH_AGENTS_DIR={}", root.join("agents").display()),
        ])
        .args(extra.iter().map(|(k, v)| format!("{k}={v}")))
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
    let read = |f: &str| fs::read_to_string(t.join(f)).unwrap_or_default();
    (read("rc").trim().to_string(), read("out"), read("err"))
}

fn out(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn field(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn files(dir: &Path) -> Vec<String> {
    let mut all = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                todo.push(p);
            } else {
                let body = fs::read(&p).unwrap_or_default();
                all.push(format!("{} {}", p.display(), body.len()));
            }
        }
    }
    all.sort();
    all
}

const TWO_DRAFTS: &str = r#"{"answer": "app is idle", "drafts": [{"project": "app", "text": "ship the export"}, {"project": "nowhere", "text": "lost"}]}"#;

#[test]
fn ask_returns_the_answer_and_its_known_drafts_and_stores_them() {
    let root = world("shape");
    reply(&root, TWO_DRAFTS);
    let o = squad(
        &root,
        &["chief", "ask", "what", "is", "app", "doing?", "--json"],
    );
    let v = parse(out(&o).trim()).unwrap();
    assert_eq!(field(&v, "answer"), "app is idle");
    assert_eq!(field(&v, "turn"), "t1");
    let Some(Value::Arr(drafts)) = v.get("drafts") else {
        panic!("{v:?}")
    };
    assert_eq!(drafts.len(), 1);
    assert_eq!(
        (
            field(&drafts[0], "id"),
            field(&drafts[0], "project"),
            field(&drafts[0], "text")
        ),
        ("d1".into(), "app".into(), "ship the export".into())
    );
    let state = root.join(".claude/squad/chief");
    let d = parse(
        fs::read_to_string(state.join("drafts/d1.json"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert_eq!(
        (
            field(&d, "status"),
            field(&d, "created_at"),
            field(&d, "project")
        ),
        ("draft".into(), NOW.into(), "app".into())
    );
    let turn = parse(
        fs::read_to_string(state.join("conversation.jsonl"))
            .unwrap()
            .trim(),
    )
    .unwrap();
    assert_eq!(field(&turn, "question"), "what is app doing?");
    assert_eq!(field(&turn, "answer"), "app is idle");
}

#[test]
fn the_agent_gets_the_digest_on_stdin_and_no_tools_in_an_empty_folder() {
    let root = world("prompt");
    reply(&root, r#"{"answer": "first", "drafts": []}"#);
    out(&squad(&root, &["chief", "ask", "how many workers?"]));
    reply(&root, r#"{"answer": "second", "drafts": []}"#);
    out(&squad(&root, &["chief", "ask", "and the queue?"]));
    let prompt = fs::read_to_string(root.join("stub/prompt.txt")).unwrap();
    for want in [
        "status:",
        "queue:",
        "needs-you:",
        "app: 0 of",
        "and the queue?",
        "owner: how many workers?",
        "chief: first",
    ] {
        assert!(prompt.contains(want), "{want} missing from {prompt}");
    }
    let argv = fs::read_to_string(root.join("stub/argv.txt")).unwrap();
    assert_eq!(
        argv,
        "-p\n--permission-mode\nplan\n--tools\n\n--strict-mcp-config\n--mcp-config\n{\"mcpServers\":{}}\n--disable-slash-commands\n--setting-sources\n\n--no-session-persistence\n"
    );
    let cwd = fs::read_to_string(root.join("stub/cwd.txt")).unwrap();
    assert!(!cwd.trim().starts_with(root.to_str().unwrap()), "{cwd}");
    assert!(
        !Path::new(cwd.trim()).exists(),
        "the empty folder is removed"
    );
}

#[test]
fn a_reply_that_is_not_the_json_is_an_answer_with_no_drafts() {
    let root = world("plain");
    reply(&root, "Nothing is stuck.");
    let v = parse(out(&squad(&root, &["chief", "ask", "stuck?", "--json"])).trim()).unwrap();
    assert_eq!(field(&v, "answer"), "Nothing is stuck.");
    assert_eq!(v.get("drafts"), Some(&Value::Arr(vec![])));
    assert!(!root.join(".claude/squad/chief/drafts").exists());
}

#[test]
fn ask_alone_writes_nothing_into_any_lead_inbox_or_thread() {
    let root = world("quiet");
    let before = files(&root.join(".claude/squad/app"));
    reply(&root, TWO_DRAFTS);
    out(&squad(&root, &["chief", "ask", "tell app to ship"]));
    assert_eq!(files(&root.join(".claude/squad/app")), before);
    assert!(!root.join(".claude/squad/app/inbox").exists());
    assert!(!root.join(".claude/squad/app/threads").exists());
}

#[test]
fn send_tells_the_lead_once_and_marks_the_draft_sent() {
    let root = world("send");
    reply(&root, TWO_DRAFTS);
    out(&squad(&root, &["chief", "ask", "tell app to ship"]));
    let (code, so, se) = owner(&root, &["chief", "send", "d1", "--json"]);
    assert_eq!(code, "0", "{se}");
    let v = parse(so.trim()).unwrap();
    assert_eq!(
        (
            field(&v, "id"),
            field(&v, "status"),
            field(&v, "text"),
            field(&v, "sent_at")
        ),
        (
            "d1".into(),
            "sent".into(),
            "ship the export".into(),
            NOW.into()
        )
    );
    let inbox = files(&root.join(".claude/squad/app/inbox"));
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    let stored = fs::read_to_string(root.join(".claude/squad/chief/drafts/d1.json")).unwrap();
    assert!(stored.contains("\"status\": \"sent\""), "{stored}");
    let (code, _, se) = owner(&root, &["chief", "send", "d1"]);
    assert_eq!(code, "1");
    assert!(se.contains("draft d1 is sent"), "{se}");
    assert_eq!(files(&root.join(".claude/squad/app/inbox")), inbox);
}

#[test]
fn send_refuses_an_unknown_id_and_a_path() {
    let root = world("unknown");
    for id in ["d9", "../x", "d1.json"] {
        let (code, _, se) = owner(&root, &["chief", "send", id]);
        assert_eq!(code, "1", "{id}: {se}");
        assert!(se.contains("unknown draft"), "{id}: {se}");
    }
    assert_eq!(squad(&root, &["chief", "ask"]).status.code(), Some(2));
}

#[test]
fn the_chief_folder_does_not_disturb_status_or_the_timed_loop() {
    let root = world("coexist");
    reply(&root, TWO_DRAFTS);
    out(&squad(&root, &["chief", "ask", "q"]));
    out(&squad(&root, &["status", "--json"]));
    out(&squad(&root, &["needs-you", "--json"]));
}

fn draft_file(root: &Path, project: &str) {
    let d = root.join(".claude/squad/chief/drafts");
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("d1.json"),
        format!("{{\"id\": \"d1\", \"project\": \"{project}\", \"text\": \"go\", \"created_at\": \"{NOW}\", \"status\": \"draft\"}}\n"),
    )
    .unwrap();
}

#[test]
fn send_from_an_agent_is_refused_and_writes_nothing() {
    let root = world("agent");
    reply(&root, TWO_DRAFTS);
    out(&squad(&root, &["chief", "ask", "q"]));
    let before = files(&root.join(".claude/squad"));
    for var in [
        "CLAUDECODE",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_ENTRYPOINT",
    ] {
        let o = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(["chief", "send", "d1"])
            .env("SQUAD_ROOT", &root)
            .env("SQUAD_CLAUDE", root.join("stub/claude"))
            .env(var, "1")
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(1), "{var}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("only the owner sends"),
            "{var}"
        );
    }
    assert_eq!(files(&root.join(".claude/squad")), before);
}

#[test]
fn a_failed_send_puts_the_draft_back_without_a_stale_sent_at() {
    let root = world("failed");
    draft_file(&root, "gone");
    let (code, _, se) = owner(&root, &["chief", "send", "d1"]);
    assert_eq!(code, "1", "{se}");
    let stored = fs::read_to_string(root.join(".claude/squad/chief/drafts/d1.json")).unwrap();
    assert!(
        stored.contains("\"status\": \"draft\"") && !stored.contains("sent_at"),
        "{stored}"
    );
}

#[test]
fn drafts_only_for_projects_tell_can_reach_and_a_chief_project_is_refused() {
    let root = world("reach");
    fs::create_dir_all(root.join(".claude/squad/inbox")).unwrap();
    fs::write(root.join(".claude/squad/inbox/x"), "x").unwrap();
    reply(
        &root,
        r#"{"answer": "a", "drafts": [{"project": "inbox", "text": "x"}, {"project": "chief", "text": "x"}]}"#,
    );
    let v = parse(out(&squad(&root, &["chief", "ask", "q", "--json"])).trim()).unwrap();
    assert_eq!(v.get("drafts"), Some(&Value::Arr(vec![])));
    fs::create_dir_all(root.join(".claude/squad/chief")).unwrap();
    fs::write(
        root.join(".claude/squad/chief/SQUAD.md"),
        "# squad: chief\n\nrepos: x\n",
    )
    .unwrap();
    let o = squad(&root, &["chief", "ask", "q"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("collides"));
}

#[test]
fn a_grandchild_holding_the_pipe_does_not_stall_ask() {
    let root = world("grandchild");
    reply(&root, r#"{"answer": "ok", "drafts": []}"#);
    fs::write(root.join("stub/grandchild"), "").unwrap();
    let t = std::time::Instant::now();
    let v = parse(out(&squad(&root, &["chief", "ask", "q", "--json"])).trim()).unwrap();
    assert_eq!(field(&v, "answer"), "ok");
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
}

#[test]
fn a_hung_agent_is_killed_at_the_timeout() {
    let root = world("hang");
    reply(&root, "x");
    fs::write(root.join("stub/hang"), "").unwrap();
    let t = std::time::Instant::now();
    let (k, v) = machine(&root, "timeoutSeconds: 1");
    let o = squad_env(&root, &["chief", "ask", "q"], &[(k, &v)]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("in time"));
    assert!(t.elapsed().as_secs() < 15);
}

#[test]
fn the_plain_form_prints_no_terminal_control_characters() {
    let root = world("plain-text");
    reply(
        &root,
        "{\"answer\": \"hi \\u001b[2Jthere\", \"drafts\": [{\"project\": \"app\", \"text\": \"go \\u0007now\"}]}",
    );
    let text = out(&squad(&root, &["chief", "ask", "q"]));
    assert!(
        !text.contains('\u{1b}') && !text.contains('\u{7}'),
        "{text:?}"
    );
    assert!(text.contains("hi [2Jthere") && text.contains("go now"));
    let v = parse(out(&squad(&root, &["chief", "ask", "q", "--json"])).trim()).unwrap();
    assert!(
        field(&v, "answer").contains('\u{1b}'),
        "json keeps the bytes"
    );
}

#[test]
fn a_null_answer_is_said_plainly() {
    let root = world("null");
    reply(&root, r#"{"answer": null, "drafts": []}"#);
    let text = out(&squad(&root, &["chief", "ask", "q"]));
    assert!(
        text.contains("no text answer") && !text.contains("null"),
        "{text}"
    );
}

fn as_agent(root: &Path, args: &[&str]) -> Output {
    squad_env(root, args, &[("CLAUDECODE", "1")])
}

fn state(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(".claude/squad").join(rel)).unwrap_or_default()
}

#[test]
fn goals_and_memory_reach_the_prompt_and_remember_lines_are_appended() {
    let root = world("notes");
    let (code, _, se) = owner(&root, &["chief", "goals", "keep", "app", "green"]);
    assert_eq!(code, "0", "{se}");
    reply(
        &root,
        r#"{"answer": "ok", "remember": ["app was red\non Monday", "b", "c", "d"]}"#,
    );
    let v = parse(out(&squad(&root, &["chief", "ask", "q", "--json"])).trim()).unwrap();
    assert_eq!(
        (field(&v, "kind"), field(&v, "turn")),
        ("ask".into(), "t1".into())
    );
    let Some(Value::Arr(r)) = v.get("remembered") else {
        panic!("{v:?}")
    };
    assert_eq!(r.len(), 3);
    assert_eq!(
        state(&root, "chief/memory.md"),
        "- 2026-12-11 t1 app was red on Monday\n- 2026-12-11 t1 b\n- 2026-12-11 t1 c\n"
    );
    out(&squad(&root, &["chief", "ask", "again"]));
    let prompt = fs::read_to_string(root.join("stub/prompt.txt")).unwrap();
    assert!(
        prompt.contains("keep app green") && prompt.contains("- 2026-12-11 t1 b"),
        "{prompt}"
    );
    assert!(prompt.contains("the chief's own notes"), "{prompt}");
    let m = parse(out(&squad(&root, &["chief", "memory", "--json"])).trim()).unwrap();
    assert!(matches!(m.get("memory"), Some(Value::Arr(a)) if a.len() == 6));
    let g = parse(out(&squad(&root, &["chief", "goals", "--json"])).trim()).unwrap();
    assert_eq!(field(&g, "goals"), "keep app green");
}

#[test]
fn an_agent_cannot_set_goals_or_edit_the_memory() {
    let root = world("agent-notes");
    reply(&root, r#"{"answer": "ok", "remember": ["keep"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let before = files(&root.join(".claude/squad/chief"));
    for args in [
        vec!["chief", "goals", "new", "goal"],
        vec!["chief", "goals", "--clear"],
        vec!["chief", "memory", "--forget", "1"],
        vec!["chief", "memory", "--forget-id", "0000000000000000"],
        vec!["chief", "memory", "--clear"],
    ] {
        let o = as_agent(&root, &args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("only the owner"),
            "{args:?}"
        );
    }
    assert_eq!(files(&root.join(".claude/squad/chief")), before);
    // reading is open to anyone
    out(&as_agent(&root, &["chief", "memory"]));
    out(&as_agent(&root, &["chief", "goals"]));
}

#[test]
fn the_owner_can_forget_a_line_and_clear_goals_and_memory() {
    let root = world("forget");
    reply(&root, r#"{"answer": "ok", "remember": ["a", "b"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let (c, _, se) = owner(&root, &["chief", "memory", "--forget", "1"]);
    assert_eq!(c, "0", "{se}");
    assert_eq!(state(&root, "chief/memory.md"), "- 2026-12-11 t1 b\n");
    assert_eq!(owner(&root, &["chief", "memory", "--forget", "9"]).0, "1");
    assert_eq!(owner(&root, &["chief", "memory", "--clear"]).0, "0");
    assert!(state(&root, "chief/memory.md").is_empty());
    owner(&root, &["chief", "goals", "x"]);
    owner(&root, &["chief", "goals", "--clear"]);
    assert!(state(&root, "chief/goals.md").is_empty());
    let long = "g".repeat(4001);
    assert_eq!(owner(&root, &["chief", "goals", &long]).0, "1");
}

#[test]
fn a_quiet_wake_stores_no_turn_and_a_wake_with_an_answer_stores_a_wake_turn() {
    let root = world("wake");
    reply(
        &root,
        r#"{"answer": "", "drafts": [], "remember": ["all calm"]}"#,
    );
    let v = parse(out(&squad(&root, &["chief", "wake", "--json"])).trim()).unwrap();
    assert_eq!(v.get("quiet"), Some(&Value::Bool(true)));
    assert_eq!(
        (field(&v, "kind"), v.get("version")),
        ("wake".into(), Some(&Value::int(1)))
    );
    assert!(state(&root, "chief/conversation.jsonl").is_empty());
    assert_eq!(state(&root, "chief/woke_at").trim(), NOW);
    let prompt = fs::read_to_string(root.join("stub/prompt.txt")).unwrap();
    assert!(prompt.contains("Heartbeat."), "{prompt}");
    reply(&root, TWO_DRAFTS);
    let v = parse(out(&squad(&root, &["chief", "wake", "--json"])).trim()).unwrap();
    assert_eq!(v.get("quiet"), Some(&Value::Bool(false)));
    assert_eq!(field(&v, "answer"), "app is idle");
    assert_eq!(field(&v, "turn"), "t1");
    let row = parse(state(&root, "chief/conversation.jsonl").trim()).unwrap();
    assert_eq!(field(&row, "kind"), "wake");
}

fn calls(root: &Path) -> usize {
    fs::read_to_string(root.join("stub/calls.txt")).map_or(0, |s| s.lines().count())
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let end = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !done() {
        assert!(std::time::Instant::now() < end, "waited for {what}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn the_watch_pass_starts_a_heartbeat_only_when_configured_and_due_and_not_twice() {
    let root = world("beat");
    reply(&root, r#"{"answer": "", "drafts": []}"#);
    let watch = |env: &[(&str, &str)]| {
        let o = squad_env(&root, &["watch", "app"], env);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    };
    watch(&[]);
    let (k, off) = machine(&root, "wakeMinutes: 0");
    watch(&[(k, &off)]);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(calls(&root), 0, "off by default and with wakeMinutes 0");
    let (k, on) = machine(&root, "wakeMinutes: 15");
    watch(&[(k, &on)]);
    wait_for("the first heartbeat", || calls(&root) == 1);
    watch(&[(k, &on)]);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(calls(&root), 1, "not twice inside the interval");
    watch(&[(k, &on), ("SQUAD_NOW", "2026-12-11T12:10:00Z")]);
    std::thread::sleep(std::time::Duration::from_millis(500));
    assert_eq!(calls(&root), 1, "10 minutes is inside 15");
    watch(&[(k, &on), ("SQUAD_NOW", "2026-12-11T12:20:00Z")]);
    wait_for("the second heartbeat", || calls(&root) >= 2);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(calls(&root), 2);
}

#[test]
fn a_chief_that_is_off_refuses_every_chief_command_and_writes_nothing() {
    let root = world("off");
    let (k, v) = machine(&root, "enabled: false");
    let before = files(&root.join(".claude/squad"));
    for args in [
        vec!["chief", "ask", "q"],
        vec!["chief", "send", "d1"],
        vec!["chief", "wake"],
        vec!["chief", "goals", "x"],
        vec!["chief", "goals"],
        vec!["chief", "memory"],
        vec!["chief", "memory", "--clear"],
    ] {
        let o = squad_env(&root, &args, &[(k, &v)]);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&o.stderr),
            "squad: chief: the chief is off in machine.yaml\n",
            "{args:?}"
        );
    }
    assert_eq!(files(&root.join(".claude/squad")), before);
    assert!(!root.join("stub/calls.txt").exists());
    let st = parse(out(&squad_env(&root, &["chief", "status"], &[(k, &v)])).trim()).unwrap();
    assert_eq!(st.get("enabled"), Some(&Value::Bool(false)));
}

#[test]
fn with_memory_off_remember_lines_are_dropped_and_memory_stays_out_of_the_prompt() {
    let root = world("nomem");
    fs::create_dir_all(root.join(".claude/squad/chief")).unwrap();
    fs::write(
        root.join(".claude/squad/chief/memory.md"),
        "- 2026-12-01 old secret note\n",
    )
    .unwrap();
    reply(&root, r#"{"answer": "ok", "remember": ["new note"]}"#);
    let (k, v) = machine(&root, "memory: false");
    let r = parse(
        out(&squad_env(
            &root,
            &["chief", "ask", "q", "--json"],
            &[(k, &v)],
        ))
        .trim(),
    )
    .unwrap();
    assert_eq!(r.get("remembered"), Some(&Value::Arr(vec![])));
    let prompt = fs::read_to_string(root.join("stub/prompt.txt")).unwrap();
    assert!(!prompt.contains("old secret note"), "{prompt}");
    assert_eq!(
        state(&root, "chief/memory.md"),
        "- 2026-12-01 old secret note\n"
    );
    let st = parse(out(&squad_env(&root, &["chief", "status"], &[(k, &v)])).trim()).unwrap();
    assert_eq!(st.get("memory"), Some(&Value::Bool(false)));
}

#[test]
fn a_bad_chief_key_is_refused_with_file_and_line() {
    let root = world("bad");
    for (lines, want) in [
        (
            "wakeMinutes: 5",
            "machine.yaml:7: spec.chief.wakeMinutes is 5, not 0 or a whole number from 15 to 1440",
        ),
        (
            "timeoutSeconds: 0",
            "machine.yaml:7: spec.chief.timeoutSeconds is 0, not a whole number from 1 to 3600",
        ),
        (
            "enabled: yes",
            "machine.yaml:7: spec.chief.enabled is yes, not true or false",
        ),
        ("wake: 15", "machine.yaml:7: unknown key spec.chief.wake"),
    ] {
        let (k, v) = machine(&root, lines);
        let o = squad_env(&root, &["chief", "status"], &[(k, &v)]);
        assert_eq!(o.status.code(), Some(1), "{lines}");
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        assert!(err.contains(want), "{lines}: {err}");
    }
    let (k, v) = machine(&root, "wakeMinutes: 15\ntimeoutSeconds: 60");
    let st = parse(out(&squad_env(&root, &["chief", "status"], &[(k, &v)])).trim()).unwrap();
    assert_eq!(st.get("wakeMinutes"), Some(&Value::int(15)));
    assert_eq!(st.get("timeoutSeconds"), Some(&Value::int(60)));
}

#[test]
fn ask_from_an_agent_is_refused_and_runs_no_agent() {
    let root = world("agent-ask");
    reply(&root, TWO_DRAFTS);
    let before = files(&root.join(".claude/squad"));
    let o = as_agent(&root, &["chief", "ask", "q"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("only the owner asks"));
    assert!(!root.join("stub/calls.txt").exists());
    assert_eq!(files(&root.join(".claude/squad")), before);
}

#[test]
fn a_question_over_4000_characters_is_refused() {
    let root = world("long-question");
    reply(&root, r#"{"answer": "ok", "drafts": []}"#);
    let o = squad(&root, &["chief", "ask", &"q".repeat(4001)]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("at most 4000 characters"));
    assert_eq!(calls(&root), 0);
    out(&squad(&root, &["chief", "ask", &"q".repeat(4000)]));
    assert_eq!(calls(&root), 1);
}

#[test]
fn a_wake_from_an_agent_runs_only_as_the_watchs_own_fresh_heartbeat() {
    let root = world("agent-wake");
    reply(&root, r#"{"answer": "", "drafts": []}"#);
    let o = as_agent(&root, &["chief", "wake"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("only the owner runs a wake"));
    assert_eq!(calls(&root), 0);
    let chief = root.join(".claude/squad/chief");
    fs::create_dir_all(&chief).unwrap();
    fs::write(chief.join("woke_at"), format!("{NOW}\nheartbeat\n")).unwrap();
    let late = [("CLAUDECODE", "1"), ("SQUAD_NOW", "2026-12-11T12:05:00Z")];
    assert_eq!(
        squad_env(&root, &["chief", "wake"], &late).status.code(),
        Some(1)
    );
    assert_eq!(calls(&root), 0);
    out(&squad(&root, &["chief", "wake"]));
    assert_eq!(calls(&root), 1);
    fs::remove_file(chief.join("woke_at")).unwrap();
    let (k, on) = machine(&root, "wakeMinutes: 15");
    let o = squad_env(&root, &["watch", "app"], &[(k, &on), ("CLAUDECODE", "1")]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    wait_for("the heartbeat", || calls(&root) == 2);
    assert_eq!(as_agent(&root, &["chief", "wake"]).status.code(), Some(1));
    assert_eq!(calls(&root), 2);
}

#[test]
fn only_an_ask_turn_writes_memory() {
    let root = world("wake-memory");
    fs::create_dir_all(root.join(".claude/squad/chief")).unwrap();
    fs::write(
        root.join(".claude/squad/chief/memory.md"),
        "- 2026-12-01 old line without an id\n",
    )
    .unwrap();
    reply(
        &root,
        r#"{"answer": "hi", "drafts": [], "remember": ["from the wake"]}"#,
    );
    let v = parse(out(&squad(&root, &["chief", "wake", "--json"])).trim()).unwrap();
    assert_eq!(v.get("remembered"), Some(&Value::Arr(vec![])));
    assert_eq!(
        state(&root, "chief/memory.md"),
        "- 2026-12-01 old line without an id\n"
    );
    reply(&root, r#"{"answer": "hi", "remember": ["from the owner"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    assert_eq!(
        state(&root, "chief/memory.md"),
        "- 2026-12-01 old line without an id\n- 2026-12-11 t2 from the owner\n"
    );
    let m = parse(out(&squad(&root, &["chief", "memory", "--json"])).trim()).unwrap();
    assert!(matches!(m.get("memory"), Some(Value::Arr(a)) if a.len() == 2));
}

#[test]
fn the_agent_runs_in_a_private_folder_with_an_unguessable_name() {
    let root = world("folder");
    reply(&root, r#"{"answer": "ok", "drafts": []}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let cwd = fs::read_to_string(root.join("stub/cwd.txt")).unwrap();
    let name = Path::new(cwd.trim())
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let hex = name.strip_prefix("squad-chief-").unwrap();
    assert!(
        hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
        "{name}"
    );
    assert!(!name.contains(&std::process::id().to_string()));
    let mode = fs::read_to_string(root.join("stub/mode.txt")).unwrap();
    assert_eq!(mode.trim(), "drwx------");
}

#[test]
fn a_draft_for_an_unreachable_project_is_reported_as_dropped() {
    let root = world("dropped");
    reply(&root, TWO_DRAFTS);
    let v = parse(out(&squad(&root, &["chief", "ask", "q", "--json"])).trim()).unwrap();
    let Some(Value::Arr(d)) = v.get("dropped") else {
        panic!("{v:?}")
    };
    assert_eq!(d.len(), 1);
    assert_eq!(field(&d[0], "project"), "nowhere");
    assert!(!field(&d[0], "reason").is_empty());
    let text = out(&squad(&root, &["chief", "ask", "q"]));
    assert!(text.contains("dropped draft for nowhere: "), "{text}");
    reply(&root, r#"{"answer": "a", "drafts": []}"#);
    let v = parse(out(&squad(&root, &["chief", "ask", "q", "--json"])).trim()).unwrap();
    assert_eq!(v.get("dropped"), Some(&Value::Arr(vec![])));
}

#[test]
fn a_wake_without_goals_says_so_and_reports_it_in_json() {
    let root = world("no-goals");
    reply(&root, r#"{"answer": "", "drafts": []}"#);
    let o = squad(&root, &["chief", "wake", "--json"]);
    let v = parse(out(&o).trim()).unwrap();
    assert_eq!(v.get("goals"), Some(&Value::Bool(false)));
    assert!(String::from_utf8_lossy(&o.stderr).contains(
        "squad: chief: no goals set (squad chief goals \"<text>\"); the heartbeat has nothing to compare against"
    ));
    assert_eq!(owner(&root, &["chief", "goals", "keep", "green"]).0, "0");
    let o = squad_env(
        &root,
        &["chief", "wake", "--json"],
        &[("SQUAD_NOW", "2026-12-11T13:00:00Z")],
    );
    let v = parse(out(&o).trim()).unwrap();
    assert_eq!(v.get("goals"), Some(&Value::Bool(true)));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("no goals set"));
}

#[test]
fn the_chief_folder_and_its_files_are_private() {
    let root = world("private");
    reply(
        &root,
        r#"{"answer": "a", "drafts": [{"project": "app", "text": "go"}], "remember": ["n"]}"#,
    );
    out(&squad(&root, &["chief", "ask", "q"]));
    out(&squad(&root, &["chief", "wake"]));
    let mode = |p: &str| {
        fs::metadata(root.join(".claude/squad").join(p))
            .unwrap()
            .permissions()
            .mode()
            & 0o777
    };
    for dir in ["chief", "chief/drafts"] {
        assert_eq!(mode(dir), 0o700, "{dir}");
    }
    for f in [
        "chief/conversation.jsonl",
        "chief/memory.md",
        "chief/drafts/d1.json",
        "chief/woke_at",
        "chief/wake.run.lock",
    ] {
        assert_eq!(mode(f), 0o600, "{f}");
    }
}

fn notes(root: &Path) -> Vec<(String, String)> {
    let m = parse(out(&squad(root, &["chief", "memory", "--json"])).trim()).unwrap();
    let Some(Value::Arr(a)) = m.get("notes") else {
        panic!("no notes");
    };
    let Some(Value::Arr(plain)) = m.get("memory") else {
        panic!("no memory");
    };
    assert_eq!(a.len(), plain.len());
    a.iter()
        .map(|n| (field(n, "id"), field(n, "text")))
        .collect()
}

fn id_of(list: &[(String, String)], word: &str) -> String {
    list.iter()
        .find(|(_, t)| t.ends_with(word))
        .map(|(i, _)| i.clone())
        .unwrap()
}

#[test]
fn every_note_has_a_stable_id_that_survives_a_rewrite() {
    let root = world("note-ids");
    reply(&root, r#"{"answer": "ok", "remember": ["a", "b", "c"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let first = notes(&root);
    assert_eq!(first.len(), 3);
    let mut ids: Vec<&String> = first.iter().map(|(i, _)| i).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 3);
    assert!(first
        .iter()
        .all(|(i, _)| i.len() == 16 && i.bytes().all(|c| c.is_ascii_hexdigit())));
    let (b, c) = (id_of(&first, " b"), id_of(&first, " c"));
    let (code, _, se) = owner(
        &root,
        &["chief", "memory", "--forget-id", &id_of(&first, " a")],
    );
    assert_eq!(code, "0", "{se}");
    reply(&root, r#"{"answer": "ok", "remember": ["d"]}"#);
    out(&squad(&root, &["chief", "ask", "q2"]));
    let after = notes(&root);
    assert_eq!(after.len(), 3);
    assert_eq!(id_of(&after, " b"), b);
    assert_eq!(id_of(&after, " c"), c);
}

#[test]
fn forget_id_removes_the_chosen_note_after_a_chief_turn_shifted_the_lines() {
    let root = world("note-race");
    reply(&root, r#"{"answer": "ok", "remember": ["a", "b", "c"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let read = notes(&root);
    let b = id_of(&read, " b");
    fs::write(
        root.join(".claude/squad/chief/memory.md"),
        format!(
            "- 2026-12-11 t0 new\n{}\n",
            state(&root, "chief/memory.md").trim_end()
        ),
    )
    .unwrap();
    let (code, so, se) = owner(&root, &["chief", "memory", "--forget-id", &b, "--json"]);
    assert_eq!(code, "0", "{se}");
    let v = parse(so.trim()).unwrap();
    assert!(matches!(v.get("notes"), Some(Value::Arr(a)) if a.len() == 3));
    assert_eq!(
        state(&root, "chief/memory.md"),
        "- 2026-12-11 t0 new\n- 2026-12-11 t1 a\n- 2026-12-11 t1 c\n"
    );
}

#[test]
fn an_unknown_note_id_exits_one_with_one_line_and_changes_nothing() {
    let root = world("note-unknown");
    reply(&root, r#"{"answer": "ok", "remember": ["a", "b"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let before = state(&root, "chief/memory.md");
    let (code, _, se) = owner(
        &root,
        &["chief", "memory", "--forget-id", "deadbeefdeadbeef"],
    );
    assert_eq!(code, "1");
    assert_eq!(
        se.trim(),
        "squad: chief: no memory note with id deadbeefdeadbeef"
    );
    assert_eq!(state(&root, "chief/memory.md"), before);
}

#[test]
fn an_agent_gets_the_forget_refusal_for_forget_id_and_forget_n_still_works() {
    let root = world("note-agent");
    reply(&root, r#"{"answer": "ok", "remember": ["a", "b"]}"#);
    out(&squad(&root, &["chief", "ask", "q"]));
    let list = notes(&root);
    let before = state(&root, "chief/memory.md");
    let by_id = as_agent(&root, &["chief", "memory", "--forget-id", &list[0].0]);
    let by_n = as_agent(&root, &["chief", "memory", "--forget", "1"]);
    assert_eq!(by_id.status.code(), Some(1));
    assert_eq!(by_id.stderr, by_n.stderr);
    assert_eq!(state(&root, "chief/memory.md"), before);
    let (code, _, se) = owner(&root, &["chief", "memory", "--forget", "1"]);
    assert_eq!(code, "0", "{se}");
    assert_eq!(state(&root, "chief/memory.md"), "- 2026-12-11 t1 b\n");
}

#[test]
fn identical_note_lines_share_an_id_and_forgetting_it_removes_the_first_one() {
    let root = world("note-dupes");
    fs::create_dir_all(root.join(".claude/squad/chief")).unwrap();
    fs::write(
        root.join(".claude/squad/chief/memory.md"),
        "- x\n- y\n- x\n",
    )
    .unwrap();
    let list = notes(&root);
    assert_eq!(list[0].0, list[2].0);
    let (code, _, se) = owner(&root, &["chief", "memory", "--forget-id", &list[0].0]);
    assert_eq!(code, "0", "{se}");
    assert_eq!(state(&root, "chief/memory.md"), "- y\n- x\n");
}

#[test]
fn attached_text_reaches_the_agent_and_the_turn_records_the_files() {
    let root = world("attach");
    reply(&root, TWO_DRAFTS);
    fs::write(root.join("notes.txt"), "the plan\nsecond line\n").unwrap();
    fs::write(root.join("b.md"), "# heading\n").unwrap();
    let (n, b) = (root.join("notes.txt"), root.join("b.md"));
    let (n, b) = (n.to_str().unwrap(), b.to_str().unwrap());
    let o = squad(
        &root,
        &[
            "chief",
            "ask",
            "read",
            "this",
            "--attach",
            n,
            &format!("--attach={b}"),
            "--json",
        ],
    );
    let v = parse(out(&o).trim()).unwrap();
    assert_eq!(field(&v, "answer"), "app is idle");
    let prompt = fs::read_to_string(root.join("stub/prompt.txt")).unwrap();
    let q = prompt.find("== question ==\nread this\n").unwrap();
    let at = prompt.find("== attached file: notes.txt").unwrap();
    assert!(at > q, "{prompt}");
    assert!(
        prompt.contains("```text\nthe plan\nsecond line\n```"),
        "{prompt}"
    );
    assert!(prompt.contains("== attached file: b.md"), "{prompt}");
    assert!(!prompt.contains(n), "{prompt}");
    let h = squad(&root, &["chief", "history", "--json"]);
    let h = parse(out(&h).trim()).unwrap();
    let Some(Value::Arr(turns)) = h.get("turns") else {
        panic!("{h:?}")
    };
    assert_eq!(field(&turns[0], "question"), "read this");
    assert_eq!(
        turns[0].get("attachments"),
        Some(
            &parse(r#"[{"name": "notes.txt", "bytes": 21}, {"name": "b.md", "bytes": 10}]"#)
                .unwrap()
        )
    );
    reply(&root, TWO_DRAFTS);
    out(&squad(&root, &["chief", "ask", "again"]));
    let h = parse(out(&squad(&root, &["chief", "history", "--json"])).trim()).unwrap();
    let Some(Value::Arr(turns)) = h.get("turns") else {
        panic!("{h:?}")
    };
    assert!(turns[1].get("attachments").is_none());
}

#[test]
fn a_bad_attachment_exits_1_and_the_agent_never_runs() {
    let root = world("attach-bad");
    reply(&root, TWO_DRAFTS);
    let p = |name: &str| root.join(name).display().to_string();
    fs::write(root.join("bin.dat"), [0xffu8, 0xfe, 0x00]).unwrap();
    fs::write(root.join("big.txt"), vec![b'a'; 64 * 1024 + 1]).unwrap();
    fs::write(root.join("ok.txt"), vec![b'a'; 64 * 1024]).unwrap();
    fs::write(
        root.join("key.txt"),
        concat!("token sk", "-abcdefghijklmnopqrstuvwxyz0123\n"),
    )
    .unwrap();
    fs::create_dir_all(root.join("dir")).unwrap();
    let cases = [
        (
            p("gone.txt"),
            format!("squad: chief: no file {}\n", p("gone.txt")),
        ),
        (p("dir"), format!("squad: chief: no file {}\n", p("dir"))),
        (
            p("bin.dat"),
            "squad: chief: bin.dat is not text; the chief reads text only\n".into(),
        ),
        (
            p("big.txt"),
            "squad: chief: big.txt is over 64 KB; attach the part that matters\n".into(),
        ),
    ];
    for (path, want) in cases {
        let (code, so, se) = owner(&root, &["chief", "ask", "q", "--attach", &path]);
        assert_eq!(
            (code.as_str(), so.as_str(), se.as_str()),
            ("1", "", want.as_str())
        );
    }
    let (code, _, se) = owner(&root, &["chief", "ask", "q", "--attach", &p("key.txt")]);
    assert_eq!(code, "1");
    assert!(
        se.starts_with("squad: chief: key.txt holds a secret (")
            && se.ends_with("); attach it without the value\n"),
        "{se}"
    );
    fs::write(
        root.join("ctl.txt"),
        concat!("token sk-\u{1}", "abcdefghijklmnopqrstuvwxyz0123\n"),
    )
    .unwrap();
    let (code, so, se) = owner(&root, &["chief", "ask", "q", "--attach", &p("ctl.txt")]);
    assert_eq!(
        (code.as_str(), so.as_str(), se.as_str()),
        (
            "1",
            "",
            "squad: chief: ctl.txt holds control characters; attach plain text\n"
        )
    );
    let all = [p("ok.txt"), p("ok.txt"), p("ok.txt"), p("ok.txt")];
    let mut argv = vec!["chief", "ask", "q"];
    for f in &all {
        argv.push("--attach");
        argv.push(f);
    }
    let (code, _, se) = owner(&root, &argv);
    assert_eq!(code, "1");
    assert_eq!(
        se,
        "squad: chief: ok.txt takes the files over 200 KB in all; attach less\n"
    );
    assert_eq!(calls(&root), 0);
    assert_eq!(
        squad(&root, &["chief", "history", "--json"]).status.code(),
        Some(0)
    );
    assert!(!root.join(".claude/squad/chief/conversation.jsonl").exists());
    let (code, _, se) = owner(&root, &["chief", "ask", "q", "--attach"]);
    assert_eq!(code, "2");
    assert!(
        se.starts_with("usage: squad chief ask <text> [--attach <file>]... [--json]"),
        "{se}"
    );
    let (code, _, _) = owner(&root, &["chief", "ask", "q", "--attach="]);
    assert_eq!(code, "2");
    let (code, _, _) = owner(&root, &["chief", "status", "--attach", &p("ok.txt")]);
    assert_eq!(code, "2");
    assert_eq!(calls(&root), 0);
}

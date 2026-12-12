use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const STUB: &str = r#"#!/bin/sh
printf '%s SQUAD_PROJECT=%s\n' "$*" "$SQUAD_PROJECT" >> "$(dirname "$0")/claude.log"
case "$1" in
  --bg) echo "Started in the background. claude attach abc12345" ;;
  agents) cat "$(dirname "$0")/agents.json" 2>/dev/null || echo "[]" ;;
esac
"#;
const START: &str = "You are squad-p. SQUAD.md, the skill it names and memory.md in .claude/squad/p/ come with every turn; read them now, then wait for the owner's tasks with a Monitor on `bin/squad wait p`. After each step run `bin/squad now p \"<what you do now, one line>\"`.";
const REVIVE: &str = "You are squad-p, back after a restart; this session holds your earlier conversation. Re-read LEAD.md and memory.md in .claude/squad/p/, run `bin/squad inbox p` and `bin/squad status p`, run each interrupted worker again once with `bin/squad run p <key>`, then wait with a Monitor on `bin/squad wait p`. After each step run `bin/squad now p \"<what you do now, one line>\"`.";
const FRESH: &str = "You are squad-p, started fresh because the last lead's context degraded; you do not have its conversation. SQUAD.md, the skill it names and memory.md in .claude/squad/p/ come with every turn; read them now, run `bin/squad inbox p` and `bin/squad status p`, run each interrupted worker again once with `bin/squad run p <key>`, then wait with a Monitor on `bin/squad wait p`. After each step run `bin/squad now p \"<what you do now, one line>\"`.";
const SQUAD_MD: &str = "# squad: p\n\nrepos: app\nskill: .claude/skills/squad-lead/SKILL.md\n\nYou are the squad lead of p. squad-guard puts the skill named above into every turn; it is how you work. After each step run `bin/squad now p \"<what you do now, one line>\"`.\n";
const DETACHED_FROM_CALLERS: &str = "d=$(dirname \"$SQUAD_CLAUDE\"); ( sleep 0.3; \"$0\" \"$@\" >\"$d/run.out\" 2>\"$d/run.err\"; echo $? >\"$d/run.tmp\"; mv \"$d/run.tmp\" \"$d/run.code\" ) >/dev/null 2>&1 &";

struct Run {
    code: i32,
    out: String,
    err: String,
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-lead-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad")).unwrap();
    fs::create_dir_all(d.join("stub")).unwrap();
    let claude = d.join("stub/claude");
    fs::write(&claude, STUB).unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn state(root: &Path, rel: &str) -> PathBuf {
    root.join(".claude/squad").join(rel)
}

fn command(root: &Path, extra: &[(&str, &str)]) -> Command {
    let mut c = Command::new("/bin/sh");
    c.current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("SQUAD_CLAUDE", root.join("stub/claude"))
        .env("LAUNCH_AGENTS_DIR", root.join("stub"))
        .env("TZ", "UTC");
    for k in [
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDECODE",
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDE_JOB_DIR",
        "SQUAD_KEY",
        "SQUAD_PROJECT",
        "SQUAD_ROLE",
        "SQUAD_MACHINE",
    ] {
        c.env_remove(k);
    }
    c.envs(extra.iter().copied());
    c
}

fn squad(root: &Path, args: &[&str]) -> Run {
    squad_as(root, args, &[])
}

fn squad_as(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let done = root.join("stub/run.code");
    let _ = fs::remove_file(&done);
    let st = command(root, env)
        .arg("-c")
        .arg(DETACHED_FROM_CALLERS)
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let end = Instant::now() + Duration::from_secs(30);
    while !done.is_file() {
        assert!(Instant::now() < end, "squad {args:?} did not end");
        std::thread::sleep(Duration::from_millis(20));
    }
    let read = |n: &str| fs::read_to_string(root.join("stub").join(n)).unwrap_or_default();
    Run {
        code: read("run.code").trim().parse().unwrap(),
        out: read("run.out"),
        err: read("run.err"),
    }
}

fn log(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("stub/claude.log"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

fn json(s: &str) -> Value {
    parse(s.trim()).unwrap()
}

fn lead_row(root: &Path, p: &str) -> Option<Value> {
    let r = squad(root, &["status", "--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    match json(&r.out).get("leads") {
        Some(Value::Arr(rows)) => rows
            .iter()
            .find(|x| x.get("project").and_then(Value::as_str) == Some(p))
            .cloned(),
        _ => panic!("no leads in {}", r.out),
    }
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn one_line_refusal(r: &Run) {
    assert_ne!(r.code, 0, "out {:?}", r.out);
    assert_eq!(r.out, "");
    assert!(
        r.err.ends_with('\n') && r.err.trim_end().lines().count() == 1,
        "{:?}",
        r.err
    );
}

#[test]
fn start_records_the_lead_as_recorded_and_a_second_start_on_a_live_lead_changes_nothing() {
    let root = tmp("start");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(
        &root,
        "p/model.json",
        "{\"model\": \"opus\", \"effort\": \"high\"}",
    );
    let r = squad(&root, &["start", "p"]);
    assert_eq!(
        (r.code, r.err.as_str(), r.out.as_str()),
        (0, "", "abc12345\n")
    );
    assert_eq!(
        fs::read_to_string(state(&root, "p/lead.id")).unwrap(),
        "abc12345\n"
    );
    assert!(!state(&root, "p/lead.starting").exists());
    let want = format!(
        "--bg --model opus --effort high --name squad-p --permission-mode auto {START} SQUAD_PROJECT=p"
    );
    assert_eq!(log(&root), vec![want.clone()]);

    let pid = std::process::id();
    fs::write(
        root.join("stub/agents.json"),
        format!("[{{\"id\": \"abc12345\", \"kind\": \"background\", \"pid\": {pid}}}]"),
    )
    .unwrap();
    let again = squad(&root, &["start", "p"]);
    assert_eq!(again.code, 0, "{}", again.err);
    assert_eq!(
        again.out,
        "p already has a live lead, session abc12345 (background)\n"
    );
    assert_eq!(
        log(&root),
        vec![want, "agents --json SQUAD_PROJECT=".to_string()]
    );
    assert_eq!(
        fs::read_to_string(state(&root, "p/lead.id")).unwrap(),
        "abc12345\n"
    );
}

#[test]
fn start_on_a_dead_lead_resumes_its_transcript_or_says_it_is_gone() {
    let root = tmp("revive");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "abc12345\n");
    let r = squad(&root, &["start", "p"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        "p: the lead abc12345 is gone and has no transcript to continue; bin/squad start p starts a new one\n"
    );
    assert_eq!(log(&root), vec!["agents --json SQUAD_PROJECT=".to_string()]);

    let projects = root.join(".claude/projects/x");
    fs::create_dir_all(&projects).unwrap();
    fs::write(projects.join("abc12345-full.jsonl"), "{}\n").unwrap();
    let r = squad(&root, &["start", "p"]);
    let watcher = fs::read_to_string(state(&root, "p/watch.pid")).unwrap();
    let _ = Command::new("/bin/kill").arg(watcher.trim()).status();
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        format!("p: the lead continues its conversation in the background as abc12345 (claude attach abc12345); watcher {}\n", watcher.trim())
    );
    assert_eq!(
        log(&root)[2],
        format!("--bg --resume abc12345-full --name squad-p --permission-mode auto {REVIVE} SQUAD_PROJECT=p")
    );
    let history = fs::read_to_string(state(&root, "p/lead-history.jsonl")).unwrap();
    assert!(
        history.contains("\"from\": \"abc12345-full\", \"to\": \"abc12345\"}"),
        "{history}"
    );
}

#[test]
fn start_on_a_lead_whose_login_expired_stops_its_process_and_resumes_it() {
    let root = tmp("login");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "abc12345\n");
    let mut stuck = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    fs::write(
        root.join("stub/agents.json"),
        format!("[{{\"id\": \"abc12345\", \"pid\": {}}}]", stuck.id()),
    )
    .unwrap();
    let projects = root.join(".claude/projects/x");
    fs::create_dir_all(&projects).unwrap();
    fs::write(
        projects.join("abc12345.jsonl"),
        "{\"error\": \"authentication_failed\"}\n",
    )
    .unwrap();
    let r = squad(&root, &["start", "p"]);
    if let Ok(w) = fs::read_to_string(state(&root, "p/watch.pid")) {
        let _ = Command::new("/bin/kill").arg(w.trim()).status();
    }
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out
            .starts_with("p: the lead continues its conversation in the background as abc12345"),
        "{}",
        r.out
    );
    let end = Instant::now() + Duration::from_secs(5);
    while stuck.try_wait().unwrap().is_none() {
        assert!(
            Instant::now() < end,
            "the logged-out lead process still runs"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(log(&root)[1].starts_with("--bg --resume abc12345 --name squad-p"));
}

#[test]
fn start_with_repos_creates_the_project_folder_and_its_squad_yaml_and_refuses_a_bad_name() {
    let root = tmp("new");
    let r = squad(&root, &["start", "newp", "--repos", "app,lib"]);
    assert_eq!(
        (r.code, r.err.as_str(), r.out.as_str()),
        (0, "", "abc12345\n")
    );
    let want = SQUAD_MD
        .replace("squad: p", "squad: newp")
        .replace("lead of p", "lead of newp")
        .replace("now p ", "now newp ")
        .replace("repos: app", "repos: app, lib");
    assert_eq!(
        fs::read_to_string(state(&root, "newp/SQUAD.md")).unwrap(),
        want
    );
    let memory = fs::read_to_string(state(&root, "newp/memory.md")).unwrap();
    assert!(memory.starts_with("# memory: newp\n"));
    assert_eq!(
        fs::read_to_string(state(&root, "newp/squad.yaml")).unwrap(),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: newp\nspec:\n  repos: [app, lib]\n"
    );
    let v = squad(&root, &["validate", "newp"]);
    assert_eq!(v.code, 0, "{}{}", v.out, v.err);
    assert_eq!(
        fs::read_to_string(state(&root, "newp/lead.id")).unwrap(),
        "abc12345\n"
    );

    for repos in ["..", ".hidden,app", "a/b"] {
        one_line_refusal(&squad(&root, &["start", "other", "--repos", repos]));
        assert!(
            !state(&root, "other").exists(),
            "--repos {repos} made the folder"
        );
    }
    for bad in ["Bad_Name", "-x", ".archive"] {
        let r = squad(&root, &["start", bad, "--repos", "app"]);
        one_line_refusal(&r);
        assert!(!state(&root, bad).join("SQUAD.md").exists());
    }
}

#[test]
fn stop_stops_the_lead_its_listener_and_its_workers() {
    let root = tmp("stop");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "abc12345\n");
    put(
        &root,
        "p/now.json",
        "{\"text\": \"x\", \"at\": \"2026-12-03T12:00:00Z\"}",
    );
    put(
        &root,
        "p/workers/w1.json",
        "{\"key\": \"w1\", \"status\": \"queued\", \"dispatch\": 1, \"attempt\": 1}",
    );
    let mut listener = Command::new("/bin/sh")
        .args(["-c", "sleep 30; : squad wait p"])
        .spawn()
        .unwrap();
    put(&root, "p/listen.pid", &format!("{}\n", listener.id()));
    let r = squad(&root, &["stop", "p"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.out, "stopped the lead abc12345\nstopped w1\n");
    assert_eq!(log(&root), vec!["stop abc12345 SQUAD_PROJECT=".to_string()]);
    assert!(!state(&root, "p/lead.id").exists());
    assert!(
        !state(&root, "p/now.json").exists(),
        "a stopped lead keeps no now line"
    );
    assert_eq!(
        fs::read_to_string(state(&root, "p/lead.stopping")).unwrap(),
        "abc12345\n"
    );
    assert!(!state(&root, "p/listen.pid").exists());
    let end = Instant::now() + Duration::from_secs(5);
    while listener.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "the listener still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
    let w = json(&fs::read_to_string(state(&root, "p/workers/w1.json")).unwrap());
    assert_eq!(s(&w, "status"), Some("stopped"));
    assert_eq!(s(&w, "reason"), Some("the owner stopped squad"));
}

#[test]
fn stop_leaves_a_pid_that_is_no_longer_the_listener() {
    let root = tmp("stop-other");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    let mut other = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    put(&root, "p/listen.pid", &format!("{}\n", other.id()));
    let r = squad(&root, &["stop", "p"]);
    assert_eq!((r.code, r.out.as_str()), (0, "nothing ran\n"), "{}", r.err);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        other.try_wait().unwrap().is_none(),
        "stop killed a process that is not the listener"
    );
    other.kill().unwrap();
}

#[test]
fn rename_model_and_archive_write_what_status_shows() {
    let root = tmp("rename");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    let r = squad(&root, &["rename", "p", "Lead", "One"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(r.out, "{\"project\": \"p\", \"name\": \"Lead One\"}\n");
    let md = fs::read_to_string(state(&root, "p/SQUAD.md")).unwrap();
    assert!(
        md.starts_with("# squad: p\n\nname: Lead One\n\nrepos: app\n"),
        "{md}"
    );

    let r = squad(&root, &["model", "p", "opus", "--effort", "high"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "{\"project\": \"p\", \"model\": \"opus\", \"effort\": \"high\", \"runner\": null}\n"
    );
    let row = lead_row(&root, "p").expect("p is in leads");
    assert_eq!(
        (s(&row, "name"), s(&row, "model"), s(&row, "effort")),
        (Some("Lead One"), Some("opus"), Some("high"))
    );

    let r = squad(&root, &["model", "p", "default"]);
    assert_eq!(
        r.out,
        "{\"project\": \"p\", \"model\": null, \"effort\": \"high\", \"runner\": null}\n"
    );
    one_line_refusal(&squad(&root, &["model", "p", "--effort", "huge"]));
    let r = squad(&root, &["model", "p"]);
    assert_eq!(
        r.out,
        "{\"project\": \"p\", \"model\": null, \"effort\": \"high\", \"runner\": null, \"workers\": 3}\n"
    );

    let mut not_the_watcher = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    put(&root, "p/watch.pid", &format!("{}\n", not_the_watcher.id()));
    let r = squad(&root, &["archive", "p"]);
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    let to = s(&json(&r.out), "archived").unwrap().to_string();
    assert!(to.starts_with(".claude/squad/.archive/p-"), "{to}");
    assert!(root.join(&to).join("SQUAD.md").is_file());
    assert!(!state(&root, "p").exists());
    assert_eq!(lead_row(&root, "p"), None);
    assert_eq!(json(&r.out).get("stopped"), Some(&Value::Arr(Vec::new())));
    assert!(
        not_the_watcher.try_wait().unwrap().is_none(),
        "archive killed a process that is not the watcher"
    );
    not_the_watcher.kill().unwrap();
}

#[test]
fn a_channel_stores_its_instruction_and_status_shows_it_as_a_free_channel() {
    let root = tmp("channel");
    let r = squad(
        &root,
        &["channel", "news", "Post", "the", "daily", "digest"],
    );
    assert_eq!((r.code, r.err.as_str()), (0, ""));
    assert_eq!(
        r.out,
        "{\"project\": \"news\", \"channel\": \"free\", \"squad_md\": \".claude/squad/news/SQUAD.md\"}\n"
    );
    assert_eq!(
        fs::read_to_string(state(&root, "news/SQUAD.md")).unwrap(),
        "# squad: news\n\nchannel: free\n\nPost the daily digest\n"
    );
    let st = squad(&root, &["status", "news", "--json"]);
    assert_eq!(st.code, 0, "{}", st.err);
    let ch = json(&st.out).get("channel").cloned().unwrap();
    assert_eq!(s(&ch, "kind"), Some("free"));
    assert_eq!(ch.get("repos"), Some(&Value::Arr(Vec::new())));
    one_line_refusal(&squad(&root, &["channel", "news", "again"]));
    one_line_refusal(&squad(&root, &["channel", "empty"]));
    one_line_refusal(&squad_as(
        &root,
        &["channel", "mine", "x"],
        &[("CLAUDECODE", "1")],
    ));
    assert!(!state(&root, "empty").exists() && !state(&root, "mine").exists());
}

#[test]
fn each_call_refuses_an_unknown_project_with_one_stderr_line() {
    let root = tmp("unknown");
    for args in [
        &["start", "ghost"][..],
        &["stop", "ghost"],
        &["rename", "ghost", "x"],
        &["model", "ghost", "opus"],
        &["model", "ghost"],
        &["archive", "ghost"],
    ] {
        one_line_refusal(&squad(&root, args));
        assert!(!state(&root, "ghost").exists(), "{args:?} made the folder");
    }
    assert!(log(&root).is_empty());
}

fn lead_health_asks(root: &Path) -> Vec<String> {
    fs::read_to_string(state(root, "needs-you.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter(|l| l.contains("\"kind\": \"lead-health\""))
        .map(String::from)
        .collect()
}

#[test]
fn start_fresh_stops_a_degraded_lead_and_starts_a_new_session_that_reads_memory() {
    let root = tmp("fresh");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "old11111\n");
    let r = squad(
        &root,
        &[
            "start",
            "p",
            "--fresh",
            "--why",
            "the reply marker was missing",
        ],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        "p: the lead old11111 stopped; a fresh lead abc12345 reads memory.md and goes on (claude attach abc12345)\n"
    );
    assert_eq!(
        log(&root),
        vec![
            "stop old11111 SQUAD_PROJECT=".to_string(),
            format!("--bg --name squad-p --permission-mode auto {FRESH} SQUAD_PROJECT=p"),
        ]
    );
    assert_eq!(
        fs::read_to_string(state(&root, "p/lead.id")).unwrap(),
        "abc12345\n"
    );
    let history = fs::read_to_string(state(&root, "p/lead-history.jsonl")).unwrap();
    let row = json(history.lines().last().unwrap());
    assert_eq!(s(&row, "from"), Some("old11111"));
    assert_eq!(s(&row, "to"), Some("abc12345"));
    assert_eq!(s(&row, "kind"), Some("fresh"));
    assert_eq!(s(&row, "why"), Some("the reply marker was missing"));
    assert!(lead_health_asks(&root).is_empty());
}

#[test]
fn start_fresh_asks_the_owner_once_after_two_fresh_restarts_in_a_row_did_not_help() {
    let root = tmp("fresh-twice");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "a2\n");
    put(
        &root,
        "p/lead-history.jsonl",
        &format!(
            "{{\"ts\": \"{}\", \"from\": \"a0\", \"to\": \"a1\", \"kind\": \"fresh\"}}\n{{\"ts\": \"{}\", \"from\": \"a1\", \"to\": \"a2\", \"kind\": \"fresh\"}}\n",
            ago(3600.0),
            ago(1800.0)
        ),
    );
    for _ in 0..2 {
        let r = squad(
            &root,
            &["start", "p", "--fresh", "--why", "over 8388608 bytes"],
        );
        assert_eq!(r.code, 0, "{}", r.err);
        assert!(r.out.starts_with("p: asked the owner"), "{}", r.out);
    }
    assert!(
        log(&root).is_empty(),
        "no lead stopped or started: {:?}",
        log(&root)
    );
    let asks = lead_health_asks(&root);
    assert_eq!(asks.len(), 1, "{asks:?}");
    let ask = json(&asks[0]);
    assert_eq!(s(&ask, "session"), Some("a2"));
    assert!(
        s(&ask, "question").unwrap().starts_with(
            "lead context degraded and 2 fresh restarts in a row did not help: over 8388608 bytes"
        ),
        "{}",
        asks[0]
    );
}

#[test]
fn start_fresh_after_a_restart_that_helped_restarts_again() {
    let root = tmp("fresh-helped");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "a3\n");
    put(
        &root,
        "p/lead-history.jsonl",
        "{\"from\": \"a0\", \"to\": \"a1\", \"kind\": \"fresh\"}\n{\"from\": \"a1\", \"to\": \"a2\", \"kind\": \"fresh\"}\n{\"from\": \"a2-full\", \"to\": \"a3\"}\n",
    );
    let r = squad(&root, &["start", "p", "--fresh"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("a fresh lead abc12345"), "{}", r.out);
    assert!(lead_health_asks(&root).is_empty());
}

#[test]
fn start_fresh_does_not_stop_a_lead_that_runs_in_the_owners_own_session() {
    let root = tmp("fresh-own");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead-session", "own22222\n");
    let r = squad(&root, &["start", "p", "--fresh", "--why", "marker missing"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.starts_with("p: asked the owner"), "{}", r.out);
    assert!(log(&root).is_empty(), "{:?}", log(&root));
    assert_eq!(lead_health_asks(&root).len(), 1);
}

#[test]
fn start_fresh_for_a_session_that_is_no_longer_the_lead_changes_nothing() {
    let root = tmp("fresh-stale");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "abc12345\n");
    let r = squad(
        &root,
        &["start", "p", "--fresh", "--session", "old11111-0000-full"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        "p: the lead is no longer old11111-0000-full; the fresh restart already happened\n"
    );
    assert!(log(&root).is_empty(), "{:?}", log(&root));

    let r = squad(
        &root,
        &["start", "p", "--fresh", "--session", "abc12345-0000-full"],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(
        r.out.starts_with("p: the lead abc12345 stopped"),
        "{}",
        r.out
    );
}

fn ago(secs: f64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    squad_core::iso(now - secs)
}

#[test]
fn start_fresh_restarts_again_when_the_earlier_fresh_leads_ran_long_before_degrading() {
    let root = tmp("fresh-old");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "a2\n");
    put(
        &root,
        "p/lead-history.jsonl",
        &format!(
            "{{\"ts\": \"{}\", \"from\": \"a0\", \"to\": \"a1\", \"kind\": \"fresh\"}}\n{{\"ts\": \"{}\", \"from\": \"a1\", \"to\": \"a2\", \"kind\": \"fresh\"}}\n",
            ago(14.0 * 86400.0),
            ago(7.0 * 86400.0)
        ),
    );
    let r = squad(&root, &["start", "p", "--fresh", "--why", "over the size"]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("a fresh lead abc12345"), "{}", r.out);
    assert!(lead_health_asks(&root).is_empty());
}

#[test]
fn start_fresh_asks_the_owner_when_the_new_session_does_not_start() {
    let root = tmp("fresh-bg-fails");
    put(&root, "p/SQUAD.md", SQUAD_MD);
    put(&root, "p/lead.id", "old11111\n");
    fs::write(
        root.join("stub/claude"),
        STUB.replace(
            "echo \"Started in the background. claude attach abc12345\"",
            "echo no >&2; exit 1",
        ),
    )
    .unwrap();
    let r = squad(&root, &["start", "p", "--fresh", "--why", "marker missing"]);
    assert_eq!(r.code, 1, "{}", r.out);
    assert!(r.err.contains("claude --bg failed"), "{}", r.err);
    let asks = lead_health_asks(&root);
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(
        asks[0].contains("the fresh lead did not start"),
        "{}",
        asks[0]
    );
}

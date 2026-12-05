use squad_core::epoch;
use squad_core::json::{parse, Value};
use std::collections::BTreeMap;
use std::fs::{self, File, FileTimes};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const TOKEN: &str = "@ROOT@";
const ORPHANED_RUN: &str = r#"(/usr/bin/env -i "$@" <"$T/in" >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;

fn obj(v: &Value) -> &[(String, Value)] {
    match v {
        Value::Obj(m) => m,
        _ => &[],
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn text_and_mode(v: &Value) -> (String, u32) {
    match v {
        Value::Str(t) => (t.clone(), 0o644),
        v => (
            s(v, "text").to_string(),
            u32::from_str_radix(v.get("mode").and_then(Value::as_str).unwrap_or("644"), 8).unwrap(),
        ),
    }
}

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    let mut es: Vec<PathBuf> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    es.sort();
    for p in es {
        out.push(p.clone());
        if p.is_dir() {
            walk(&p, out);
        }
    }
}

fn state_root_of(case: &Value) -> String {
    let env = case.get("cmd").unwrap().get("env").unwrap();
    s(env, "SQUAD_ROOT")
        .strip_prefix(&format!("{TOKEN}/"))
        .unwrap()
        .to_string()
}

fn tmp(name: &str) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap();
    let d = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "squad-desk-{}-{}-{name}",
            std::process::id(),
            stamp.as_nanos()
        ));
    fs::create_dir_all(d.join("w")).unwrap();
    d
}

fn materialize_before_at_squad_now(case: &Value, t: &Path) {
    let r = t.join("w");
    for (rel, v) in obj(case.get("before").unwrap()) {
        let (text, mode) = text_and_mode(v);
        let f = r.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, text.replace(TOKEN, r.to_str().unwrap())).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(mode)).unwrap();
    }
    let env = case.get("cmd").unwrap().get("env").unwrap();
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs_f64(epoch(s(env, "SQUAD_NOW")).unwrap());
    let mut all = vec![r.clone()];
    walk(&r, &mut all);
    for p in all {
        let times = FileTimes::new().set_accessed(now).set_modified(now);
        File::open(&p).unwrap().set_times(times).unwrap();
    }
}

struct Run {
    after: BTreeMap<String, String>,
    stdout: String,
    stderr: String,
    exit: String,
}

fn run_orphaned_with_the_case_env_only(case: &Value, t: &Path) -> Run {
    let cmd = case.get("cmd").unwrap();
    let r = t.join("w");
    let root = r.to_str().unwrap().to_string();
    let argv: Vec<String> = match cmd.get("argv") {
        Some(Value::Arr(a)) => a
            .iter()
            .skip(1)
            .map(|x| x.as_str().unwrap().into())
            .collect(),
        _ => panic!("a case has an argv"),
    };
    fs::write(t.join("in"), s(cmd, "stdin")).unwrap();
    let vars = obj(cmd.get("env").unwrap())
        .iter()
        .map(|(k, v)| format!("{k}={}", v.as_str().unwrap().replace(TOKEN, &root)));
    let st = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED_RUN)
        .arg("sh")
        .args(vars)
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(&argv)
        .env_clear()
        .env("T", t)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(s(cmd, "cwd").replace(TOKEN, &root))
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let end = Instant::now() + Duration::from_secs(60);
    while !t.join("rc").is_file() {
        assert!(Instant::now() < end, "squad {argv:?} did not end");
        std::thread::sleep(Duration::from_millis(10));
    }
    let back = |b: String| b.replace(&root, TOKEN);
    let mut files = Vec::new();
    walk(&r, &mut files);
    Run {
        after: files
            .iter()
            .filter(|f| f.is_file())
            .map(|f| {
                let rel = f.strip_prefix(&r).unwrap().to_string_lossy().into_owned();
                (rel, back(fs::read_to_string(f).unwrap()))
            })
            .collect(),
        stdout: back(fs::read_to_string(t.join("out")).unwrap()),
        stderr: back(fs::read_to_string(t.join("err")).unwrap()),
        exit: fs::read_to_string(t.join("rc")).unwrap(),
    }
}

fn case(name: &str) -> Value {
    let f = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../tests/contract/{name}.json"));
    parse(&fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))).unwrap()
}

fn replay_the_python_recording(name: &str) {
    let c = case(name);
    let t = tmp(name);
    materialize_before_at_squad_now(&c, &t);
    let got = run_orphaned_with_the_case_env_only(&c, &t);
    let want: BTreeMap<String, String> = obj(c.get("after").unwrap())
        .iter()
        .map(|(k, v)| (k.clone(), text_and_mode(v).0))
        .collect();
    let _ = fs::remove_dir_all(&t);
    assert_eq!(
        got.stdout,
        text_and_mode(c.get("stdout").unwrap()).0,
        "{name}: stdout"
    );
    assert_eq!(
        got.stderr,
        text_and_mode(c.get("stderr").unwrap()).0,
        "{name}: stderr"
    );
    assert_eq!(
        got.exit,
        text_and_mode(c.get("exit").unwrap()).0,
        "{name}: exit"
    );
    assert_eq!(
        got.after.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>(),
        "{name}: files"
    );
    for (k, w) in &want {
        assert_eq!(&got.after[k], w, "{name}: after/{k}");
    }
}

#[test]
fn lead_marks_this_session_the_lead_and_prints_the_lead_state_as_python_does() {
    replay_the_python_recording("lead-desk-lead");
    replay_the_python_recording("lead-desk-lead-held");
    replay_the_python_recording("lead-desk-lead-stop");
}

#[test]
fn wait_ends_with_one_line_on_an_inbox_task_a_finished_worker_a_rearm_or_an_idle_lead_asleep() {
    replay_the_python_recording("lead-desk-wait-inbox");
    replay_the_python_recording("lead-desk-wait-worker");
    replay_the_python_recording("lead-desk-wait-rearm");
    replay_the_python_recording("lead-desk-wait-asleep");
}

#[test]
fn a_newer_wait_replaces_the_older_one_which_says_replaced_and_exits_6() {
    let c = case("lead-desk-wait-rearm");
    let t = tmp("replaced");
    materialize_before_at_squad_now(&c, &t);
    let hub = t.join("w").join(state_root_of(&c));
    let state = hub.join(".claude/squad/app");
    let older = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["wait", "app"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", t.join("w/home"))
        .env("SQUAD_ROOT", &hub)
        .env("SQUAD_CLAUDE", t.join("w/stub/claude"))
        .env("SQUAD_REARM_SEC", "30")
        .env("SQUAD_WAIT_SEC", "0.05")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let pidf = state.join("listen.pid");
    let end = Instant::now() + Duration::from_secs(10);
    while fs::read_to_string(&pidf).unwrap_or_default().trim() != older.id().to_string() {
        assert!(Instant::now() < end, "the wait wrote no listen.pid");
        std::thread::sleep(Duration::from_millis(10));
    }
    fs::write(&pidf, "99999\n").unwrap();
    let out = older.wait_with_output().unwrap();
    let _ = fs::remove_dir_all(&t);
    assert_eq!(out.status.code(), Some(6));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "replaced: another bin/squad wait app listens now; do not arm this Monitor again\n"
    );
}

#[test]
fn report_writes_the_batch_report_with_decided_lines_from_stdin_and_the_topic_report() {
    replay_the_python_recording("lead-desk-report-batch");
    replay_the_python_recording("lead-desk-report-batch-missing");
    replay_the_python_recording("lead-desk-report-topic");
    replay_the_python_recording("lead-desk-report-default");
}

#[test]
fn unread_and_unarchive_match_python() {
    replay_the_python_recording("lead-desk-unread");
    replay_the_python_recording("lead-desk-unread-no-message");
    replay_the_python_recording("lead-desk-unarchive");
    replay_the_python_recording("lead-desk-unarchive-exists");
    replay_the_python_recording("lead-desk-unarchive-none");
}

#[test]
fn tell_to_a_sleeping_lead_posts_and_wakes_it_or_says_it_waits() {
    replay_the_python_recording("lead-desk-tell-asleep");
    replay_the_python_recording("lead-desk-tell-asleep-gone");
}

const PY_FREE_TELL_STDOUT_RANDOM_THREAD_T_SESSION_S_PID_P: &str = "{\"project\": \"free\", \"thread\": \"@T@\", \"listening\": true, \"message\": \"a thread session answers it in thread @T@\"}\n";
const PY_FREE_TELL_FILES: [(&str, &str); 7] = [
    ("reads.json", "{\n \"owner\": {\n  \"@T@\": 1\n }\n}"),
    ("threads/@T@.err", ""),
    ("threads/@T@.events.jsonl", "{\"n\": 1, \"ts\": \"2026-12-03T12:00:00Z\", \"thread\": \"@T@\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"hello there\"}\n"),
    ("threads/@T@.pid", "@P@\n"),
    ("threads/@T@.session", "@S@\n"),
    ("../../../runs/.turns/@S@.jsonl", "{\"ts\": \"2026-12-03T12:00:00Z\", \"session_id\": \"@S@\", \"source\": \"squad-thread\", \"thread\": \".claude/squad/free/threads/@T@.events.jsonl\", \"n\": 1, \"prompt\": \"hello there\"}\n"),
    ("../../../../stub/claude.log", "-p --session-id @S@ --permission-mode auto You are squad-free, answering thread @T@ of #free for one turn. SQUAD.md and memory.md in .claude/squad/free/ come with it. Read the thread with `bin/squad thread free @T@`, answer in it with `bin/squad post free @T@ \"<reply>\"`, read it once more and answer anything new, then end your turn.\n"),
];

#[test]
fn tell_to_a_free_channel_opens_a_thread_whose_own_session_answers_as_python_does() {
    let mut c = case("lead-desk-tell-asleep-gone");
    let hub = state_root_of(&c);
    let stub = "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/claude.log\"\ncase \"$1\" in agents) echo '[]' ;; esac\nexit 0\n";
    if let Value::Obj(m) = &mut c {
        for (k, v) in m.iter_mut() {
            match k.as_str() {
                "before" => {
                    v.set(
                        &format!("{hub}/.claude/squad/free/SQUAD.md"),
                        Value::str("# squad: free\n\nchannel: free\n\nBe brief.\n"),
                    );
                    v.set(
                        "stub/claude",
                        Value::Obj(vec![
                            ("text".into(), Value::str(stub)),
                            ("mode".into(), Value::str("755")),
                        ]),
                    );
                }
                "cmd" => v.set(
                    "argv",
                    Value::Arr(
                        ["squad", "tell", "free", "hello there"]
                            .map(Value::str)
                            .to_vec(),
                    ),
                ),
                _ => {}
            }
        }
    }
    let t = tmp("free");
    materialize_before_at_squad_now(&c, &t);
    let got = run_orphaned_with_the_case_env_only(&c, &t);
    let out = got.stdout.clone();
    assert_eq!(got.exit, "0\n", "{out} {}", got.stderr);
    let th = parse(out.trim())
        .unwrap()
        .get("thread")
        .and_then(Value::as_str)
        .unwrap()
        .to_string();
    assert!(
        th.len() == 22 && th.starts_with("t-20261203-120000-"),
        "{th}"
    );
    assert!(th[18..].chars().all(|c| c.is_ascii_hexdigit()), "{th}");
    let d = t.join("w").join(&hub).join(".claude/squad/free");
    let sid = fs::read_to_string(d.join(format!("threads/{th}.session")))
        .unwrap()
        .trim()
        .to_string();
    assert!(sid.len() == 36 && sid.as_bytes()[14] == b'4', "{sid}");
    let log = t.join("w/stub/claude.log");
    let end = Instant::now() + Duration::from_secs(10);
    while !log.is_file() {
        assert!(Instant::now() < end, "the thread session never started");
        std::thread::sleep(Duration::from_millis(10));
    }
    let pid = fs::read_to_string(d.join(format!("threads/{th}.pid")))
        .unwrap()
        .trim()
        .to_string();
    assert!(pid.parse::<u32>().is_ok(), "{pid}");
    let fill = |s: &str| {
        s.replace("@T@", &th)
            .replace("@S@", &sid)
            .replace("@P@", &pid)
    };
    assert_eq!(
        out,
        fill(PY_FREE_TELL_STDOUT_RANDOM_THREAD_T_SESSION_S_PID_P)
    );
    for (rel, want) in PY_FREE_TELL_FILES {
        let f = d.join(fill(rel));
        assert_eq!(
            fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display())),
            fill(want),
            "{rel}"
        );
    }
    let _ = fs::remove_dir_all(&t);
}

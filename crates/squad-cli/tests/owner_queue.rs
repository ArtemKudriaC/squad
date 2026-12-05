use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "@ROOT@";
const ORPHANED: &str = r#"(/usr/bin/env -i "$@" <"$T/in" >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;

fn recorded() -> Value {
    let f = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/py/owner.json");
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn world(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-owner-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let rec = recorded();
    let Some(Value::Obj(before)) = rec.get("before") else {
        panic!("owner.json has a before map")
    };
    for (rel, v) in before {
        let f = d.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, v.as_str().unwrap()).unwrap();
        if rel.starts_with("stub/") {
            fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    fs::create_dir_all(d.join("t")).unwrap();
    d
}

struct Out {
    exit: i32,
    stdout: String,
    stderr: String,
}

fn env_of(root: &Path, extra: &[(&str, &str)]) -> Vec<String> {
    let r = root.display();
    let mut vars = vec![
        format!("HOME={r}/home"),
        format!("PATH={r}/stub:/usr/bin:/bin"),
        format!("SQUAD_ROOT={r}/ai-core"),
        "SQUAD_NOW=2026-12-03T12:00:00Z".to_string(),
        "SQUAD_PID=4242".to_string(),
        "TZ=UTC".to_string(),
        format!("SQUAD_FORGE_COMMAND={r}/stub/forge"),
    ];
    vars.extend(extra.iter().map(|(k, v)| format!("{k}={v}")));
    vars
}

fn squad(root: &Path, argv: &[&str], extra: &[(&str, &str)]) -> Out {
    let t = root.join("t");
    for f in ["rc", "out", "err"] {
        let _ = fs::remove_file(t.join(f));
    }
    fs::write(t.join("in"), "").unwrap();
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED)
        .arg("sh")
        .args(env_of(root, extra))
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(argv)
        .env_clear()
        .env("T", &t)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(root.join("ai-core"))
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(started.success());
    let end = Instant::now() + Duration::from_secs(60);
    while !t.join("rc").is_file() {
        assert!(Instant::now() < end, "squad {argv:?} did not end in 60 s");
        std::thread::sleep(Duration::from_millis(10));
    }
    let tok = |f: &str| {
        let s = fs::read_to_string(t.join(f)).unwrap_or_default();
        let real = fs::canonicalize(root).unwrap();
        s.replace(&real.display().to_string(), TOKEN)
            .replace(&root.display().to_string(), TOKEN)
    };
    Out {
        exit: tok("rc").trim().parse().unwrap(),
        stdout: tok("out"),
        stderr: tok("err"),
    }
}

fn shape(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(_) => "bool".into(),
        Value::Num(_) => "number".into(),
        Value::Str(_) => "string".into(),
        Value::Arr(a) => format!("[{}]", a.iter().map(shape).collect::<Vec<_>>().join(", ")),
        Value::Obj(m) => {
            let fields: Vec<String> = m
                .iter()
                .map(|(k, x)| format!("{k}: {}", shape(x)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

fn argv_of(case: &Value) -> Vec<String> {
    match case.get("argv") {
        Some(Value::Arr(a)) => a.iter().map(|x| x.as_str().unwrap().to_string()).collect(),
        _ => panic!("a case has an argv"),
    }
}

#[test]
fn the_binary_replays_the_python_queue_and_decide_with_the_same_keys_and_types() {
    let root = world("replay");
    let Some(Value::Arr(cases)) = recorded().get("cases").cloned() else {
        panic!("owner.json has cases")
    };
    for case in cases {
        let argv = argv_of(&case);
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        let got = squad(&root, &args, &[]);
        let want_out = case.get("stdout").unwrap().as_str().unwrap();
        let want_err = case.get("stderr").unwrap().as_str().unwrap();
        let want_exit = case.get("exit").unwrap().as_f64().unwrap() as i32;
        assert_eq!(got.exit, want_exit, "{argv:?}: exit; stderr {}", got.stderr);
        assert_eq!(got.stderr, want_err, "{argv:?}: stderr");
        match parse(want_out) {
            Ok(want) => {
                let have =
                    parse(&got.stdout).unwrap_or_else(|e| panic!("{argv:?}: {e}: {}", got.stdout));
                assert_eq!(shape(&have), shape(&want), "{argv:?}: keys and types");
            }
            Err(_) => assert_eq!(got.stdout, want_out, "{argv:?}: text"),
        }
    }
}

#[test]
fn the_binary_prints_the_same_bytes_as_python_for_queue_and_decide() {
    let root = world("bytes");
    let Some(Value::Arr(cases)) = recorded().get("cases").cloned() else {
        panic!("owner.json has cases")
    };
    for case in cases {
        let argv = argv_of(&case);
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        let got = squad(&root, &args, &[]);
        assert_eq!(
            got.stdout,
            case.get("stdout").unwrap().as_str().unwrap(),
            "{argv:?}"
        );
    }
}

fn items(out: &Out) -> Vec<Value> {
    let v = parse(&out.stdout).unwrap();
    assert_eq!(v.get("version").and_then(Value::as_f64), Some(1.0));
    match v.get("items") {
        Some(Value::Arr(a)) => a.clone(),
        _ => panic!("no items: {}", out.stdout),
    }
}

fn field<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |v, k| v.get(k))
}

#[test]
fn queue_json_lists_merge_requests_and_proposals_with_the_fields_cockpit_reads() {
    let root = world("fields");
    let out = squad(&root, &["queue", "--json"], &[]);
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let items = items(&out);
    let ids: Vec<&str> = items
        .iter()
        .map(|i| i.get("id").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        ["app:mr-7", "app:mr-12", "app:proposal-2026-12-02-tidy"]
    );
    let cockpit = [
        "id",
        "project",
        "kind",
        "title",
        "source.type",
        "detail",
        "risk",
        "created_at",
        "review_round",
        "review_max",
        "source.url",
        "source.session_id",
        "source.task_id",
        "actions",
        "priority",
    ];
    for i in &items {
        for f in cockpit {
            assert!(field(i, f).is_some(), "{f} missing in {i:?}");
        }
    }
    let mr = &items[0];
    for f in [
        "number",
        "title",
        "url",
        "source_branch",
        "target_branch",
        "author",
        "created_at",
    ] {
        assert!(
            field(mr, &format!("mr.{f}")).is_some_and(Value::truthy),
            "mr.{f}"
        );
    }
    assert_eq!(
        field(mr, "ci.status").and_then(Value::as_str),
        Some("success")
    );
    assert_eq!(
        field(mr, "ci.url").and_then(Value::as_str),
        Some("https://gitlab.com/me/app/-/pipelines/1")
    );
    assert_eq!(field(mr, "source.type").and_then(Value::as_str), Some("mr"));
    assert_eq!(
        field(&items[1], "kind").and_then(Value::as_str),
        Some("review")
    );
    assert_eq!(
        field(&items[2], "kind").and_then(Value::as_str),
        Some("rule_change")
    );
    assert!(field(&items[2], "diff").is_some_and(Value::truthy));
}

#[test]
fn decide_applies_each_verb_through_the_forge_and_the_files() {
    let root = world("verbs");
    let ai = root.join("ai-core");
    let reject = squad(&root, &["decide", "app:mr-12", "reject", "too", "big"], &[]);
    assert_eq!(reject.stdout, "{\"id\": \"app:mr-12\", \"verb\": \"reject\", \"status\": \"applied\", \"message\": \"closed\"}\n");
    let approve = squad(&root, &["decide", "app:mr-7", "approve"], &[]);
    assert!(
        approve.stdout.contains("\"message\": \"merged\""),
        "{}",
        approve.stdout
    );
    let log = fs::read_to_string(root.join("stub/forge.log")).unwrap();
    let url = "https://gitlab.com/me/app/-/merge_requests/7";
    let calls = format!(
        "gh pr close https://github.com/acme/app/pull/12 --comment too big\nglab mr update 7 --ready\nglab mr merge {url} --squash --yes\n"
    );
    assert_eq!(log, calls);
    let rework = squad(
        &root,
        &[
            "decide",
            "app:proposal-2026-12-02-tidy",
            "rework",
            "fewer",
            "words",
        ],
        &[],
    );
    assert_eq!(rework.exit, 0, "{}", rework.stderr);
    let p = fs::read_to_string(ai.join(".claude/squad/app/proposals/2026-12-02-tidy.md")).unwrap();
    assert!(
        p.ends_with("\n## Owner's feedback (2026-12-03)\nfewer words\n"),
        "{p}"
    );
    let ok = squad(
        &root,
        &["decide", "app:proposal-2026-12-02-tidy", "approve"],
        &[],
    );
    assert!(
        ok.stdout.contains("\"status\": \"queued\""),
        "{}",
        ok.stdout
    );
    let card = fs::read_to_string(ai.join("queue/ai-core-proposal-2026-12-02-tidy.md")).unwrap();
    assert!(
        card.starts_with("---\nrepo: ai-core\nauthor: squad-app\n"),
        "{card}"
    );
    let card_rework = squad(&root, &["decide", "app:mr-12", "rework", "smaller"], &[]);
    assert!(
        card_rework.stdout.contains("\"status\": \"queued\""),
        "{}",
        card_rework.stdout
    );
    let card = fs::read_to_string(ai.join("queue/app-rework-2026-12-01-app-3.md")).unwrap();
    assert_eq!(
        card,
        "---\nrepo: app\n---\nsmaller\n\n(rework of https://github.com/acme/app/pull/12)\n"
    );
    let defer = squad(&root, &["decide", "app:mr-7", "defer"], &[]);
    assert!(
        defer.stdout.contains("hidden for a day"),
        "{}",
        defer.stdout
    );
    let rows = fs::read_to_string(ai.join(".claude/squad/decisions.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 6, "{rows}");
    let feedback = fs::read_to_string(ai.join(".claude/squad/app/feedback.jsonl")).unwrap();
    assert_eq!(feedback.lines().count(), 2, "{feedback}");
}

#[test]
fn a_repeated_request_id_applies_nothing_and_prints_the_first_answer() {
    let root = world("once");
    let args = [
        "decide",
        "app:mr-12",
        "reject",
        "no",
        "--request-id",
        "cockpit-0a1b2c3d",
    ];
    let first = squad(&root, &args, &[]);
    let again = squad(&root, &args, &[]);
    assert_eq!(first.exit, 0, "{}", first.stderr);
    assert_eq!(again.stdout, first.stdout);
    let log = fs::read_to_string(root.join("stub/forge.log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    let rows = fs::read_to_string(root.join("ai-core/.claude/squad/decisions.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 1, "{rows}");
    let other = squad(
        &root,
        &[
            "decide",
            "app:mr-7",
            "defer",
            "--request-id",
            "cockpit-0a1b2c3d",
        ],
        &[],
    );
    assert_eq!(other.exit, 1);
    assert_eq!(
        other.stderr,
        "squad: request id cockpit-0a1b2c3d was used for other arguments: app:mr-12 reject no\n"
    );
}

#[test]
fn an_unknown_id_or_verb_exits_non_zero_with_one_stderr_line() {
    let root = world("unknown");
    for (argv, said) in [
        (vec!["decide", "app:nope", "approve"], "squad: no queue item app:nope\n"),
        (vec!["decide", "app:mr-7", "bogus"], "squad: the decision is one of approve, reject, rework, defer\n"),
        (vec!["decide", "app:mr-7", "rework"], "squad: rework needs the feedback\n"),
        (
            vec!["decide", "app:mr-7"],
            "usage: bin/squad decide <id> <approve|reject|rework|defer> [feedback] [--request-id <key>]\n",
        ),
    ] {
        let out = squad(&root, &argv, &[]);
        assert_eq!(out.exit, 1, "{argv:?}");
        assert_eq!(out.stderr, said, "{argv:?}");
        assert_eq!(out.stdout, "", "{argv:?}");
    }
    assert!(!root.join("ai-core/.claude/squad/decisions.jsonl").exists());
}

#[test]
fn a_claude_session_may_defer_once_but_not_approve() {
    let root = world("agent");
    let agent = [("CLAUDE_CODE_SESSION_ID", "s-agent")];
    let approve = squad(&root, &["decide", "app:mr-12", "approve"], &agent);
    assert_eq!(approve.exit, 1);
    assert!(
        approve
            .stderr
            .starts_with("squad: `decide app:mr-12 approve` is the owner's"),
        "{}",
        approve.stderr
    );
    let high = squad(&root, &["decide", "app:mr-7", "defer"], &agent);
    assert_eq!(
        high.stderr,
        "squad: app:mr-7 is high; only the owner defers it. Put it under Needs you\n"
    );
    let once = squad(&root, &["decide", "app:mr-12", "defer"], &agent);
    assert_eq!(once.exit, 0, "{}", once.stderr);
    let twice = squad(&root, &["decide", "app:mr-12", "defer"], &agent);
    assert_eq!(
        twice.stderr,
        "squad: app:mr-12 was deferred once; it goes to the owner now. Put it under Needs you\n"
    );
    let rows = fs::read_to_string(root.join("ai-core/.claude/squad/decisions.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 1, "{rows}");
}

#[test]
fn the_owner_s_typed_decision_lets_a_session_approve_once() {
    let root = world("typed");
    let row = "{\"ts\": \"2026-12-03T11:58:00Z\", \"prompt_hash\": \"h1\", \"id\": \"app:mr-12\", \"verb\": \"approve\", \"session_id\": \"s-agent\", \"text\": \"\"}\n";
    fs::write(
        root.join("ai-core/.claude/squad/owner-decisions.jsonl"),
        row,
    )
    .unwrap();
    let agent = [("CLAUDE_CODE_SESSION_ID", "s-agent")];
    let first = squad(&root, &["decide", "app:mr-12", "approve"], &agent);
    assert_eq!(first.exit, 0, "{}", first.stderr);
    let second = squad(&root, &["decide", "app:mr-12", "approve"], &agent);
    assert_eq!(
        second.exit, 1,
        "the typed decision is spent: {}",
        second.stdout
    );
}

#[test]
fn rework_of_a_worker_s_merge_request_resumes_its_session_under_the_card_s_lock() {
    let root = world("resume");
    let ai = root.join("ai-core");
    let shipped = ai.join("runs/2026-12-01-app-3/SHIPPED.json");
    let text = fs::read_to_string(&shipped)
        .unwrap()
        .replace("\"session_id\": null", "\"session_id\": \"s-1\"");
    fs::write(&shipped, text).unwrap();
    let w = "{\n \"key\": \"k\",\n \"repo\": \"app\",\n \"status\": \"waits_owner\",\n \"session\": \"s-1\",\n \"dispatch\": \"d0\",\n \"attempt\": 1,\n \"mr_url\": \"https://github.com/acme/app/pull/12\"\n}";
    fs::create_dir_all(ai.join(".claude/squad/app/workers")).unwrap();
    fs::write(ai.join(".claude/squad/app/workers/k.json"), w).unwrap();
    let drain = "#!/bin/sh\ncat > \"$(dirname \"$0\")/asked.json\"\necho '{\"argv\": [\"/bin/sh\", \"-c\", \"echo resumed $SQUAD_KEY $SQUAD_ATTEMPT; sleep 3\"], \"env\": {\"set\": {}, \"unset\": []}}'\n";
    fs::create_dir_all(ai.join("bin")).unwrap();
    fs::create_dir_all(ai.join(".claude/squad/app/applied")).unwrap();
    let yaml = "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/drain, --card, \"{card}\"]\n";
    fs::write(ai.join(".claude/squad/app/applied/squad.yaml"), yaml).unwrap();
    fs::write(ai.join("bin/drain"), drain).unwrap();
    fs::set_permissions(ai.join("bin/drain"), fs::Permissions::from_mode(0o755)).unwrap();
    let claude = root.join("stub/claude");
    fs::write(&claude, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o755)).unwrap();
    let out = squad(
        &root,
        &["decide", "app:mr-12", "rework", "split", "it"],
        &[],
    );
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let log = "runs/2026-12-01-app-3/rework-1796299200.log";
    assert_eq!(
        out.stdout,
        format!("{{\"id\": \"app:mr-12\", \"verb\": \"rework\", \"status\": \"applied\", \"message\": \"resumed session s-1, log {log}\"}}\n")
    );
    let asked = fs::read_to_string(ai.join("bin/asked.json")).unwrap();
    assert!(
        asked.contains("\"op\": \"prepare-worker\"")
            && asked.contains("\"worker_role\": \"rework\""),
        "{asked}"
    );
    assert!(asked.contains("asks for a rework: split it"), "{asked}");
    let rec =
        parse(&fs::read_to_string(ai.join(".claude/squad/app/workers/k.json")).unwrap()).unwrap();
    assert_eq!(field(&rec, "attempt").and_then(Value::as_f64), Some(2.0));
    assert_eq!(field(&rec, "retry_of").and_then(Value::as_str), Some("d0"));
    assert_eq!(
        field(&rec, "rework.task_id").and_then(Value::as_str),
        Some("2026-12-01-app-3")
    );
    let lock = parse(&fs::read_to_string(ai.join(".claude/squad/app/locks/k")).unwrap()).unwrap();
    assert!(field(&lock, "pid").is_some_and(Value::truthy), "{lock:?}");
    let end = Instant::now() + Duration::from_secs(10);
    while fs::read_to_string(ai.join(log))
        .unwrap_or_default()
        .is_empty()
        && Instant::now() < end
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fs::read_to_string(ai.join(log)).unwrap(), "resumed k 2\n");
    let busy = squad(&root, &["decide", "app:mr-12", "rework", "again"], &[]);
    assert!(
        busy.stdout.contains("\"status\": \"failed\""),
        "the round holds the card's lock: {}",
        busy.stdout
    );
}

#[test]
fn rework_with_no_worker_command_says_where_to_set_it_and_takes_no_lock() {
    let root = world("no-command");
    let ai = root.join("ai-core");
    let shipped = ai.join("runs/2026-12-01-app-3/SHIPPED.json");
    let text = fs::read_to_string(&shipped)
        .unwrap()
        .replace("\"session_id\": null", "\"session_id\": \"s-1\"");
    fs::write(&shipped, text).unwrap();
    let w = "{\"key\": \"k\", \"repo\": \"app\", \"status\": \"waits_owner\", \"session\": \"s-1\", \"attempt\": 1}";
    fs::create_dir_all(ai.join(".claude/squad/app/workers")).unwrap();
    fs::write(ai.join(".claude/squad/app/workers/k.json"), w).unwrap();
    let out = squad(
        &root,
        &["decide", "app:mr-12", "rework", "split", "it"],
        &[],
    );
    assert_eq!(out.exit, 1);
    assert_eq!(
        out.stderr,
        "squad: no worker command; set spec.worker.command in app/squad.yaml, then run squad apply app\n"
    );
    assert!(!ai.join(".claude/squad/app/locks/k").exists());
    assert!(!ai.join(".claude/squad/decisions.jsonl").exists());
}

fn workers(root: &Path, p: &str, records: &[&str]) {
    let d = root.join(format!("ai-core/.claude/squad/{p}/workers"));
    fs::create_dir_all(&d).unwrap();
    for r in records {
        let key = parse(r)
            .unwrap()
            .get("key")
            .unwrap()
            .as_str()
            .unwrap()
            .to_string();
        fs::write(d.join(format!("{key}.json")), r).unwrap();
    }
}

fn stuck(out: &Out) -> Vec<Value> {
    assert_eq!(out.exit, 0, "{}", out.stderr);
    items(out)
        .into_iter()
        .filter(|i| {
            i.get("id")
                .and_then(Value::as_str)
                .unwrap()
                .contains(":worker-")
        })
        .collect()
}

const NEEDS_OWNER: &str = r#"{"key": "n", "repo": "canary", "card": "cards/n.md", "status": "needs_owner", "reason": "verdict unmet", "dispatch": "d3", "attempt": 3, "failures": 3, "session": "s-n", "finished": "2026-12-03T10:00:00Z"}"#;

#[test]
fn stuck_worker_that_failed_three_times_is_one_high_item_in_the_queue() {
    let root = world("stuck-n");
    workers(&root, "e2e", &[NEEDS_OWNER]);
    let got = stuck(&squad(&root, &["queue", "--json"], &[]));
    assert_eq!(got.len(), 1, "{got:?}");
    let i = &got[0];
    let str_of = |f: &str| field(i, f).and_then(Value::as_str).map(str::to_string);
    assert_eq!(str_of("id").as_deref(), Some("e2e:worker-n"));
    assert_eq!(str_of("kind").as_deref(), Some("stuck"));
    assert_eq!(str_of("risk").as_deref(), Some("high"));
    assert_eq!(field(i, "priority").and_then(Value::as_f64), Some(0.0));
    assert_eq!(str_of("detail").as_deref(), Some("verdict unmet"));
    assert_eq!(
        str_of("title").as_deref(),
        Some("squad e2e: worker n needs_owner")
    );
    assert_eq!(str_of("project").as_deref(), Some("canary"));
    assert_eq!(
        str_of("created_at").as_deref(),
        Some("2026-12-03T10:00:00Z")
    );
    assert_eq!(str_of("source.type").as_deref(), Some("session"));
    assert_eq!(str_of("source.session_id").as_deref(), Some("s-n"));
    assert_eq!(field(i, "source.task_id"), Some(&Value::Null));
    let acts: Vec<&str> = match i.get("actions") {
        Some(Value::Arr(a)) => a.iter().map(|x| x.as_str().unwrap()).collect(),
        _ => panic!("no actions"),
    };
    assert_eq!(acts, ["rework", "reject", "defer"]);
}

#[test]
fn stuck_worker_items_come_only_from_stalled_needs_owner_or_failed_with_no_run() {
    let root = world("stuck-mix");
    workers(
        &root,
        "mix",
        &[
            r#"{"key": "s", "status": "stalled", "started": "2026-12-03T09:00:00Z"}"#,
            r#"{"key": "f", "status": "failed", "reason": "crashed"}"#,
            r#"{"key": "ft", "status": "failed", "task_id": "2026-12-03-app-1"}"#,
            r#"{"key": "q", "status": "queued"}"#,
            r#"{"key": "r", "status": "running"}"#,
            r#"{"key": "d", "status": "done"}"#,
            r#"{"key": "c", "status": "cancelled"}"#,
        ],
    );
    let got = stuck(&squad(&root, &["queue", "--json"], &[]));
    let mut ids: Vec<&str> = got
        .iter()
        .map(|i| i.get("id").unwrap().as_str().unwrap())
        .collect();
    ids.sort();
    assert_eq!(ids, ["mix:worker-f", "mix:worker-s"], "{got:?}");
    for i in &got {
        assert_eq!(field(i, "kind").and_then(Value::as_str), Some("stuck"));
        assert_eq!(field(i, "risk").and_then(Value::as_str), Some("high"));
        assert_eq!(field(i, "project").and_then(Value::as_str), Some("mix"));
    }
    let s = got
        .iter()
        .find(|i| field(i, "id").and_then(Value::as_str) == Some("mix:worker-s"))
        .unwrap();
    assert_eq!(
        field(s, "created_at").and_then(Value::as_str),
        Some("2026-12-03T09:00:00Z")
    );
    let f = got
        .iter()
        .find(|i| field(i, "id").and_then(Value::as_str) == Some("mix:worker-f"))
        .unwrap();
    assert_eq!(field(f, "detail").and_then(Value::as_str), Some("crashed"));
    assert!(
        field(f, "created_at")
            .and_then(Value::as_str)
            .is_some_and(|t| t.ends_with('Z')),
        "{f:?}"
    );
}

#[test]
fn stuck_worker_shows_in_the_text_queue_and_a_decision_hides_it() {
    let root = world("stuck-text");
    workers(&root, "e2e", &[NEEDS_OWNER]);
    let text = squad(&root, &["queue"], &[]);
    assert_eq!(text.exit, 0, "{}", text.stderr);
    assert!(
        text.stdout
            .contains(". [high] e2e:worker-n stuck, 0d: squad e2e: worker n needs_owner\n"),
        "{}",
        text.stdout
    );
    let reject = squad(
        &root,
        &["decide", "e2e:worker-n", "reject", "drop", "it"],
        &[],
    );
    assert_eq!(reject.exit, 0, "{}", reject.stderr);
    assert!(stuck(&squad(&root, &["queue", "--json"], &[])).is_empty());
    assert!(!squad(&root, &["queue"], &[])
        .stdout
        .contains("e2e:worker-n"));
}

#[test]
fn stuck_worker_rework_resumes_the_worker_s_session_as_python_does() {
    let root = world("stuck-rework");
    workers(&root, "e2e", &[NEEDS_OWNER]);
    let out = squad(
        &root,
        &["decide", "e2e:worker-n", "rework", "try", "again"],
        &[],
    );
    assert_eq!(out.exit, 1, "{}", out.stdout);
    assert_eq!(
        out.stderr,
        "squad: no worker command; set spec.worker.command in e2e/squad.yaml, then run squad apply e2e\n"
    );
    assert!(!root.join("ai-core/.claude/squad/decisions.jsonl").exists());
}

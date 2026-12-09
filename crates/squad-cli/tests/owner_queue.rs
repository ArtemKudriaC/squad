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
        format!("SQUAD_ROOT={r}/acme"),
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
        .current_dir(root.join("acme"))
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
fn the_binary_replays_the_recorded_queue_and_decide_with_the_same_keys_and_types() {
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
fn the_binary_prints_the_recorded_bytes_for_queue_and_decide() {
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
    let ai = root.join("acme");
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
    let card = fs::read_to_string(ai.join("queue/acme-proposal-2026-12-02-tidy.md")).unwrap();
    assert!(
        card.starts_with("---\nrepo: acme\nauthor: squad-app\n"),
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
    let rows = fs::read_to_string(root.join("acme/.claude/squad/decisions.jsonl")).unwrap();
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
    assert!(!root.join("acme/.claude/squad/decisions.jsonl").exists());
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
    let rows = fs::read_to_string(root.join("acme/.claude/squad/decisions.jsonl")).unwrap();
    assert_eq!(rows.lines().count(), 1, "{rows}");
}

#[test]
fn the_owner_s_typed_decision_lets_a_session_approve_once() {
    let root = world("typed");
    let row = "{\"ts\": \"2026-12-03T11:58:00Z\", \"prompt_hash\": \"h1\", \"id\": \"app:mr-12\", \"verb\": \"approve\", \"session_id\": \"s-agent\", \"text\": \"\"}\n";
    fs::write(root.join("acme/.claude/squad/owner-decisions.jsonl"), row).unwrap();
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
    let ai = root.join("acme");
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
    let ai = root.join("acme");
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
    let d = root.join(format!("acme/.claude/squad/{p}/workers"));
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
fn stuck_worker_rework_resumes_the_worker_s_session() {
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
    assert!(!root.join("acme/.claude/squad/decisions.jsonl").exists());
}

const STOPPED_NOW: &str = "2026-12-05T20:00:00Z";

fn stopped_world(name: &str) -> PathBuf {
    let root = world(name);
    let f = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/owner/stopped.json");
    let Some(Value::Obj(before)) = parse(&fs::read_to_string(f).unwrap())
        .unwrap()
        .get("before")
        .cloned()
    else {
        panic!("stopped.json has a before map")
    };
    for (rel, v) in before {
        let f = root.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, v.as_str().unwrap()).unwrap();
    }
    let live_watcher_pid = std::process::id().to_string();
    fs::write(
        root.join("acme/.claude/squad/brain/watch.pid"),
        live_watcher_pid,
    )
    .unwrap();
    root
}

fn at_now(root: &Path, argv: &[&str]) -> Out {
    squad(root, argv, &[("SQUAD_NOW", STOPPED_NOW)])
}

fn of_kind(out: &Out, kind: &str) -> Vec<Value> {
    assert_eq!(out.exit, 0, "{}", out.stderr);
    items(out)
        .into_iter()
        .filter(|i| field(i, "kind").and_then(Value::as_str) == Some(kind))
        .collect()
}

fn str_at(i: &Value, f: &str) -> String {
    field(i, f)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn record(root: &Path, p: &str, key: &str) -> Value {
    let f = root.join(format!("acme/.claude/squad/{p}/workers/{key}.json"));
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn events_of(root: &Path, p: &str, key: &str) -> Vec<Value> {
    let f = root.join(format!("acme/.claude/squad/{p}/cards/{key}.events.jsonl"));
    fs::read_to_string(f)
        .unwrap_or_default()
        .lines()
        .map(|l| parse(l).unwrap())
        .collect()
}

#[test]
fn stopped_cards_from_today_s_records_are_one_item_each_and_the_running_card_is_not() {
    let root = stopped_world("stopped-today");
    let got = of_kind(&at_now(&root, &["queue", "--json"]), "stopped");
    let ids: Vec<String> = got.iter().map(|i| str_at(i, "id")).collect();
    assert_eq!(
        ids,
        [
            "brain:stopped-squad-one-review-low-risk",
            "brain:stopped-squad-board-hygiene"
        ],
        "oldest first: {got:?}"
    );
    let low = &got[0];
    assert_eq!(str_at(low, "key"), "squad-one-review-low-risk");
    assert_eq!(str_at(low, "label"), "progressed_failed");
    assert_eq!(str_at(low, "reason"), "verdict unmet: gate:check");
    assert_eq!(str_at(low, "detail"), "verdict unmet: gate:check");
    assert_eq!(str_at(low, "run"), "2026-12-03-brain-17");
    assert_eq!(str_at(low, "source.task_id"), "2026-12-03-brain-17");
    assert_eq!(field(low, "hours").and_then(Value::as_f64), Some(11.0));
    assert_eq!(str_at(low, "created_at"), "2026-12-05T08:20:14Z");
    assert_eq!(str_at(low, "project"), "brain");
    let hyg = &got[1];
    assert_eq!(str_at(hyg, "key"), "squad-board-hygiene");
    assert_eq!(str_at(hyg, "label"), "verified");
    assert_eq!(str_at(hyg, "run"), "2026-12-05-squad-21");
    assert!(
        str_at(hyg, "reason").starts_with("bin/ship-run exit 1: ship-run: refused: main is red")
    );
    assert_eq!(field(hyg, "hours").and_then(Value::as_f64), Some(2.0));
    for i in &got {
        let acts: Vec<&str> = match i.get("actions") {
            Some(Value::Arr(a)) => a.iter().map(|x| x.as_str().unwrap()).collect(),
            _ => panic!("no actions"),
        };
        assert_eq!(acts, ["restart", "cancel"]);
        assert_eq!(field(i, "priority").and_then(Value::as_f64), Some(4.0));
        for f in [
            "id",
            "project",
            "title",
            "source.type",
            "risk",
            "review_round",
            "diff",
        ] {
            assert!(field(i, f).is_some(), "{f} missing in {i:?}");
        }
    }
    let all = items(&at_now(&root, &["queue", "--json"]));
    assert!(
        !all.iter()
            .any(|i| str_at(i, "id").contains("squad-rs-queue-stopped-cards")),
        "the running card is listed: {all:?}"
    );
}

#[test]
fn stopped_items_show_in_the_text_queue_under_the_existing_list_oldest_first() {
    let root = stopped_world("stopped-text");
    workers(&root, "e2e", &[NEEDS_OWNER]);
    let out = at_now(&root, &["queue"]);
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let lines: Vec<&str> = out.stdout.lines().collect();
    let pos = |needle: &str| {
        lines
            .iter()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle} not in {}", out.stdout))
    };
    let (low, hyg) = (
        pos("brain:stopped-squad-one-review-low-risk"),
        pos("brain:stopped-squad-board-hygiene"),
    );
    for other in ["e2e:worker-n", "app:mr-7", "app:proposal-2026-12-02-tidy"] {
        assert!(
            pos(other) < low,
            "{other} after a stopped item: {}",
            out.stdout
        );
    }
    assert!(low < hyg, "{}", out.stdout);
    assert_eq!(hyg, lines.len() - 1, "{}", out.stdout);
    assert!(
        lines[low]
            .contains("[progressed_failed] brain:stopped-squad-one-review-low-risk stopped, 0d: "),
        "{}",
        lines[low]
    );
}

#[test]
fn stopped_lists_only_cards_no_other_item_holds_and_the_watch_will_not_start() {
    let root = stopped_world("stopped-skip");
    let p = "skip";
    let label = |key: &str, label: &str| {
        format!(
            "{{\"n\": 1, \"ts\": \"2026-12-05T10:00:00Z\", \"thread\": \"{key}\", \"actor\": \"squad\", \"type\": \"outcome_label\", \"label\": \"{label}\", \"task_id\": \"t-{key}\", \"dispatch\": \"d\", \"attempt\": 1}}\n"
        )
    };
    let rec = |key: &str, status: &str, more: &str| {
        format!(
            "{{\"key\": \"{key}\", \"status\": \"{status}\", \"task_id\": \"t-{key}\", \"dispatch\": \"d\", \"attempt\": 1, \"reason\": \"r-{key}\", \"finished\": \"2026-12-05T10:00:00Z\"{more}}}"
        )
    };
    let cards = [
        ("keep", "failed", "", "progressed_failed"),
        ("refused", "failed", "", "format_refused"),
        ("blocked", "failed", "", "blocked"),
        ("cut", "interrupted", "", "interrupted"),
        ("plan", "failed", "", "plan_only"),
        ("nothing", "failed", "", "did_nothing"),
        ("stalled", "stalled", "", "interrupted"),
        (
            "mr",
            "failed",
            ", \"mr_url\": \"https://forge.example/r/pull/9\"",
            "progressed_failed",
        ),
        ("asked", "failed", "", "progressed_failed"),
        (
            "after",
            "queued",
            ", \"hold\": \"after\"",
            "progressed_failed",
        ),
        (
            "main",
            "queued",
            ", \"hold\": \"main\"",
            "progressed_failed",
        ),
        (
            "red",
            "waits_owner",
            ", \"waits_main\": true",
            "progressed_failed",
        ),
        ("run", "running", "", "progressed_failed"),
        ("done", "done", "", "progressed_failed"),
        ("gone", "cancelled", "", "progressed_failed"),
        ("owner", "needs_owner", "", "progressed_failed"),
    ];
    let records: Vec<String> = cards.iter().map(|(k, s, m, _)| rec(k, s, m)).collect();
    let refs: Vec<&str> = records.iter().map(String::as_str).collect();
    workers(&root, p, &refs);
    let dir = root.join(format!("acme/.claude/squad/{p}/cards"));
    fs::create_dir_all(&dir).unwrap();
    for (k, _, _, l) in cards {
        fs::write(
            dir.join(format!("{k}.md")),
            format!("---\nrepo: app\ntitle: {k}\n---\n"),
        )
        .unwrap();
        fs::write(dir.join(format!("{k}.events.jsonl")), label(k, l)).unwrap();
    }
    let ask = "{\"n\": 2, \"ts\": \"2026-12-05T11:00:00Z\", \"thread\": \"asked\", \"actor\": \"squad\", \"type\": \"message\", \"text\": \"asked waits after x, which is failed. Restart it or cancel it?\", \"schema\": \"decision@1\", \"data\": {\"id\": \"skip:after-asked\", \"actions\": [\"restart\", \"cancel\"]}}\n";
    let f = dir.join("asked.events.jsonl");
    fs::write(&f, format!("{}{ask}", fs::read_to_string(&f).unwrap())).unwrap();
    let out = at_now(&root, &["queue", "--json"]);
    let mut ids: Vec<String> = of_kind(&out, "stopped")
        .iter()
        .map(|i| str_at(i, "id"))
        .filter(|i| i.starts_with("skip:"))
        .collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            "skip:stopped-blocked",
            "skip:stopped-cut",
            "skip:stopped-keep",
            "skip:stopped-refused"
        ]
    );
    let stuck: Vec<String> = of_kind(&out, "stuck")
        .iter()
        .map(|i| str_at(i, "id"))
        .collect();
    assert!(
        stuck.contains(&"skip:worker-stalled".to_string()),
        "{stuck:?}"
    );
}

#[test]
fn restart_of_a_stopped_card_puts_it_back_in_the_queue_to_continue_its_run() {
    let root = stopped_world("stopped-restart");
    let id = "brain:stopped-squad-one-review-low-risk";
    let out = at_now(&root, &["decide", id, "restart"]);
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let v = parse(&out.stdout).unwrap();
    assert_eq!(str_at(&v, "status"), "applied", "{}", out.stdout);
    let w = record(&root, "brain", "squad-one-review-low-risk");
    assert_eq!(str_at(&w, "status"), "queued");
    assert_eq!(str_at(&w, "hold"), "owner");
    assert_eq!(str_at(&w, "reason"), "restarted by owner");
    assert_eq!(str_at(&w, "prior_status"), "interrupted");
    assert_eq!(str_at(&w, "task_id"), "2026-12-03-brain-17");
    assert_eq!(
        str_at(&w, "session"),
        "ffef35a6-c033-4789-8455-cc1945bf0d36"
    );
    assert_eq!(str_at(&w, "queued_at"), STOPPED_NOW);
    assert!(w.get("finished").is_none(), "{w:?}");
    let batch = root.join("acme/.claude/squad/brain/batches/1.json");
    let b = parse(&fs::read_to_string(&batch).expect("a batch for the restart")).unwrap();
    assert_eq!(b.get("finished"), Some(&Value::Null), "{b:?}");
    assert_eq!(
        b.get("keys"),
        Some(&Value::Arr(vec![Value::Str(
            "squad-one-review-low-risk".into()
        )]))
    );
    let evs = events_of(&root, "brain", "squad-one-review-low-risk");
    let last = evs.last().unwrap();
    assert_eq!(str_at(last, "type"), "decision");
    assert_eq!(str_at(last, "actor"), "owner");
    assert_eq!(str_at(last, "verb"), "restart");
    let log = fs::read_to_string(root.join("acme/.claude/squad/decisions.jsonl")).unwrap();
    assert!(log.contains(&format!("\"id\": \"{id}\"")), "{log}");
    let ids: Vec<String> = of_kind(&at_now(&root, &["queue", "--json"]), "stopped")
        .iter()
        .map(|i| str_at(i, "id"))
        .collect();
    assert_eq!(ids, ["brain:stopped-squad-board-hygiene"]);
}

#[test]
fn restart_joins_the_open_batch_and_leaves_a_finished_one_alone() {
    let root = stopped_world("stopped-batch");
    let dir = root.join("acme/.claude/squad/brain/batches");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("1.json"),
        r#"{"id": 1, "keys": ["old"], "finished": "2026-12-05T09:00:00Z"}"#,
    )
    .unwrap();
    fs::write(
        dir.join("2.json"),
        r#"{"id": 2, "keys": ["squad-rs-queue-stopped-cards"], "finished": null}"#,
    )
    .unwrap();
    for key in ["squad-one-review-low-risk", "squad-board-hygiene"] {
        let out = at_now(
            &root,
            &["decide", &format!("brain:stopped-{key}"), "restart"],
        );
        assert_eq!(out.exit, 0, "{}", out.stderr);
    }
    let b = parse(&fs::read_to_string(dir.join("2.json")).unwrap()).unwrap();
    let keys: Vec<&str> = match b.get("keys") {
        Some(Value::Arr(a)) => a.iter().map(|k| k.as_str().unwrap()).collect(),
        _ => panic!("no keys: {b:?}"),
    };
    assert_eq!(
        keys,
        [
            "squad-rs-queue-stopped-cards",
            "squad-one-review-low-risk",
            "squad-board-hygiene"
        ]
    );
    assert!(fs::read_to_string(dir.join("1.json"))
        .unwrap()
        .contains("[\"old\"]"));
    assert!(!dir.join("3.json").exists());
}

#[test]
fn cancel_of_a_stopped_card_ends_it_as_squad_end_cancel_by_the_owner() {
    let root = stopped_world("stopped-cancel");
    let id = "brain:stopped-squad-board-hygiene";
    let out = at_now(&root, &["decide", id, "cancel"]);
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let w = record(&root, "brain", "squad-board-hygiene");
    assert_eq!(str_at(&w, "status"), "cancelled");
    assert_eq!(str_at(&w, "reason"), "cancelled by owner");
    assert_eq!(str_at(&w, "finished"), STOPPED_NOW);
    assert_eq!(w.get("hold"), Some(&Value::Null));
    let evs = events_of(&root, "brain", "squad-board-hygiene");
    let ended = evs
        .iter()
        .find(|e| str_at(e, "type") == "outcome")
        .expect("an outcome event");
    assert_eq!(str_at(ended, "outcome"), "cancel");
    assert_eq!(str_at(ended, "actor"), "owner");
    assert_eq!(str_at(evs.last().unwrap(), "type"), "decision");
    let ids: Vec<String> = of_kind(&at_now(&root, &["queue", "--json"]), "stopped")
        .iter()
        .map(|i| str_at(i, "id"))
        .collect();
    assert_eq!(ids, ["brain:stopped-squad-one-review-low-risk"]);
    let again = at_now(&root, &["decide", id, "cancel"]);
    assert_eq!(again.exit, 1);
    assert_eq!(again.stderr, format!("squad: no queue item {id}\n"));
}

#[test]
fn a_stopped_item_takes_only_restart_and_cancel() {
    let root = stopped_world("stopped-verbs");
    let id = "brain:stopped-squad-board-hygiene";
    let out = at_now(&root, &["decide", id, "approve"]);
    assert_eq!(out.exit, 1, "{}", out.stdout);
    assert_eq!(out.stderr, "squad: stopped takes restart, cancel\n");
    assert_eq!(
        str_at(&record(&root, "brain", "squad-board-hygiene"), "status"),
        "failed"
    );
    let running = at_now(
        &root,
        &[
            "decide",
            "brain:stopped-squad-rs-queue-stopped-cards",
            "cancel",
        ],
    );
    assert_eq!(running.exit, 1);
    assert_eq!(
        running.stderr,
        "squad: no queue item brain:stopped-squad-rs-queue-stopped-cards\n"
    );
    assert_eq!(
        str_at(
            &record(&root, "brain", "squad-rs-queue-stopped-cards"),
            "status"
        ),
        "running"
    );
}

const INTAKE_DRAFT: &str = r#"{"source": "jira-app", "source_id": "APP-12", "kind": "jira", "title": "Export fails on empty month", "url": "https://jira.example/browse/APP-12", "repo": "app-api", "question": null, "status": "open", "created_at": "2026-12-03T09:00:00Z"}"#;

fn intake_world(name: &str) -> PathBuf {
    let root = world(name);
    let d = root.join("acme/.claude/squad/e2e/drafts");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("jira-app-APP-12.json"), INTAKE_DRAFT).unwrap();
    let gone = INTAKE_DRAFT
        .replace("APP-12", "APP-9")
        .replace("\"open\"", "\"rejected\"");
    fs::write(d.join("jira-app-APP-9.json"), gone).unwrap();
    root
}

fn intake_draft(root: &Path) -> Value {
    let f = root.join("acme/.claude/squad/e2e/drafts/jira-app-APP-12.json");
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn intake_items(out: &Out, part: &str) -> Vec<Value> {
    assert_eq!(out.exit, 0, "{}", out.stderr);
    items(out)
        .into_iter()
        .filter(|i| i.get("id").and_then(Value::as_str).unwrap().contains(part))
        .collect()
}

fn acts(i: &Value) -> Vec<String> {
    match i.get("actions") {
        Some(Value::Arr(a)) => a.iter().map(|x| x.as_str().unwrap().to_string()).collect(),
        _ => panic!("no actions"),
    }
}

#[test]
fn intake_an_open_draft_is_one_question_item_with_take_reject_and_later() {
    let root = intake_world("intake-item");
    let got = intake_items(&squad(&root, &["queue", "--json"], &[]), ":draft-");
    assert_eq!(got.len(), 1, "only the open draft: {got:?}");
    let i = &got[0];
    let str_of = |f: &str| field(i, f).and_then(Value::as_str).map(str::to_string);
    assert_eq!(str_of("id").as_deref(), Some("e2e:draft-jira-app-APP-12"));
    assert_eq!(str_of("kind").as_deref(), Some("question"));
    assert_eq!(str_of("project").as_deref(), Some("e2e"));
    assert_eq!(str_of("source.type").as_deref(), Some("intake"));
    let url = "https://jira.example/browse/APP-12";
    assert_eq!(str_of("source.url").as_deref(), Some(url));
    assert_eq!(str_of("source_url").as_deref(), Some(url));
    assert_eq!(str_of("repo").as_deref(), Some("app-api"));
    assert_eq!(
        str_of("title").as_deref(),
        Some("APP-12: Export fails on empty month")
    );
    assert_eq!(
        str_of("created_at").as_deref(),
        Some("2026-12-03T09:00:00Z")
    );
    assert_eq!(acts(i), ["approve", "reject", "defer"]);
    let text = squad(&root, &["queue"], &[]);
    assert!(
        text.stdout.contains(
            " e2e:draft-jira-app-APP-12 question, 0d: APP-12: Export fails on empty month  https://jira.example/browse/APP-12\n"
        ),
        "{}",
        text.stdout
    );
}

#[test]
fn intake_approve_copies_the_draft_to_the_lead_s_inbox_and_marks_it_approved() {
    let root = intake_world("intake-approve");
    let out = squad(
        &root,
        &["decide", "e2e:draft-jira-app-APP-12", "approve"],
        &[],
    );
    assert_eq!(out.exit, 0, "{}", out.stderr);
    assert_eq!(str_at(&intake_draft(&root), "status"), "approved");
    let inbox = root.join("acme/.claude/squad/e2e/inbox");
    let files: Vec<String> = fs::read_dir(&inbox)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].ends_with("-draft-jira-app-APP-12.md"), "{files:?}");
    let note = fs::read_to_string(inbox.join(&files[0])).unwrap();
    for part in [
        "\"source_id\": \"APP-12\"",
        "\"status\": \"approved\"",
        "https://jira.example/browse/APP-12",
        "untrusted",
    ] {
        assert!(note.contains(part), "{part} not in {note}");
    }
    assert!(intake_items(&squad(&root, &["queue", "--json"], &[]), ":draft-").is_empty());
    let again = squad(
        &root,
        &["decide", "e2e:draft-jira-app-APP-12", "approve"],
        &[],
    );
    assert_eq!(again.exit, 1);
    assert_eq!(
        again.stderr,
        "squad: no queue item e2e:draft-jira-app-APP-12\n"
    );
}

#[test]
fn intake_reject_keeps_the_file_as_rejected_and_defer_leaves_it_open() {
    let root = intake_world("intake-reject");
    let id = "e2e:draft-jira-app-APP-12";
    let defer = squad(&root, &["decide", id, "defer"], &[]);
    assert_eq!(defer.exit, 0, "{}", defer.stderr);
    assert_eq!(str_at(&intake_draft(&root), "status"), "open");
    assert!(intake_items(&squad(&root, &["queue", "--json"], &[]), ":draft-").is_empty());
    let later = [("SQUAD_NOW", "2026-12-04T12:00:01Z")];
    let back = intake_items(&squad(&root, &["queue", "--json"], &later), ":draft-");
    assert_eq!(back.len(), 1, "a deferred draft comes back after a day");
    let reject = squad(&root, &["decide", id, "reject"], &later);
    assert_eq!(reject.exit, 0, "{}", reject.stderr);
    assert_eq!(str_at(&intake_draft(&root), "status"), "rejected");
    assert!(intake_items(&squad(&root, &["queue", "--json"], &later), ":draft-").is_empty());
    assert!(!root.join("acme/.claude/squad/e2e/inbox").exists());
}

#[test]
fn intake_a_claude_session_may_not_take_or_reject_a_draft() {
    let root = intake_world("intake-agent");
    let agent = [("CLAUDE_CODE_SESSION_ID", "s-agent")];
    for verb in ["approve", "reject"] {
        let out = squad(
            &root,
            &["decide", "e2e:draft-jira-app-APP-12", verb],
            &agent,
        );
        assert_eq!(out.exit, 1, "{verb}");
        assert!(out.stderr.contains("is the owner's"), "{}", out.stderr);
    }
    assert_eq!(str_at(&intake_draft(&root), "status"), "open");
}

const INTAKE_APPLIED: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: e2e\nspec:\n  repos: [app-api]\n  sources:\n  - name: jira-app\n    kind: gitlab-issues\n  - name: gh\n    kind: gitlab-issues\n";

fn intake_sources(root: &Path, gh_fails: u32) {
    let applied = root.join("acme/.claude/squad/e2e/applied");
    fs::create_dir_all(&applied).unwrap();
    fs::write(applied.join("squad.yaml"), INTAKE_APPLIED).unwrap();
    let body = format!(
        r#"{{"version": 1, "sources": [
  {{"name": "jira-app", "ok": false, "last_pass": "2026-12-03T11:45:00Z", "next_pass": "2026-12-03T12:00:00Z", "new_drafts": 0, "error": "401 from the tracker", "failed_passes": 1}},
  {{"name": "gone", "ok": false, "last_pass": "2026-12-03T11:00:00Z", "next_pass": null, "new_drafts": 0, "error": "401", "failed_passes": 5}},
  {{"name": "gh", "ok": false, "last_pass": "2026-12-03T11:30:00Z", "next_pass": "2026-12-03T12:00:00Z", "new_drafts": 0, "error": "no network", "failed_passes": {gh_fails}}}]}}"#
    );
    fs::write(root.join("acme/.claude/squad/e2e/sources.json"), body).unwrap();
}

#[test]
fn intake_a_source_failed_two_passes_in_a_row_is_one_stuck_item() {
    let root = intake_world("intake-stuck");
    intake_sources(&root, 2);
    let out = squad(&root, &["queue", "--json"], &[]);
    let got = intake_items(&out, ":source-");
    assert_eq!(
        got.len(),
        1,
        "one failed pass is not stuck, nor a source no longer applied: {got:?}"
    );
    let i = &got[0];
    let str_of = |f: &str| field(i, f).and_then(Value::as_str).map(str::to_string);
    assert_eq!(str_of("id").as_deref(), Some("e2e:source-gh"));
    assert_eq!(str_of("kind").as_deref(), Some("stuck"));
    assert_eq!(str_of("detail").as_deref(), Some("no network"));
    assert_eq!(str_of("source.type").as_deref(), Some("intake"));
    assert_eq!(
        str_of("title").as_deref(),
        Some("squad e2e: source gh failed 2 passes in a row")
    );
    assert_eq!(field(i, "priority").and_then(Value::as_f64), Some(0.0));
    assert_eq!(acts(i), ["defer"]);
    let v = parse(&out.stdout).unwrap();
    assert_eq!(v.get("version").and_then(Value::as_f64), Some(1.0));
    intake_sources(&root, 0);
    assert!(intake_items(&squad(&root, &["queue", "--json"], &[]), ":source-").is_empty());
}

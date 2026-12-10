use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-run-info-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let app = d.join(".claude/squad/app");
    fs::create_dir_all(app.join("cards")).unwrap();
    fs::create_dir_all(app.join("workers")).unwrap();
    fs::write(
        app.join("cards/c1.md"),
        "---\nrepo: app\ntitle: Add ping\n---\nbody\n",
    )
    .unwrap();
    d.canonicalize().unwrap()
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn squad(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env_remove("SQUAD_KEY")
        .env_remove("SQUAD_PROJECT")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn info(root: &Path) -> Value {
    let (code, out, err) = squad(root, &["run-info", "app", "c1", "--json"]);
    assert_eq!(code, 0, "{err}");
    parse(&out).unwrap()
}

fn s(v: &Value, k: &str) -> Option<String> {
    v.get(k).and_then(Value::as_str).map(String::from)
}

fn null(v: &Value, k: &str) -> bool {
    v.get(k) == Some(&Value::Null)
}

const FIELDS: [&str; 15] = [
    "project",
    "key",
    "status",
    "task_id",
    "run_dir",
    "worktree",
    "overall",
    "criteria",
    "not_verified",
    "mr_url",
    "branch",
    "why",
    "how_to_check",
    "screenshots",
    "session_id",
];

fn keys(v: &Value) -> Vec<String> {
    match v {
        Value::Obj(kv) => kv.iter().map(|(k, _)| k.clone()).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn a_built_in_worker_run_answers_from_its_record_verdict_and_shipped() {
    let r = root("builtin");
    let run = r.join("runs/c1-abc");
    let wt = run.join("worktree").display().to_string();
    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        &format!(
            r#"{{"key":"c1","repo":"app","status":"waits_owner","task_id":"c1-abc","mr_url":"https://forge.example/app/pull/7","agent_session":"s-1","agent_worktree":"{wt}"}}"#
        ),
    );
    put(
        &r,
        "runs/c1-abc/verdict.json",
        r#"{"schema":"squad.verdict/v1","task_id":"c1-abc","overall":"met","criteria":[{"name":"change","status":"MET","why":"the worker changed files"},{"name":"test","status":"MET","why":"exit 0"}],"not_verified":[]}"#,
    );
    put(
        &r,
        "runs/c1-abc/SHIPPED.json",
        r#"{"schema":"squad.shipped/v1","task_id":"c1-abc","branch":"squad/c1-abc","commit":"abc","mr_url":"https://forge.example/app/pull/7","ts":"2026-12-10T10:00:00Z"}"#,
    );
    put(&r, "runs/c1-abc/claude.log", "harness-own text\n");
    let v = info(&r);
    let _ = fs::remove_dir_all(&r);
    assert_eq!(keys(&v), FIELDS);
    assert_eq!(s(&v, "project").as_deref(), Some("app"));
    assert_eq!(s(&v, "key").as_deref(), Some("c1"));
    assert_eq!(s(&v, "status").as_deref(), Some("waits_owner"));
    assert_eq!(s(&v, "task_id").as_deref(), Some("c1-abc"));
    assert_eq!(s(&v, "run_dir"), Some(run.display().to_string()));
    assert_eq!(s(&v, "worktree"), Some(wt));
    assert_eq!(s(&v, "overall").as_deref(), Some("met"));
    let Some(Value::Arr(criteria)) = v.get("criteria") else {
        panic!("{v:?}")
    };
    assert_eq!(criteria.len(), 2);
    assert_eq!(s(&criteria[1], "name").as_deref(), Some("test"));
    assert_eq!(s(&criteria[1], "status").as_deref(), Some("MET"));
    assert_eq!(s(&criteria[1], "why").as_deref(), Some("exit 0"));
    assert_eq!(v.get("not_verified"), Some(&Value::Arr(Vec::new())));
    assert_eq!(
        s(&v, "mr_url").as_deref(),
        Some("https://forge.example/app/pull/7")
    );
    assert_eq!(s(&v, "branch").as_deref(), Some("squad/c1-abc"));
    assert!(null(&v, "why") && null(&v, "how_to_check") && null(&v, "screenshots"));
    assert_eq!(s(&v, "session_id").as_deref(), Some("s-1"));
}

#[test]
fn a_stub_harness_run_answers_from_state_sections_and_screenshots() {
    let r = root("stub");
    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        r#"{"key":"c1","repo":"app","status":"unmet","task_id":"t-2","session":"sess-9","agent_session":"other"}"#,
    );
    put(
        &r,
        "runs/t-2/verdict.json",
        r#"{"task_id":"t-2","overall":"unmet","criteria":[{"name":"verify","status":"UNMET"}],"not_verified":["ui: no simulator"]}"#,
    );
    put(
        &r,
        "runs/t-2/STATE.md",
        "## worktree\nwt/t-2\n\n## why\nThe export was slow.\nNow it streams.\n\n## how_to_check\nRun `make test`.\n\n## risk\nlow: one module\n",
    );
    put(&r, "runs/t-2/screenshots/home/before-phone.png", "x");
    put(&r, "runs/t-2/screenshots/home/after-phone.png", "x");
    put(&r, "runs/t-2/screenshots/list.png", "x");
    let v = info(&r);
    let _ = fs::remove_dir_all(&r);
    let shots = r.join("runs/t-2/screenshots");
    assert_eq!(keys(&v), FIELDS);
    assert_eq!(s(&v, "status").as_deref(), Some("unmet"));
    assert_eq!(
        s(&v, "worktree"),
        Some(r.join("wt/t-2").display().to_string())
    );
    assert_eq!(s(&v, "overall").as_deref(), Some("unmet"));
    let Some(Value::Arr(criteria)) = v.get("criteria") else {
        panic!("{v:?}")
    };
    assert_eq!(s(&criteria[0], "status").as_deref(), Some("UNMET"));
    assert_eq!(
        v.get("not_verified"),
        Some(&Value::Arr(vec![Value::str("ui: no simulator")]))
    );
    assert!(null(&v, "mr_url") && null(&v, "branch"));
    assert_eq!(
        s(&v, "why").as_deref(),
        Some("The export was slow.\nNow it streams.")
    );
    assert_eq!(s(&v, "how_to_check").as_deref(), Some("Run `make test`."));
    let want: Vec<Value> = ["home/after-phone.png", "home/before-phone.png", "list.png"]
        .iter()
        .map(|f| Value::str(&shots.join(f).display().to_string()))
        .collect();
    assert_eq!(v.get("screenshots"), Some(&Value::Arr(want)));
    assert_eq!(s(&v, "session_id").as_deref(), Some("sess-9"));
}

#[test]
fn an_empty_or_broken_run_folder_answers_null_fields() {
    let r = root("empty");
    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        r#"{"key":"c1","status":"failed","task_id":"t-3"}"#,
    );
    put(&r, "runs/t-3/verdict.json", "{not json");
    put(&r, "runs/t-3/SHIPPED.json", "[1, 2]");
    put(&r, "runs/t-3/STATE.md", "## worktree\n\n## why\n");
    fs::create_dir_all(r.join("runs/t-3/screenshots")).unwrap();
    let v = info(&r);
    let _ = fs::remove_dir_all(&r);
    assert_eq!(keys(&v), FIELDS);
    assert_eq!(s(&v, "status").as_deref(), Some("failed"));
    assert_eq!(s(&v, "task_id").as_deref(), Some("t-3"));
    for k in &FIELDS[5..14] {
        if *k != "screenshots" {
            assert!(null(&v, k), "{k}: {v:?}");
        }
    }
    assert_eq!(v.get("screenshots"), Some(&Value::Arr(Vec::new())));
    assert!(null(&v, "session_id"));
}

#[test]
fn a_missing_card_or_run_exits_1_with_the_reason() {
    let r = root("missing");
    let (code, out, err) = squad(&r, &["run-info", "app", "nope", "--json"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("app/nope") && err.contains("no card"), "{err}");

    let (code, out, err) = squad(&r, &["run-info", "app", "c1", "--json"]);
    assert_eq!((code, out.as_str()), (1, ""));
    assert!(err.contains("app/c1") && err.contains("no run"), "{err}");

    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        r#"{"key":"c1","status":"queued","task_id":""}"#,
    );
    let (code, _, err) = squad(&r, &["run-info", "app", "c1", "--json"]);
    assert_eq!(code, 1);
    assert!(err.contains("no run"), "{err}");

    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        r#"{"key":"c1","status":"running","task_id":"t-gone"}"#,
    );
    let (code, _, err) = squad(&r, &["run-info", "app", "c1", "--json"]);
    assert_eq!(code, 1);
    assert!(err.contains("t-gone"), "{err}");

    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        r#"{"key":"c1","status":"running","task_id":"../.claude"}"#,
    );
    let (code, out, _) = squad(&r, &["run-info", "app", "c1", "--json"]);
    assert_eq!((code, out.as_str()), (1, ""));

    for bad in [
        &["run-info", "app", "c1"][..],
        &["run-info", "app", "--json"],
        &["run-info", "../app", "c1", "--json"],
        &["run-info", "app", "c1", "--json", "x"],
    ] {
        let (code, _, err) = squad(&r, bad);
        assert_eq!(code, 2, "{bad:?}: {err}");
        assert!(err.contains("usage: squad run-info"), "{err}");
    }
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn a_symlink_loop_under_screenshots_stays_bounded_and_sorted() {
    let r = root("loop");
    put(
        &r,
        ".claude/squad/app/workers/c1.json",
        r#"{"key":"c1","status":"unmet","task_id":"t-4"}"#,
    );
    put(&r, "runs/t-4/screenshots/a.png", "x");
    put(&r, "runs/t-4/screenshots/a/x.png", "x");
    let shots = r.join("runs/t-4/screenshots");
    std::os::unix::fs::symlink(".", shots.join("m")).unwrap();
    std::os::unix::fs::symlink(".", shots.join("n")).unwrap();
    let v = info(&r);
    let _ = fs::remove_dir_all(&r);
    let Some(Value::Arr(found)) = v.get("screenshots") else {
        panic!("{v:?}")
    };
    let names: Vec<&str> = found.iter().filter_map(Value::as_str).collect();
    assert!(names.len() < 100, "{}", names.len());
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    assert_eq!(names[0], shots.join("a.png").display().to_string());
    assert_eq!(names[1], shots.join("a/x.png").display().to_string());
}

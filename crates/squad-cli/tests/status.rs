use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const NOW: &str = "2026-12-03T12:00:00Z";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-status-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    d
}

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_MACHINE")
        .env("SQUAD_NOW", NOW)
        .env("LAUNCH_AGENTS_DIR", root.join("agents"))
        .env("SQUAD_CLAUDE", root.join("stub/claude"))
        .output()
        .unwrap()
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad/p").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(".claude/squad/p").join(rel)).unwrap_or_default()
}

fn card(root: &Path, key: &str, extra: &str) {
    put(
        root,
        &format!("cards/{key}.md"),
        &format!("---\ntitle: the {key} card\nrepo: r\n{extra}---\nbody\n"),
    );
}

fn text(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn json(o: &Output) -> Value {
    parse(&text(o)).unwrap()
}

#[test]
fn text_names_the_lead_then_each_worker_with_its_merge_request_or_reason() {
    let root = tmp("text");
    put(&root, "lead.id", "5e55e55e-0000-4000-8000-00000000000a\n");
    put(
        &root,
        "workers/a.json",
        r#"{"key": "a", "status": "running"}"#,
    );
    put(
        &root,
        "workers/b.json",
        r#"{"key": "b", "status": "waits_owner", "mr_url": "https://forge/-/merge_requests/7", "reason": "r"}"#,
    );
    put(
        &root,
        "workers/c.json",
        r#"{"key": "c", "status": "failed", "reason": "it crashed"}"#,
    );
    let want = "lead: 5e55e55e-0000-4000-8000-00000000000a background, unknown\n\
                a: running\n\
                b: waits_owner https://forge/-/merge_requests/7\n\
                failed:\n\
                c: failed it crashed\n";
    assert_eq!(text(&squad(&root, &["status", "p"])), want);
    put(&root, "lead.asleep", "");
    let out = text(&squad(&root, &["status", "p"]));
    assert!(out.starts_with("lead: 5e55e55e-0000-4000-8000-00000000000a background, asleep\n"));
}

fn sessions(root: &Path, listed: &str) {
    let stub = root.join("stub");
    fs::create_dir_all(&stub).unwrap();
    fs::write(stub.join("agents.json"), listed).unwrap();
    fs::write(
        stub.join("claude"),
        "#!/bin/sh\ncat \"$(dirname \"$0\")/agents.json\"\n",
    )
    .unwrap();
    fs::set_permissions(stub.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn the_lead_is_alive_when_the_session_list_names_a_live_pid_and_gone_when_it_does_not() {
    let root = tmp("lead");
    put(&root, "lead-session", "s-1\n");
    let me = std::process::id();
    sessions(
        &root,
        &format!(
            r#"[{{"sessionId": "s-1", "kind": "interactive", "pid": {me}, "status": "idle", "startedAt": 1796299200000, "state": "blocked", "waitingFor": "permission"}}]"#
        ),
    );
    let v = json(&squad(&root, &["status", "p", "--json"]));
    let want = format!(
        r#"{{"session": "s-1", "kind": "interactive", "pid": {me}, "status": "idle", "alive": true, "login": false, "since": "2026-12-03T12:00:00Z", "waiting": "permission", "asleep": false}}"#
    );
    assert_eq!(v.get("lead"), Some(&parse(&want).unwrap()));
    sessions(&root, "[]");
    let out = text(&squad(&root, &["status", "p"]));
    assert_eq!(out, "lead: s-1 interactive, gone\nno workers\n");
}

#[test]
fn an_empty_project_says_no_lead_and_no_workers() {
    let root = tmp("empty");
    assert_eq!(
        text(&squad(&root, &["status", "p"])),
        "lead: none\nno workers\n"
    );
}

#[test]
fn status_refuses_a_project_that_is_no_slug() {
    let root = tmp("usage");
    let o = squad(&root, &["status", "P!"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "usage: bin/squad status <project> ...\n"
    );
}

#[test]
fn idle_exits_one_while_a_worker_runs() {
    let root = tmp("idle");
    put(&root, "workers/a.json", r#"{"key": "a", "status": "done"}"#);
    assert_eq!(
        squad(&root, &["status", "p", "--idle"]).status.code(),
        Some(0)
    );
    put(
        &root,
        "workers/b.json",
        r#"{"key": "b", "status": "running"}"#,
    );
    let o = squad(&root, &["status", "p", "--idle"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(o.stdout.is_empty());
}

#[test]
fn a_status_change_is_one_event_in_the_cards_thread_and_a_second_status_adds_none() {
    let root = tmp("sync");
    card(&root, "w", "");
    put(
        &root,
        "workers/w.json",
        r#"{"key": "w", "repo": "r", "status": "running"}"#,
    );
    text(&squad(&root, &["status", "p"]));
    text(&squad(&root, &["status", "p"]));
    let state = r#"{"n": 1, "ts": "2026-12-03T12:00:00Z", "thread": "w", "actor": "worker-w", "type": "state", "status": "running"}"#;
    assert_eq!(read(&root, "cards/w.events.jsonl"), format!("{state}\n"));
    assert_eq!(
        read(&root, "reads.json"),
        "{\n \"worker-w\": {\n  \"w\": 1\n }\n}"
    );
    assert_eq!(
        read(&root, "journal-sync.json"),
        "{\n \"w\": {\n  \"status\": \"running\",\n  \"step\": null,\n  \"mr\": null\n }\n}"
    );
}

#[test]
fn a_merge_request_is_an_mr_event_with_its_risk_and_the_tests_it_added() {
    let root = tmp("mr");
    card(&root, "w", "");
    put(
        &root,
        "workers/w.json",
        r#"{"key": "w", "repo": "r", "status": "running", "mr_url": "https://forge/-/merge_requests/9", "risk": "low", "proof": {"tests_added": [{"name": "t1"}, {"file": "x"}]}}"#,
    );
    text(&squad(&root, &["status", "p"]));
    let lines: Vec<Value> = read(&root, "cards/w.events.jsonl")
        .lines()
        .map(|l| parse(l).unwrap())
        .collect();
    let kinds: Vec<&str> = lines
        .iter()
        .map(|e| e.get("type").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["state", "mr", "proof"]);
    assert_eq!(
        lines[1].get("text"),
        Some(&Value::str("https://forge/-/merge_requests/9"))
    );
    assert_eq!(lines[1].get("risk"), Some(&Value::str("low")));
    let tests = lines[2].get("data").and_then(|d| d.get("tests")).cloned();
    assert_eq!(tests, Some(Value::Arr(vec![Value::str("t1")])));
    assert_eq!(read(&root, "reads.json").matches("\"w\": 3").count(), 1);
}

#[test]
fn a_finished_run_is_a_summary_event_from_its_state_file_and_verdict() {
    let root = tmp("summary");
    card(&root, "w", "");
    put(
        &root,
        "workers/w.json",
        r#"{"key": "w", "repo": "r", "status": "done", "task_id": "t-1"}"#,
    );
    let run = root.join("runs/t-1");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("STATE.md"),
        "## behaviour\nexport has totals\n\n## assumptions\n- picked csv\n- kept order\nnot a pick\n## risk\nlow\n",
    )
    .unwrap();
    fs::write(run.join("verdict.json"), r#"{"overall": "all-met"}"#).unwrap();
    text(&squad(&root, &["status", "p"]));
    let last = read(&root, "cards/w.events.jsonl")
        .lines()
        .last()
        .unwrap()
        .to_string();
    let want = r#"{"n": 3, "ts": "2026-12-03T12:00:00Z", "thread": "w", "actor": "worker-w", "type": "summary", "text": "export has totals", "schema": "summary@1", "data": {"verdict": "all-met", "decided": ["picked csv", "kept order"], "mr": null}}"#;
    assert_eq!(last, want);
}

#[test]
fn a_merge_request_waiting_tells_the_owner_in_the_thread_the_card_came_from() {
    let root = tmp("from");
    card(&root, "w", "from: #p t-1\n");
    put(&root, "threads/t-1.events.jsonl", "");
    put(
        &root,
        "workers/w.json",
        r#"{"key": "w", "repo": "r", "status": "waits_owner", "mr_url": "https://forge/-/merge_requests/4"}"#,
    );
    let v = json(&squad(&root, &["status", "p", "--json"]));
    let said = read(&root, "threads/t-1.events.jsonl");
    let want = r#"{"n": 1, "ts": "2026-12-03T12:00:00Z", "thread": "t-1", "actor": "lead-p", "type": "message", "text": "@you the w card: the merge request waits for you, https://forge/-/merge_requests/4", "mentions": ["owner"]}"#;
    assert_eq!(said, format!("{want}\n"));
    let Some(Value::Arr(threads)) = v.get("threads") else {
        panic!("no threads")
    };
    let ids: Vec<&str> = threads
        .iter()
        .map(|t| t.get("id").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(ids, ["w", "t-1"]);
    assert_eq!(threads[0].get("from"), Some(&Value::str("t-1")));
}

#[test]
fn a_continuing_cards_journal_folds_into_its_first_cards_thread_once() {
    let root = tmp("fold");
    card(&root, "a", "");
    card(&root, "b", "continues: a\n");
    put(
        &root,
        "cards/a.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T10:00:00Z\", \"thread\": \"a\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"hi\"}\n",
    );
    put(
        &root,
        "cards/b.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"b\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"more\"}\n\
         {\"n\": 2, \"ts\": \"2026-12-03T11:01:00Z\", \"thread\": \"b\", \"actor\": \"lead-p\", \"type\": \"react\", \"target\": 1}\n",
    );
    let v = json(&squad(&root, &["status", "p", "--json"]));
    assert!(!root.join(".claude/squad/p/cards/b.events.jsonl").exists());
    let a = read(&root, "cards/a.events.jsonl");
    let folded: Vec<&str> = a.lines().skip(1).collect();
    assert_eq!(
        folded,
        [
            r#"{"n": 2, "ts": "2026-12-03T11:00:00Z", "thread": "a", "actor": "owner", "type": "message", "text": "more", "folded_from": ["b", 1]}"#,
            r#"{"n": 3, "ts": "2026-12-03T11:01:00Z", "thread": "a", "actor": "lead-p", "type": "react", "target": 2, "folded_from": ["b", 2]}"#,
        ]
    );
    let Some(Value::Arr(threads)) = v.get("threads") else {
        panic!("no threads")
    };
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].get("events"), Some(&Value::int(3)));
    assert_eq!(threads[0].get("unread"), Some(&Value::int(3)));
}

#[test]
fn a_continuing_cards_journal_with_a_torn_line_is_kept_not_folded() {
    let root = tmp("torn");
    card(&root, "a", "");
    card(&root, "b", "continues: a\n");
    let torn =
        "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"type\": \"message\"}\n{\"n\": 2, \"ts\n";
    put(&root, "cards/b.events.jsonl", torn);
    text(&squad(&root, &["status", "p"]));
    assert_eq!(read(&root, "cards/b.events.jsonl"), torn);
    assert_eq!(read(&root, "cards/a.events.jsonl"), "");
}

#[test]
fn waiting_on_owner_counts_only_the_latest_worker_of_each_retry_line() {
    let root = tmp("lineage");
    put(
        &root,
        "workers/x.json",
        r#"{"key": "x", "status": "failed", "thread": "c", "started": "2026-12-03T10:00:00Z"}"#,
    );
    put(
        &root,
        "workers/x-r2.json",
        r#"{"key": "x-r2", "status": "running", "thread": "c", "started": "2026-12-03T11:00:00Z"}"#,
    );
    put(
        &root,
        "workers/y.json",
        r#"{"key": "y", "status": "stalled", "started": "2026-12-03T10:00:00Z"}"#,
    );
    put(
        &root,
        "workers/z.json",
        r#"{"key": "z", "status": "waits_owner", "waits_main": "main is red"}"#,
    );
    let v = json(&squad(&root, &["status", "p", "--json"]));
    assert_eq!(v.get("waiting_on_owner"), Some(&Value::int(1)));
}

#[test]
fn the_last_batch_and_up_to_five_finished_ones_with_their_summary() {
    let root = tmp("batches");
    put(
        &root,
        "workers/k.json",
        r#"{"key": "k", "status": "queued"}"#,
    );
    put(
        &root,
        "batches/1.json",
        r#"{"id": 1, "keys": ["j"], "finished": "2026-12-01T10:00:00Z", "report": null}"#,
    );
    put(
        &root,
        "batches/2.json",
        r#"{"id": 2, "keys": ["i"], "finished": "2026-12-02T10:00:00Z", "report": {"summary": "two shipped"}}"#,
    );
    put(
        &root,
        "batches/10.json",
        r#"{"id": 10, "keys": ["k"], "finished": null, "report": null}"#,
    );
    let v = json(&squad(&root, &["status", "p", "--json"]));
    assert_eq!(
        v.get("batch").and_then(|b| b.get("id")),
        Some(&Value::int(10))
    );
    let Some(Value::Arr(ws)) = v.get("workers") else {
        panic!("no workers")
    };
    assert_eq!(ws[0].get("batch"), Some(&Value::int(10)));
    let summaries: Vec<&str> = match v.get("batches") {
        Some(Value::Arr(bs)) => bs
            .iter()
            .map(|b| b.get("summary").unwrap().as_str().unwrap())
            .collect(),
        _ => panic!("no batches"),
    };
    assert_eq!(summaries, ["two shipped", "finished without a report"]);
}

#[test]
fn the_owners_message_while_the_lead_starts_shows_the_lead_typing() {
    let root = tmp("typing");
    put(&root, "lead.starting", "");
    put(
        &root,
        "threads/t-1.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T11:59:00Z\", \"thread\": \"t-1\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"hi\"}\n",
    );
    put(
        &root,
        "threads/t-2.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T11:50:00Z\", \"thread\": \"t-2\", \"actor\": \"owner\", \"type\": \"message\", \"text\": \"old\"}\n",
    );
    let v = json(&squad(&root, &["status", "p", "--json"]));
    let typing = r#"[{"thread": "t-1", "actor": "lead-p", "doing": "starting"}]"#;
    assert_eq!(v.get("typing"), Some(&parse(typing).unwrap()));
}

#[test]
fn every_project_lists_its_lead_workers_and_the_owners_inbox() {
    let root = tmp("all");
    put(&root, "SQUAD.md", "# squad: p\n\nrepos: r\n");
    put(
        &root,
        "workers/a.json",
        r#"{"key": "a", "status": "running"}"#,
    );
    put(&root, "model.json", r#"{"workers": 2, "model": "m1"}"#);
    put(
        &root,
        "threads/t-1.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T11:00:00Z\", \"thread\": \"t-1\", \"actor\": \"lead-p\", \"type\": \"message\", \"text\": \"@you look\", \"mentions\": [\"owner\"]}\n",
    );
    put(
        &root,
        "threads/t-2.events.jsonl",
        "{\"n\": 1, \"ts\": \"2026-12-03T11:30:00Z\", \"thread\": \"t-2\", \"actor\": \"lead-p\", \"type\": \"message\", \"text\": \"@you https://f/-/merge_requests/3 merged\", \"mentions\": [\"owner\"]}\n",
    );
    put(
        &root,
        "workers/m.json",
        r#"{"key": "m", "status": "done", "mr_url": "https://f/-/merge_requests/3"}"#,
    );
    fs::create_dir_all(root.join(".claude/squad/free")).unwrap();
    fs::write(root.join(".claude/squad/free/SQUAD.md"), "name: Ideas\n").unwrap();
    fs::create_dir_all(root.join(".config/squad")).unwrap();
    fs::write(
        root.join(".config/squad/machine.yaml"),
        "apiVersion: squad/v1\nkind: Machine\nspec:\n  workers:\n    max: 4\n",
    )
    .unwrap();
    let v = json(&squad(&root, &["status", "--json"]));
    assert_eq!(
        v.get("machine"),
        Some(&parse(r#"{"used": 1, "max": 4, "free": 3}"#).unwrap())
    );
    let Some(Value::Arr(leads)) = v.get("leads") else {
        panic!("no leads")
    };
    let names: Vec<&str> = leads
        .iter()
        .map(|l| l.get("project").unwrap().as_str().unwrap())
        .collect();
    assert_eq!(names, ["free", "p"]);
    assert_eq!(leads[0].get("channel"), Some(&Value::str("free")));
    assert_eq!(leads[0].get("name"), Some(&Value::str("Ideas")));
    assert_eq!(leads[1].get("unread"), Some(&Value::int(2)));
    assert_eq!(leads[1].get("model"), Some(&Value::str("m1")));
    let inbox = r#"[{"project": "p", "thread": "t-1", "card": false, "why": "mention", "unread": 1, "last": {"n": 1, "ts": "2026-12-03T11:00:00Z", "actor": "lead-p", "type": "message", "text": "@you look"}}]"#;
    assert_eq!(v.get("inbox"), Some(&parse(inbox).unwrap()));
    assert_eq!(leads[1].get("persistent"), Some(&Value::Bool(false)));
    fs::create_dir_all(root.join("agents")).unwrap();
    fs::write(root.join("agents/local.acme.squad-revive.plist"), "").unwrap();
    let v = json(&squad(&root, &["status", "--json"]));
    let leads = match v.get("leads") {
        Some(Value::Arr(l)) => l.clone(),
        _ => panic!("no leads"),
    };
    assert_eq!(leads[1].get("persistent"), Some(&Value::Bool(true)));
    let lines = text(&squad(&root, &["status"]));
    assert_eq!(
        lines,
        "workers: 1 of 4 on this machine, 3 free\nfree: 0 of 3 workers, lead none\np: 1 of 2 workers, lead none\n"
    );
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-xafter-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/app")).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn script(root: &Path, name: &str, body: &str) -> String {
    let f = root.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f.to_string_lossy().into_owned()
}

fn ai_core_board_with_card_x(root: &Path, record_of_x: Option<&str>) {
    put(
        root,
        "ai-core/SQUAD.md",
        "# squad: ai-core\n\nrepos: ai-core\n",
    );
    put(
        root,
        "ai-core/cards/x.md",
        "---\ntitle: x\nrepo: ai-core\n---\nx\n",
    );
    if let Some(r) = record_of_x {
        put(root, "ai-core/workers/x.json", r);
    }
}

fn app_card_k_queued_after(root: &Path, after: &str) {
    put(root, "app/SQUAD.md", "# squad: app\n\nrepos: r\n");
    put(
        root,
        "app/cards/k.md",
        &format!("---\ntitle: k\nrepo: r\nafter: {after}\n---\nbody\n"),
    );
    put(
        root,
        "app/queue.json",
        r#"[{"project": "app", "key": "k", "priority": 0, "queued_at": "2026-12-03T00:00:00Z", "blocker": {"kind": "new", "text": ""}}]"#,
    );
    let starter = script(root, "starter", "exit 0");
    put(
        root,
        "app/applied/squad.yaml",
        &format!(
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{starter}\"]\n"
        ),
    );
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env_remove("SQUAD_MACHINE");
    for k in ["SQUAD_TICK_SEC", "SQUAD_FORGE_COMMAND"] {
        c.env_remove(k);
    }
    let o: Output = c.envs(env.iter().copied()).output().unwrap();
    assert!(o.status.success(), "{o:?}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn tick(root: &Path) -> String {
    squad(root, &["tick", "app"], &[])
}

fn forge_answering(root: &Path, state: &str) -> String {
    script(
        root,
        &format!("forge-{state}"),
        &format!("cat >/dev/null; echo '{{\"state\": \"{state}\"}}'"),
    )
}

const HELD: &str = "waiting k: after: after ai-core/x, which has not merged";

#[test]
fn a_done_card_in_the_other_project_meets_the_after() {
    let root = tmp("done");
    ai_core_board_with_card_x(
        &root,
        Some(r#"{"key": "x", "repo": "ai-core", "status": "done"}"#),
    );
    app_card_k_queued_after(&root, "ai-core/x");
    assert_eq!(tick(&root), "started k\n");
}

#[test]
fn a_merge_request_the_forge_reports_merged_meets_the_after() {
    let root = tmp("merged");
    ai_core_board_with_card_x(
        &root,
        Some(
            r#"{"key": "x", "repo": "ai-core", "status": "waits_owner", "mr_url": "https://forge/mr/9"}"#,
        ),
    );
    app_card_k_queued_after(&root, "ai-core/x");
    let open = forge_answering(&root, "opened");
    assert_eq!(
        squad(&root, &["tick", "app"], &[("SQUAD_FORGE_COMMAND", &open)]),
        format!("{HELD} (waits_owner)\n")
    );
    let merged = forge_answering(&root, "merged");
    assert_eq!(
        squad(&root, &["tick", "app"], &[("SQUAD_FORGE_COMMAND", &merged)]),
        "started k\n"
    );
}

#[test]
fn an_unmerged_card_in_the_other_project_holds_with_its_status() {
    for status in ["queued", "running", "failed"] {
        let root = tmp(&format!("held-{status}"));
        ai_core_board_with_card_x(
            &root,
            Some(&format!(
                r#"{{"key": "x", "repo": "ai-core", "status": "{status}"}}"#
            )),
        );
        app_card_k_queued_after(&root, "ai-core/x");
        assert_eq!(tick(&root), format!("{HELD} ({status})\n"), "{status}");
    }
}

#[test]
fn a_missing_project_or_card_holds_with_a_reason_that_says_which() {
    let root = tmp("no-project");
    app_card_k_queued_after(&root, "ai-core/x");
    assert_eq!(
        tick(&root),
        "waiting k: after: after ai-core/x: no project ai-core\n"
    );

    let root = tmp("no-card");
    ai_core_board_with_card_x(&root, None);
    fs::remove_file(root.join(".claude/squad/ai-core/cards/x.md")).unwrap();
    app_card_k_queued_after(&root, "ai-core/x");
    assert_eq!(
        tick(&root),
        "waiting k: after: after ai-core/x: no card x in ai-core\n"
    );

    let root = tmp("no-record");
    ai_core_board_with_card_x(&root, None);
    app_card_k_queued_after(&root, "ai-core/x");
    assert_eq!(tick(&root), format!("{HELD} (no worker yet)\n"));
}

#[test]
fn a_project_part_that_is_not_a_slug_reads_as_no_project() {
    let root = tmp("not-slug");
    app_card_k_queued_after(&root, "../x");
    assert_eq!(tick(&root), "waiting k: after: after ../x: no project ..\n");
}

#[test]
fn squad_run_holds_with_the_cross_project_reason() {
    let root = tmp("run");
    app_card_k_queued_after(&root, "ai-core/x");
    let o = squad(
        &root,
        &["run", "app", "k"],
        &[("SQUAD_MAIN_HEALTH", "/usr/bin/true")],
    );
    assert!(
        o.starts_with(
            "waiting k: after ai-core/x: no project ai-core; run it again once it merges\n"
        ),
        "{o}"
    );
}

#[test]
fn status_shows_a_never_started_card_waiting_on_the_other_project() {
    let root = tmp("status");
    ai_core_board_with_card_x(
        &root,
        Some(r#"{"key": "x", "repo": "ai-core", "status": "running"}"#),
    );
    app_card_k_queued_after(&root, "ai-core/x");
    let text = squad(&root, &["status", "app"], &[]);
    assert!(text.ends_with("\nk: waiting after ai-core/x\n"), "{text}");

    ai_core_board_with_card_x(
        &root,
        Some(r#"{"key": "x", "repo": "ai-core", "status": "done"}"#),
    );
    let text = squad(&root, &["status", "app"], &[]);
    assert!(!text.contains("waiting after"), "{text}");
}

#[test]
fn a_same_project_after_behaves_as_before() {
    let root = tmp("same");
    put(
        &root,
        "app/workers/a.json",
        r#"{"key": "a", "repo": "r", "status": "failed"}"#,
    );
    app_card_k_queued_after(&root, "a");
    assert_eq!(
        tick(&root),
        "waiting k: after: after a, which has not merged (failed)\n"
    );
    put(
        &root,
        "app/workers/a.json",
        r#"{"key": "a", "repo": "r", "status": "done"}"#,
    );
    assert_eq!(tick(&root), "started k\n");

    let root = tmp("same-missing");
    app_card_k_queued_after(&root, "gone");
    assert_eq!(
        tick(&root),
        "waiting k: after: after gone, which has not merged (no worker yet)\n"
    );
}

#[test]
fn a_dead_end_card_in_the_other_project_goes_to_the_owner_as_today() {
    for status in ["needs_owner", "cancelled"] {
        let root = tmp(&format!("dead-{status}"));
        ai_core_board_with_card_x(
            &root,
            Some(&format!(
                r#"{{"key": "x", "repo": "ai-core", "status": "{status}"}}"#
            )),
        );
        app_card_k_queued_after(&root, "ai-core/x");
        assert_eq!(
            tick(&root),
            format!("waiting k: waits_owner: after ai-core/x is {status}\n"),
            "{status}"
        );
    }
}

#[test]
fn an_after_that_names_the_card_itself_by_its_project_is_refused() {
    let root = tmp("self");
    app_card_k_queued_after(&root, "app/k");
    let o = squad(
        &root,
        &["run", "app", "k"],
        &[("SQUAD_MAIN_HEALTH", "/usr/bin/true")],
    );
    assert!(
        o.starts_with("refused k: its after: names the card itself\n"),
        "{o}"
    );
}

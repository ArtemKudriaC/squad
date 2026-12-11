use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn squad(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env_remove("SQUAD_MACHINE")
        .env("SQUAD_NOW", "2026-12-03T12:00:00Z")
        .env("LAUNCH_AGENTS_DIR", root.join("agents"))
        .env("SQUAD_CLAUDE", root.join("no-claude"))
        .output()
        .unwrap()
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn get<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(v, |v, k| {
        v.get(k).unwrap_or_else(|| panic!("no {k} in {v:?}"))
    })
}

fn arr(v: &Value) -> &[Value] {
    match v {
        Value::Arr(a) => a,
        _ => panic!("not a list: {v:?}"),
    }
}

#[test]
fn snapshot_has_every_project_with_its_lead_cards_queue_asks_and_threads() {
    let root: PathBuf = std::env::temp_dir().join(format!("squad-snapshot-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for p in ["app", "web"] {
        put(
            &root,
            &format!("{p}/SQUAD.md"),
            &format!("# squad: {p}\n\nrepos: {p}\n"),
        );
    }
    put(
        &root,
        "app/lead.id",
        "5e55e55e-0000-4000-8000-00000000000a\n",
    );
    put(
        &root,
        "app/model.json",
        "{\"model\": \"opus\", \"effort\": \"high\"}",
    );
    put(
        &root,
        "app/cards/low.md",
        "---\ntitle: Low one\nrepo: app\npriority: 1\neffort: low\njira: APP-7\n---\nbody\n",
    );
    put(
        &root,
        "app/cards/high.md",
        "---\ntitle: High one\nrepo: app\npriority: 5\n---\nbody\n",
    );
    for (k, at) in [
        ("low", "2026-12-03T10:00:00Z"),
        ("high", "2026-12-03T11:00:00Z"),
    ] {
        put(
            &root,
            &format!("app/workers/{k}.json"),
            &format!("{{\"key\": \"{k}\", \"status\": \"queued\", \"queued_at\": \"{at}\"}}"),
        );
    }
    put(
        &root,
        "app/threads/t1.events.jsonl",
        "{\"type\": \"message\", \"actor\": \"owner\", \"text\": \"hello lead\", \"ts\": \"2026-12-03T11:30:00Z\"}\n",
    );
    assert!(squad(&root, &["now", "app", "reading", "the", "queue"])
        .status
        .success());
    let asked = squad(&root, &["ask", "app", "Ship the low one?"]);
    assert!(
        asked.status.success(),
        "{}",
        String::from_utf8_lossy(&asked.stderr)
    );

    let out = squad(&root, &["snapshot", "--json"]);
    let bad = squad(&root, &["snapshot"]);
    let _ = fs::remove_dir_all(&root);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        bad.status.code(),
        Some(2),
        "snapshot prints only JSON, so --json is required"
    );
    let s = parse(&String::from_utf8_lossy(&out.stdout)).unwrap();

    assert_eq!(get(&s, &["version"]), &Value::int(1));
    let lead = arr(get(&s, &["leads"]))
        .iter()
        .find(|l| get(l, &["project"]) == &Value::str("app"))
        .expect("app's lead row");
    assert_eq!(
        get(lead, &["now", "text"]),
        &Value::str("reading the queue")
    );
    assert_eq!(get(lead, &["model"]), &Value::str("opus"));
    assert_eq!(get(lead, &["effort"]), &Value::str("high"));
    assert!(
        !arr(get(&s, &["asks"])).is_empty(),
        "the owner's ask is in the snapshot"
    );

    let projects = arr(get(&s, &["projects"]));
    let names: Vec<&Value> = projects.iter().map(|p| get(p, &["project"])).collect();
    assert_eq!(names, [&Value::str("app"), &Value::str("web")]);
    let app = &projects[0];
    assert_eq!(get(app, &["status", "project"]), &Value::str("app"));
    let cards = arr(get(app, &["cards"]));
    assert_eq!(cards.len(), 2);
    assert_eq!(get(&cards[1], &["key"]), &Value::str("low"));
    assert_eq!(get(&cards[1], &["fields", "effort"]), &Value::str("low"));
    assert_eq!(get(&cards[1], &["fields", "jira"]), &Value::str("APP-7"));
    assert!(
        cards[1].get("body").is_none(),
        "bodies stay out of the snapshot"
    );
    let queue = arr(get(app, &["queue"]));
    let order: Vec<(&Value, &Value)> = queue
        .iter()
        .map(|e| (get(e, &["key"]), get(e, &["position"])))
        .collect();
    assert_eq!(
        order,
        [
            (&Value::str("high"), &Value::int(1)),
            (&Value::str("low"), &Value::int(2))
        ],
        "the queue is in start order: priority first"
    );
    assert!(
        app.get("threads").is_none(),
        "thread heads are in status.threads only"
    );
    let threads = arr(get(app, &["status", "threads"]));
    assert!(
        threads
            .iter()
            .any(|t| get(t, &["title"]) == &Value::str("hello lead")),
        "{threads:?}"
    );
    assert!(arr(get(&projects[1], &["cards"])).is_empty());
    assert!(
        cards[1].get("long").is_none(),
        "no field is long, so none is named"
    );
}

#[test]
fn a_card_field_over_300_characters_is_named_in_long_and_left_out() {
    let root: PathBuf =
        std::env::temp_dir().join(format!("squad-snapshot-long-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    put(&root, "app/SQUAD.md", "# squad: app\n\nrepos: app\n");
    let (edge, over) = ("e".repeat(300), "t".repeat(301));
    put(
        &root,
        "app/cards/c.md",
        &format!("---\ntitle: {over}\nrepo: app\nedge: {edge}\ntests: {over}\n---\nbody\n"),
    );
    let out = squad(&root, &["snapshot", "--json"]);
    let _ = fs::remove_dir_all(&root);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let s = parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
    let project = &arr(get(&s, &["projects"]))[0];
    let card = &arr(get(project, &["cards"]))[0];
    assert_eq!(get(card, &["fields", "edge"]), &Value::str(&edge));
    assert_eq!(get(card, &["fields", "title"]), &Value::str(&over));
    assert!(card.get("fields").and_then(|f| f.get("tests")).is_none());
    assert_eq!(get(card, &["long"]), &Value::Arr(vec![Value::str("tests")]));
}

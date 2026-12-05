use squad_adapters::ops::SystemOps;
use squad_adapters::{
    board, gaps, pass_command, AdapterForge, CommandLaunch, FileStore, SystemClock, SystemLoad,
    FORGE_TIMEOUT, STATE_DIR,
};
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
use squad_core::queue::Host;
use squad_core::Engine;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

const OWNER_SCHEDULE: &str = r#"{"items": [{"id": "s1", "spec": "in 1m standup", "text": "standup now", "actor": "owner", "every": null, "next": "2000-01-01T00:00:00Z", "thread": null, "remind": false}]}"#;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-gap-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write(f: &Path, text: &str) {
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn aged(f: &Path, secs_ago: u64) {
    let t = SystemTime::now() - Duration::from_secs(secs_ago);
    fs::File::options()
        .write(true)
        .open(f)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

fn a_claude_that_lists_lead_1_as_running() {
    static STUB: OnceLock<PathBuf> = OnceLock::new();
    let stub = STUB.get_or_init(|| {
        let stub = tmp("claude").join("claude");
        write(
            &stub,
            &format!(
                "#!/bin/sh\ncase \"$1\" in agents) echo '[{{\"id\": \"lead-1\", \"pid\": {}}}]' ;; esac\nexit 0\n",
                std::process::id()
            ),
        );
        fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
        stub
    });
    std::env::set_var("SQUAD_CLAUDE", stub);
}

fn project(root: &Path) -> PathBuf {
    a_claude_that_lists_lead_1_as_running();
    let d = root.join(STATE_DIR).join("p");
    write(&d.join("SQUAD.md"), "# squad: p\n\nrepos: app\n");
    write(&d.join("lead.id"), "lead-1\n");
    d
}

fn asleep(d: &Path) {
    write(&d.join("lead.asleep"), "lead-1\n");
    aged(&d.join("lead.asleep"), 60);
}

fn a_frozen_card_with_the_owner_s_words(root: &Path, d: &Path) {
    write(
        &d.join("cards/k.md"),
        "---\nrepo: app\n---\nexport the totals\n",
    );
    write(
        &d.join("workers/k.json"),
        "{\"key\": \"k\", \"repo\": \"app\", \"status\": \"waits_owner\", \"session\": \"s-1\", \"task_id\": \"t-k\", \"dispatch\": \"d0\", \"attempt\": 1}",
    );
    aged(&d.join("workers/k.json"), 120);
    write(&d.join("news/k.rework.md"), "also  add\nthe column\n");
    write(
        &d.join("applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/runner]\n",
    );
    let runner = root.join("bin/runner");
    write(
        &runner,
        "#!/bin/sh\ncat > \"$(dirname \"$0\")/asked.json\"\necho '{\"argv\": [\"/bin/sh\", \"-c\", \"echo resumed $SQUAD_KEY\"], \"env\": {\"set\": {}, \"unset\": []}}'\n",
    );
    fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
    write(&root.join("runs/t-k/REQUEST.md"), "r\n");
}

fn watch(root: &Path) -> Vec<String> {
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: FileStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let ops = SystemOps {
        root: root.to_path_buf(),
        state: state.clone(),
    };
    let launch = CommandLaunch {
        root: root.to_path_buf(),
        state,
    };
    let forge = AdapterForge {
        root: root.to_path_buf(),
        command: None,
        timeout: FORGE_TIMEOUT,
    };
    let machine = Machine::default();
    let host = Host {
        load: &SystemLoad,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let lead = board::lead_with_asleep(&engine, "p", root);
    let mut out = engine.watch("p", &host, &ops, lead).unwrap();
    out.extend(gaps::pass(root, "p"));
    out
}

fn inbox(d: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(d.join("inbox"))
        .map(|r| {
            r.flatten()
                .map(|f| f.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn events(d: &Path, key: &str) -> Vec<Value> {
    fs::read_to_string(d.join(format!("cards/{key}.events.jsonl")))
        .unwrap_or_default()
        .lines()
        .map(|l| parse(l).unwrap())
        .collect()
}

#[test]
fn the_owner_s_words_on_a_frozen_card_start_one_rework_round() {
    let root = tmp("rework");
    let d = project(&root);
    a_frozen_card_with_the_owner_s_words(&root, &d);

    let out = gaps::pass(&root, "p");

    assert_eq!(out.len(), 1, "{out:?}");
    assert!(
        out[0].starts_with(
            "k: a rework round from its card (resumed session s-1, log runs/t-k/rework-"
        ),
        "{out:?}"
    );
    assert!(!d.join("news/k.rework.md").exists(), "the words were taken");
    let asked = fs::read_to_string(root.join("bin/asked.json")).unwrap();
    assert!(
        asked.contains("the owner added words to the card .claude/squad/p/cards/k.md after its contract froze; re-read the card and do a rework round from it. The words: also add the column"),
        "{asked}"
    );
    assert_eq!(
        fs::read_to_string(root.join("runs/t-k/card.md")).unwrap(),
        "---\nrepo: app\n---\nexport the totals\n",
        "the round starts from the card as it is now"
    );
    let rows = fs::read_to_string(root.join(STATE_DIR).join("decisions.jsonl")).unwrap();
    let row = parse(rows.lines().next().unwrap()).unwrap();
    assert_eq!(row.get("verb").and_then(Value::as_str), Some("rework"));
    assert_eq!(row.get("kind").and_then(Value::as_str), Some("card"));
    assert_eq!(row.get("id").and_then(Value::as_str), Some("p:worker-k"));
    assert_eq!(
        events(&d, "k").last().and_then(|e| e.get("type").cloned()),
        Some(Value::str("rework"))
    );
    let w = parse(&fs::read_to_string(d.join("workers/k.json")).unwrap()).unwrap();
    assert_eq!(w.get("attempt").and_then(Value::as_f64), Some(2.0));

    assert_eq!(gaps::pass(&root, "p"), Vec::<String>::new(), "one round");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn words_on_a_card_with_no_round_to_resume_wait_in_the_card() {
    let root = tmp("no-round");
    let d = project(&root);
    write(
        &d.join("workers/k.json"),
        "{\"key\": \"k\", \"repo\": \"app\", \"status\": \"done\"}",
    );
    write(&d.join("cards/k.md"), "---\nrepo: app\n---\nx\n");
    write(&d.join("news/k.rework.md"), "more\n");
    write(&d.join("news/r.rework.md"), "wait\n");
    write(
        &d.join("workers/r.json"),
        "{\"key\": \"r\", \"status\": \"running\"}",
    );

    assert_eq!(gaps::pass(&root, "p"), Vec::<String>::new());

    assert!(!d.join("news/k.rework.md").exists());
    assert!(
        d.join("news/r.rework.md").exists(),
        "a running worker's words wait for its verdict"
    );
    assert_eq!(
        events(&d, "k").last().and_then(|e| e.get("text").cloned()),
        Some(Value::str("no round to resume (status done, session none); the words wait in the card for its next run"))
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_due_schedule_wakes_its_session_once() {
    let root = tmp("schedule");
    let d = project(&root);
    asleep(&d);
    write(&d.join("schedules.json"), OWNER_SCHEDULE);

    let out = watch(&root);

    assert!(out.contains(&"schedule s1: sent".to_string()), "{out:?}");
    assert!(
        out.contains(&"p: the lead lead-1 is awake".to_string()),
        "{out:?}"
    );
    let told = inbox(&d);
    assert_eq!(told.len(), 1, "{told:?}");
    let task = fs::read_to_string(d.join("inbox").join(&told[0])).unwrap();
    assert!(
        task.starts_with("squad: owner in #p, thread t-") && task.contains("standup now"),
        "{task}"
    );

    aged(&d.join("inbox").join(&told[0]), 120);
    asleep(&d);
    let again = watch(&root);
    assert!(!again.iter().any(|l| l.contains("s1")), "{again:?}");
    assert!(
        !again.iter().any(|l| l.contains("awake")),
        "no new task: {again:?}"
    );
    assert_eq!(inbox(&d).len(), 1, "sent once");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_due_schedule_goes_to_the_lead_it_mentions() {
    let root = tmp("mention");
    let d = project(&root);
    let q = root.join(STATE_DIR).join("q");
    write(&q.join("SQUAD.md"), "# squad: q\n\nrepos: other\n");
    write(
        &d.join("schedules.json"),
        &OWNER_SCHEDULE.replace("standup now", "@lead-q standup now"),
    );

    let out = watch(&root);

    assert!(out.contains(&"schedule s1: sent".to_string()), "{out:?}");
    assert_eq!(inbox(&d), Vec::<String>::new(), "not the partner");
    assert_eq!(inbox(&q).len(), 1, "{:?}", inbox(&q));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_sleeping_lead_is_woken_by_a_new_inbox_task_and_not_by_an_old_one() {
    let root = tmp("inbox");
    let d = project(&root);
    write(&d.join("inbox/20261203T100000-1.md"), "old task\n");
    aged(&d.join("inbox/20261203T100000-1.md"), 120);
    asleep(&d);

    assert_eq!(gaps::pass(&root, "p"), Vec::<String>::new());
    assert!(d.join("lead.asleep").is_file());

    write(&d.join("inbox/20261203T110000-2.md"), "new task\n");
    assert_eq!(gaps::pass(&root, "p"), vec!["p: the lead lead-1 is awake"]);
    assert!(!d.join("lead.asleep").exists());
    assert_eq!(gaps::pass(&root, "p"), Vec::<String>::new(), "woken once");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_sleeping_lead_is_woken_once_a_worker_finished_and_not_before() {
    let root = tmp("rouse");
    let d = project(&root);
    asleep(&d);
    write(
        &d.join("workers/a.json"),
        "{\"key\": \"a\", \"status\": \"running\"}",
    );
    write(
        &d.join("workers/b.json"),
        "{\"key\": \"b\", \"status\": \"done\"}",
    );
    aged(&d.join("workers/b.json"), 120);

    assert_eq!(gaps::pass(&root, "p"), Vec::<String>::new());
    assert!(
        d.join("lead.asleep").is_file(),
        "no worker finished since the lead slept"
    );

    write(
        &d.join("workers/a.json"),
        "{\"key\": \"a\", \"status\": \"waits_owner\"}",
    );
    assert_eq!(gaps::pass(&root, "p"), vec!["p: the lead lead-1 is awake"]);
    assert!(!d.join("lead.asleep").exists());
    assert_eq!(gaps::pass(&root, "p"), Vec::<String>::new(), "woken once");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_pass_with_no_pass_command_does_the_rework_the_schedule_and_the_wake() {
    let root = tmp("all");
    let d = project(&root);
    a_frozen_card_with_the_owner_s_words(&root, &d);
    asleep(&d);
    write(&d.join("schedules.json"), OWNER_SCHEDULE);
    assert!(squad_core::Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    }
    .config_or_default("p")
    .pass_command
    .is_empty());

    let out = watch(&root);

    assert!(
        out.iter()
            .any(|l| l.starts_with("k: a rework round from its card (resumed session s-1")),
        "{out:?}"
    );
    assert!(out.contains(&"schedule s1: sent".to_string()), "{out:?}");
    assert!(
        out.contains(&"p: the lead lead-1 is awake".to_string()),
        "{out:?}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_pass_command_still_runs_when_set() {
    let root = tmp("pass-command");
    let argv = ["/bin/sh", "-c", "echo {project} > ran", "sh"].map(String::from);
    assert_eq!(
        pass_command(&argv, &root, "p", Duration::from_secs(10)),
        None
    );
    assert_eq!(fs::read_to_string(root.join("ran")).unwrap(), "p\n");
    assert_eq!(pass_command(&[], &root, "p", Duration::from_secs(10)), None);
    let _ = fs::remove_dir_all(&root);
}

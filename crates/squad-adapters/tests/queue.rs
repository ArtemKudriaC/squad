use squad_adapters::FileStore;
use squad_core::config::{parse_machine, Machine};
use squad_core::json::{parse, Value};
use squad_core::queue::{Entry, Forge, Host, Launch, Load, Step};
use squad_core::{Clock, Engine};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

const T0: f64 = 1_764_700_000.0;

struct FakeClock {
    now: Mutex<f64>,
    slept: Mutex<Vec<f64>>,
}

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        *self.now.lock().unwrap()
    }
    fn sleep(&self, secs: f64) {
        self.slept.lock().unwrap().push(secs);
        *self.now.lock().unwrap() += secs;
    }
}

struct FakeLoad(Option<f64>, usize);

impl Load for FakeLoad {
    fn load1(&self) -> Option<f64> {
        self.0
    }
    fn cpus(&self) -> usize {
        self.1
    }
}

#[derive(Default)]
struct FakeForge {
    answers: Mutex<HashMap<String, Vec<Option<String>>>>,
    shipped: HashMap<String, String>,
    reads: Mutex<usize>,
    slots_lock: Option<PathBuf>,
    read_under_lock: Mutex<bool>,
}

impl FakeForge {
    fn says(self, url: &str, answers: &[Option<&str>]) -> Self {
        let a = answers.iter().map(|a| a.map(String::from)).collect();
        self.answers.lock().unwrap().insert(url.into(), a);
        self
    }
}

impl Forge for FakeForge {
    fn mr_state(&self, _repo: &str, url: &str) -> Option<String> {
        *self.reads.lock().unwrap() += 1;
        if let Some(f) = &self.slots_lock {
            let held = fs::File::options()
                .append(true)
                .create(true)
                .open(f)
                .unwrap()
                .try_lock()
                .is_err();
            *self.read_under_lock.lock().unwrap() |= held;
        }
        let mut all = self.answers.lock().unwrap();
        let a = all.get_mut(url)?;
        if a.is_empty() {
            None
        } else {
            a.remove(0)
        }
    }
    fn shipped_mr(&self, task_id: &str) -> Option<String> {
        self.shipped.get(task_id).cloned()
    }
}

#[derive(Default)]
struct FakeLaunch {
    started: Mutex<Vec<String>>,
    fail: Option<String>,
    pause_ms: u64,
}

impl Launch for FakeLaunch {
    fn card(&self, p: &str, key: &str) -> String {
        format!("{p}/cards/{key}.md")
    }

    fn start(
        &self,
        p: &str,
        key: &str,
        _argv: &[String],
        _env: &[(String, String)],
    ) -> Result<u32, String> {
        std::thread::sleep(Duration::from_millis(self.pause_ms));
        if let Some(why) = &self.fail {
            return Err(why.clone());
        }
        self.started.lock().unwrap().push(format!("{p}/{key}"));
        Ok(4242)
    }

    fn alive(&self, _pid: i64) -> bool {
        true
    }

    fn kill(&self, _pid: i64) {}
}

struct World {
    dir: PathBuf,
    load: FakeLoad,
    forge: FakeForge,
    launch: FakeLaunch,
    load_max: Option<f64>,
    machine: Machine,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-queue-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/cards")).unwrap();
        World {
            dir,
            load: FakeLoad(Some(0.5), 4),
            forge: FakeForge::default(),
            launch: FakeLaunch::default(),
            load_max: None,
            machine: Machine::default(),
        }
    }

    fn engine(&self, now: f64) -> Engine<FileStore, FakeClock> {
        Engine {
            store: FileStore::new(&self.dir),
            clock: FakeClock {
                now: Mutex::new(now),
                slept: Mutex::new(Vec::new()),
            },
            yaml: squad_adapters::yaml::node,
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            load: &self.load,
            forge: &self.forge,
            launch: &self.launch,
            load_max: self.load_max,
            machine: &self.machine,
        }
    }

    fn card(&self, p: &str, key: &str, meta: &str) {
        let f = self.dir.join(p).join("cards").join(format!("{key}.md"));
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        let yaml = self.dir.join(p).join("applied/squad.yaml");
        if !yaml.exists() {
            fs::create_dir_all(yaml.parent().unwrap()).unwrap();
            let spec = "spec:\n  worker:\n    command: [worker]\n";
            fs::write(yaml, format!("apiVersion: squad/v1\nkind: Squad\n{spec}")).unwrap();
        }
        let meta = meta.replace("; ", "\n");
        let extra = if meta.is_empty() { meta } else { meta + "\n" };
        fs::write(f, format!("---\ntitle: {key}\nrepo: r\n{extra}---\nbody\n")).unwrap();
    }

    fn worker(&self, p: &str, key: &str, json: &str) {
        let f = self.dir.join(p).join("workers").join(format!("{key}.json"));
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, json).unwrap();
    }

    fn running(&self, p: &str, key: &str, meta: &str) {
        self.card(p, key, meta);
        self.worker(p, key, r#"{"status": "running", "repo": "r", "pid": 1}"#);
    }

    fn file(&self, rel: &str) -> Value {
        parse(&fs::read_to_string(self.dir.join(rel)).unwrap()).unwrap()
    }

    fn status(&self, p: &str, key: &str) -> String {
        let w = self.file(&format!("{p}/workers/{key}.json"));
        w.get("status").and_then(Value::as_str).unwrap().to_string()
    }

    fn started(&self) -> Vec<String> {
        self.launch.started.lock().unwrap().clone()
    }

    fn cap(&self, n: i64) {
        fs::write(
            self.dir.join("p/model.json"),
            format!("{{\"workers\": {n}}}"),
        )
        .unwrap();
    }
}

fn waiting(step: Step) -> Entry {
    match step {
        Step::Waiting(e) => e,
        other => panic!("not waiting: {other:?}"),
    }
}

fn blockers(steps: &[Step]) -> Vec<(String, String)> {
    steps
        .iter()
        .map(|s| match s {
            Step::Waiting(e) => (e.key.clone(), e.kind.clone()),
            Step::Started(k) => (k.clone(), "started".into()),
            Step::Dropped(k, _) => (k.clone(), "dropped".into()),
            Step::Refused(k, _) => (k.clone(), "refused".into()),
            Step::Note(n) => (n.clone(), "note".into()),
        })
        .collect()
}

fn pair(k: &str, v: &str) -> (String, String) {
    (k.into(), v.into())
}

#[test]
fn run_on_a_card_that_cannot_start_writes_one_queue_entry() {
    let w = World::new("one-entry");
    w.cap(1);
    w.running("p", "busy", "");
    w.card("p", "k", "priority: 2");
    let e = waiting(Engine::enqueue(&w.engine(T0), "p", "k", &w.host()).unwrap());
    assert_eq!(
        (e.kind.as_str(), e.text.as_str()),
        ("slots", "1 workers run")
    );
    waiting(w.engine(T0 + 30.0).enqueue("p", "k", &w.host()).unwrap());
    let raw = fs::read_to_string(w.dir.join("p/queue.json")).unwrap();
    assert_eq!(
        raw,
        "[\n {\n  \"project\": \"p\",\n  \"key\": \"k\",\n  \"priority\": 2,\n  \"queued_at\": \"2025-12-02T18:26:40Z\",\n  \"blocker\": {\n   \"kind\": \"slots\",\n   \"text\": \"1 workers run\"\n  }\n }\n]"
    );
    let rec = w.file("p/workers/k.json");
    assert_eq!(rec.get("status"), Some(&Value::str("queued")));
    assert_eq!(rec.get("hold"), Some(&Value::str("slots")));
    assert!(w.started().is_empty());
}

#[test]
fn run_starts_a_card_that_can_start_and_leaves_no_entry() {
    let w = World::new("start-now");
    w.card("p", "k", "");
    assert_eq!(
        w.engine(T0).enqueue("p", "k", &w.host()).unwrap(),
        Step::Started("k".into())
    );
    assert_eq!(w.started(), vec!["p/k"]);
    assert_eq!(w.status("p", "k"), "running");
    assert!(w.engine(T0).queue("p").is_empty());
}

#[test]
fn the_project_cap_holds_until_a_slot_is_free() {
    let w = World::new("slots");
    w.cap(1);
    w.running("p", "busy", "");
    w.card("p", "k", "");
    waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    let e = w.engine(T0 + 60.0);
    assert_eq!(
        blockers(&e.tick("p", &w.host()).unwrap()),
        vec![pair("k", "slots")]
    );
    w.worker("p", "busy", r#"{"status": "done", "repo": "r"}"#);
    assert_eq!(
        blockers(&e.tick("p", &w.host()).unwrap()),
        vec![pair("k", "started")]
    );
    assert_eq!(w.status("p", "k"), "running");
}

#[test]
fn the_machine_cap_counts_every_project() {
    let w = World::new("machine");
    fs::write(w.dir.join("config.json"), r#"{"max_workers": 1}"#).unwrap();
    w.running("other", "busy", "");
    w.card("p", "k", "");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.kind, "machine");
    assert_eq!(e.text, "the machine runs 1 of 1 workers");
    fs::write(w.dir.join("config.json"), r#"{"max_workers": 2}"#).unwrap();
    let steps = w.engine(T0).tick("p", &w.host()).unwrap();
    assert_eq!(blockers(&steps), vec![pair("k", "started")]);
}

#[test]
fn the_load_limit_is_twice_the_cpu_count_unless_set() {
    let mut w = World::new("load");
    w.card("p", "k", "");
    w.load = FakeLoad(Some(8.0), 4);
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.kind, "load");
    assert_eq!(e.text, "the 1-minute load average 8.00 is not below 8");
    w.load = FakeLoad(Some(7.9), 4);
    w.load_max = Some(5.0);
    assert_eq!(
        blockers(&w.engine(T0).tick("p", &w.host()).unwrap()),
        vec![pair("k", "load")]
    );
    w.load_max = None;
    assert_eq!(
        blockers(&w.engine(T0).tick("p", &w.host()).unwrap()),
        vec![pair("k", "started")]
    );
}

#[test]
fn a_running_card_that_shares_a_touches_path_holds_it() {
    let w = World::new("touches");
    w.running("p", "busy", "touches: crates/**, docs/engine.md");
    w.running("other", "far", "touches: crates/core/src/lib.rs");
    fs::write(
        w.dir.join("other/workers/far.json"),
        r#"{"status": "running", "repo": "elsewhere", "pid": 1}"#,
    )
    .unwrap();
    w.card("p", "k", "touches: crates/core/src/lib.rs");
    w.card("p", "free", "touches: tests/a.rs");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.kind, "touches");
    assert_eq!(
        e.text,
        "touches: crates/core/src/lib.rs overlaps crates/** of busy in r"
    );
    assert_eq!(
        w.engine(T0).enqueue("p", "free", &w.host()).unwrap(),
        Step::Started("free".into())
    );
}

#[test]
fn every_after_card_must_merge_first() {
    let w = World::new("after");
    w.card("p", "a", "");
    w.card("p", "b", "");
    w.worker("p", "a", r#"{"status": "done"}"#);
    w.worker("p", "b", r#"{"status": "running", "repo": "r", "pid": 1}"#);
    w.card("p", "k", "after: a, b");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.kind, "after");
    assert_eq!(e.text, "after b, which has not merged (running)");
    w.worker("p", "b", r#"{"status": "done"}"#);
    assert_eq!(
        blockers(&w.engine(T0).tick("p", &w.host()).unwrap()),
        vec![pair("k", "started")]
    );
}

#[test]
fn the_blocker_is_updated_every_tick() {
    let mut w = World::new("update");
    w.cap(1);
    w.running("p", "busy", "");
    w.card("p", "k", "");
    assert_eq!(
        waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap()).kind,
        "slots"
    );
    w.worker("p", "busy", r#"{"status": "done"}"#);
    w.load = FakeLoad(Some(100.0), 1);
    w.engine(T0).tick("p", &w.host()).unwrap();
    assert_eq!(w.engine(T0).queue("p")[0].kind, "load");
    assert_eq!(
        w.file("p/workers/k.json").get("hold"),
        Some(&Value::str("load"))
    );
}

#[test]
fn higher_priority_first_then_older() {
    let w = World::new("order");
    w.cap(1);
    w.running("p", "busy", "");
    w.card("p", "old", "");
    w.card("p", "new", "");
    w.card("p", "top", "priority: 5");
    w.engine(T0).enqueue("p", "old", &w.host()).unwrap();
    w.engine(T0 + 1.0).enqueue("p", "new", &w.host()).unwrap();
    w.engine(T0 + 2.0).enqueue("p", "top", &w.host()).unwrap();
    w.worker("p", "busy", r#"{"status": "done"}"#);
    let steps = w.engine(T0 + 3.0).tick("p", &w.host()).unwrap();
    assert_eq!(
        blockers(&steps),
        vec![
            pair("top", "started"),
            pair("old", "slots"),
            pair("new", "slots")
        ]
    );
    w.worker("p", "top", r#"{"status": "done"}"#);
    let steps = w.engine(T0 + 4.0).tick("p", &w.host()).unwrap();
    assert_eq!(
        blockers(&steps),
        vec![pair("old", "started"), pair("new", "slots")]
    );
}

#[test]
fn a_card_blocked_on_touches_or_after_never_blocks_the_cards_behind_it() {
    let mut w = World::new("skip");
    w.running("p", "busy", "touches: src/**");
    w.card("p", "a", "");
    w.card("p", "first", "priority: 9; after: a");
    w.card("p", "second", "priority: 8; touches: src/x.rs");
    w.card("p", "third", "");
    w.load = FakeLoad(Some(100.0), 1);
    for k in ["first", "second", "third"] {
        w.engine(T0).enqueue("p", k, &w.host()).unwrap();
    }
    w.load = FakeLoad(Some(0.1), 1);
    let steps = w.engine(T0).tick("p", &w.host()).unwrap();
    assert_eq!(
        blockers(&steps),
        vec![
            pair("first", "after"),
            pair("second", "touches"),
            pair("third", "started")
        ]
    );
}

#[test]
fn one_tick_starts_no_more_cards_than_free_slots() {
    let mut w = World::new("free-slots");
    w.cap(3);
    w.running("p", "busy", "");
    w.load = FakeLoad(Some(100.0), 1);
    for k in ["a", "b", "c", "d"] {
        w.card("p", k, "");
        w.engine(T0).enqueue("p", k, &w.host()).unwrap();
    }
    w.load = FakeLoad(Some(0.1), 1);
    let steps = w.engine(T0).tick("p", &w.host()).unwrap();
    assert_eq!(
        blockers(&steps),
        vec![
            pair("a", "started"),
            pair("b", "started"),
            pair("c", "slots"),
            pair("d", "slots")
        ]
    );
}

#[test]
fn two_ticks_at_once_never_pass_a_cap() {
    let mut w = World::new("two-ticks");
    w.cap(2);
    w.load = FakeLoad(Some(100.0), 1);
    let keys = ["a", "b", "c", "d", "e"];
    for k in keys {
        w.card("p", k, "");
        w.engine(T0).enqueue("p", k, &w.host()).unwrap();
    }
    w.load = FakeLoad(Some(0.1), 1);
    w.launch.pause_ms = 50;
    let w = &w;
    std::thread::scope(|s| {
        for _ in 0..2 {
            s.spawn(move || w.engine(T0).tick("p", &w.host()).unwrap());
        }
    });
    assert_eq!(w.started().len(), 2);
    let running = keys
        .iter()
        .filter(|k| w.status("p", k) == "running")
        .count();
    assert_eq!(running, 2);
    assert_eq!(w.engine(T0).queue("p").len(), 3);
}

#[test]
fn a_cancelled_or_needs_owner_after_card_is_a_dead_end_at_once() {
    for (status, name) in [
        ("cancelled", "dead-cancelled"),
        ("needs_owner", "dead-owner"),
    ] {
        let w = World::new(name);
        w.card("p", "a", "");
        w.worker("p", "a", &format!(r#"{{"status": "{status}"}}"#));
        w.card("p", "k", "after: a");
        let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
        assert_eq!(e.kind, "waits_owner");
        assert_eq!(e.text, format!("after a is {status}"));
        w.engine(T0 + 60.0).tick("p", &w.host()).unwrap();
        w.engine(T0 + 120.0).tick("p", &w.host()).unwrap();
        let events = fs::read_to_string(w.dir.join("p/cards/k.events.jsonl")).unwrap();
        assert_eq!(
            events,
            format!(
                "{{\"n\": 1, \"ts\": \"2025-12-02T18:26:40Z\", \"thread\": \"k\", \"actor\": \"squad\", \
                 \"type\": \"state\", \"text\": \"after a is {status}\", \"status\": \"waits_owner\"}}\n"
            )
        );
        assert_eq!(w.engine(T0).queue("p")[0].kind, "waits_owner");
        assert!(w.started().is_empty());
    }
}

#[test]
fn a_dead_end_is_in_the_digest_and_so_is_a_card_waiting_over_two_hours() {
    let mut w = World::new("digest");
    w.card("p", "a", "");
    w.worker("p", "a", r#"{"status": "cancelled"}"#);
    w.card("p", "dead", "after: a");
    w.card("p", "slow", "");
    w.card("p", "fresh", "");
    w.load = FakeLoad(Some(100.0), 1);
    w.engine(T0).enqueue("p", "dead", &w.host()).unwrap();
    w.engine(T0).enqueue("p", "slow", &w.host()).unwrap();
    w.engine(T0 + 7000.0)
        .enqueue("p", "fresh", &w.host())
        .unwrap();
    let keys: Vec<String> = w
        .engine(T0 + 7201.0)
        .digest("p")
        .into_iter()
        .map(|e| e.key)
        .collect();
    assert_eq!(keys, vec!["dead", "slow"]);
}

#[test]
fn a_merged_merge_request_counts_as_done_whatever_the_record_says() {
    let mut w = World::new("merged");
    w.card("p", "a", "");
    w.card("p", "b", "");
    w.card("p", "c", "");
    w.worker(
        "p",
        "a",
        r#"{"status": "failed", "repo": "r", "mr_url": "u/a"}"#,
    );
    w.worker(
        "p",
        "b",
        r#"{"status": "failed", "repo": "r", "task_id": "t-b"}"#,
    );
    w.worker(
        "p",
        "c",
        r#"{"status": "waits_owner", "repo": "r", "mr_url": "u/c"}"#,
    );
    w.forge = FakeForge {
        shipped: HashMap::from([("t-b".to_string(), "u/b".to_string())]),
        ..FakeForge::default()
    }
    .says("u/a", &[Some("merged")])
    .says("u/b", &[Some("merged")])
    .says("u/c", &[None, Some("merged")]);
    w.card("p", "k", "after: a b c");
    assert_eq!(
        w.engine(T0).enqueue("p", "k", &w.host()).unwrap(),
        Step::Started("k".into())
    );
}

#[test]
fn a_forge_that_cannot_be_read_is_asked_again_before_the_card_counts_unmerged() {
    let mut w = World::new("forge-down");
    w.card("p", "a", "");
    w.worker(
        "p",
        "a",
        r#"{"status": "waits_owner", "repo": "r", "mr_url": "u/a"}"#,
    );
    w.forge = FakeForge::default().says("u/a", &[None, None, None, Some("merged")]);
    w.card("p", "k", "after: a");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.text, "after a, which has not merged (waits_owner)");
    assert_eq!(*w.forge.reads.lock().unwrap(), 3);
}

#[test]
fn an_owner_cancel_or_block_removes_the_card_from_the_queue() {
    let mut w = World::new("owner");
    w.card("p", "x", "");
    w.card("p", "y", "");
    w.load = FakeLoad(Some(100.0), 1);
    w.engine(T0).enqueue("p", "x", &w.host()).unwrap();
    w.engine(T0).enqueue("p", "y", &w.host()).unwrap();
    let rec = w.file("p/workers/x.json");
    let Value::Obj(mut m) = rec else { panic!() };
    m.retain(|(k, _)| k != "status");
    m.push(("status".into(), Value::str("cancelled")));
    w.worker("p", "x", &squad_core::json::dumps(&Value::Obj(m), Some(1)));
    fs::write(
        w.dir.join("p/cards/y.events.jsonl"),
        "{\"n\": 1, \"ts\": \"2025-12-02T18:30:00Z\", \"thread\": \"y\", \"actor\": \"owner\", \"type\": \"outcome\", \"text\": \"wait\", \"outcome\": \"block\"}\n",
    )
    .unwrap();
    let steps = w.engine(T0 + 600.0).tick("p", &w.host()).unwrap();
    assert_eq!(
        steps,
        vec![
            Step::Dropped("x".into(), "it is cancelled".into()),
            Step::Dropped("y".into(), "the owner blocked it".into())
        ]
    );
    assert!(w.engine(T0).queue("p").is_empty());
    w.load = FakeLoad(Some(0.1), 1);
    assert_eq!(
        w.engine(T0 + 900.0).enqueue("p", "y", &w.host()).unwrap(),
        Step::Started("y".into())
    );
}

#[test]
fn the_owner_runs_a_card_that_went_to_them_again() {
    let w = World::new("owner-run");
    w.card("p", "k", "");
    w.worker(
        "p",
        "k",
        r#"{"status": "needs_owner", "attempt": 2, "dispatch": "abc"}"#,
    );
    assert_eq!(
        w.engine(T0).enqueue("p", "k", &w.host()).unwrap(),
        Step::Started("k".into())
    );
    let rec = w.file("p/workers/k.json");
    assert_eq!(rec.get("attempt").and_then(Value::as_f64), Some(3.0));
    assert_eq!(rec.get("retry_of"), Some(&Value::str("abc")));
    assert_eq!(rec.get("prior_status"), Some(&Value::str("needs_owner")));
}

#[test]
fn a_worker_that_does_not_start_keeps_its_entry_and_frees_the_slot() {
    let mut w = World::new("no-start");
    w.launch.fail = Some("no command".into());
    w.card("p", "k", "");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.kind, "start");
    assert_eq!(e.text, "the worker did not start: no command");
    assert_eq!(w.status("p", "k"), "queued");
}

#[test]
fn run_refuses_what_the_recording_refuses() {
    let w = World::new("refuse");
    w.card("p", "self", "after: self");
    w.card("p", "fin", "");
    w.worker("p", "fin", r#"{"status": "done"}"#);
    let e = w.engine(T0);
    let refused = |k: &str| match e.enqueue("p", k, &w.host()).unwrap() {
        Step::Refused(_, why) => why,
        other => panic!("{other:?}"),
    };
    assert_eq!(refused("self"), "its after: names the card itself");
    assert_eq!(
        refused("fin"),
        "it is done, a final state; a new card asks for more work"
    );
    assert_eq!(refused("none"), "no p/cards/none.md");
    assert!(e.queue("p").is_empty());
}

#[test]
fn the_loop_ticks_every_interval_and_an_empty_queue_is_a_no_op() {
    let w = World::new("loop");
    let e = w.engine(T0);
    let mut rounds = Vec::new();
    e.tick_loop("p", &w.host(), 90.0, Some(3), &mut |r| {
        rounds.push(r.unwrap())
    });
    assert_eq!(rounds, vec![Vec::<Step>::new(); 3]);
    assert_eq!(*e.clock.slept.lock().unwrap(), vec![90.0, 90.0]);
    let names: Vec<_> = fs::read_dir(w.dir.join("p"))
        .unwrap()
        .map(|d| d.unwrap().file_name())
        .collect();
    assert_eq!(names, vec!["cards"]);
    assert!(!Path::new(&w.dir.join("slots.lock")).exists());
}

fn forge_script(dir: &Path, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let f = dir.join("forge");
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f.to_string_lossy().into_owned()
}

#[test]
fn a_forge_command_that_hangs_is_killed_at_its_timeout() {
    let w = World::new("forge-hang");
    let forge = squad_adapters::AdapterForge {
        root: w.dir.clone(),
        command: Some(forge_script(&w.dir, "sleep 30")),
        timeout: Duration::from_millis(300),
    };
    let t = std::time::Instant::now();
    assert_eq!(forge.mr_state("r", "u"), None);
    assert!(t.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_forge_command_runs_only_for_a_repo_name() {
    let w = World::new("forge-repo");
    let asked = w.dir.join("asked");
    let forge = squad_adapters::AdapterForge {
        root: w.dir.clone(),
        command: Some(forge_script(
            &w.dir,
            &format!(
                "touch {}; echo '{{\"state\": \"merged\"}}'",
                asked.display()
            ),
        )),
        timeout: Duration::from_secs(5),
    };
    assert_eq!(forge.mr_state("../x", "u"), None);
    assert_eq!(forge.mr_state("", "u"), None);
    assert!(!asked.exists());
    assert_eq!(forge.mr_state("r", "u").as_deref(), Some("merged"));
}

#[test]
fn the_forge_is_read_before_the_locks_are_taken() {
    let mut w = World::new("forge-unlocked");
    w.card("p", "a", "");
    w.worker(
        "p",
        "a",
        r#"{"status": "failed", "repo": "r", "mr_url": "u/a"}"#,
    );
    w.forge = FakeForge {
        slots_lock: Some(w.dir.join("slots.lock")),
        ..FakeForge::default()
    }
    .says("u/a", &[Some("open"), Some("merged")]);
    w.card("p", "k", "after: a");
    assert_eq!(
        waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap()).kind,
        "after"
    );
    let steps = w.engine(T0).tick("p", &w.host()).unwrap();
    assert_eq!(blockers(&steps), vec![pair("k", "started")]);
    assert_eq!(*w.forge.reads.lock().unwrap(), 2);
    assert!(!*w.forge.read_under_lock.lock().unwrap());
}

#[test]
fn a_dead_end_starts_once_its_after_card_is_done() {
    let w = World::new("dead-recovers");
    w.card("p", "a", "");
    w.worker("p", "a", r#"{"status": "needs_owner"}"#);
    w.card("p", "k", "after: a");
    assert_eq!(
        waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap()).kind,
        "waits_owner"
    );
    w.worker("p", "a", r#"{"status": "done"}"#);
    let steps = w.engine(T0).tick("p", &w.host()).unwrap();
    assert_eq!(blockers(&steps), vec![pair("k", "started")]);
}

#[test]
fn a_workers_dir_that_cannot_be_read_fails_the_tick_and_starts_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let mut w = World::new("unreadable");
    w.running("other", "busy", "");
    w.card("p", "k", "");
    w.load = FakeLoad(Some(100.0), 1);
    w.engine(T0).enqueue("p", "k", &w.host()).unwrap();
    w.load = FakeLoad(Some(0.1), 1);
    let dir = w.dir.join("other/workers");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let r = w.engine(T0).tick("p", &w.host());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(r.is_err());
    assert!(w.started().is_empty());
}

fn squad_yaml(w: &World, p: &str, max: u32) {
    fs::create_dir_all(w.dir.join(p).join("applied")).unwrap();
    fs::write(
        w.dir.join(p).join("applied/squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nspec:\n  workers:\n    max: {max}\n  worker:\n    command: [worker]\n"),
    )
    .unwrap();
}

fn machine_yaml(spec: &str) -> Machine {
    parse_machine(&format!(
        "apiVersion: squad/v1\nkind: Machine\nspec:\n{spec}"
    ))
    .unwrap()
}

#[test]
fn the_project_cap_comes_from_squad_yaml_over_model_json() {
    let w = World::new("cap-yaml");
    w.cap(5);
    squad_yaml(&w, "p", 1);
    w.running("p", "busy", "");
    w.card("p", "k", "");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(
        (e.kind.as_str(), e.text.as_str()),
        ("slots", "1 workers run")
    );
}

#[test]
fn the_machine_cap_from_machine_yaml_wins_over_the_sum_of_project_caps() {
    let mut w = World::new("machine-yaml");
    fs::write(w.dir.join("config.json"), r#"{"max_workers": 20}"#).unwrap();
    w.machine = machine_yaml("  workers:\n    max: 4\n");
    for p in ["p", "q"] {
        squad_yaml(&w, p, 3);
        for k in ["a", "b", "c"] {
            w.card(p, k, "");
            waiting_or_started(w.engine(T0).enqueue(p, k, &w.host()).unwrap());
        }
    }
    assert_eq!(w.started(), vec!["p/a", "p/b", "p/c", "q/a"]);
    let steps = w.engine(T0 + 60.0).tick("q", &w.host()).unwrap();
    assert_eq!(
        blockers(&steps),
        vec![pair("b", "machine"), pair("c", "machine")]
    );
    let e = waiting(w.engine(T0 + 60.0).enqueue("q", "b", &w.host()).unwrap());
    assert_eq!(e.text, "the machine runs 4 of 4 workers");
}

fn waiting_or_started(step: Step) {
    assert!(
        matches!(step, Step::Waiting(_) | Step::Started(_)),
        "{step:?}"
    );
}

#[test]
fn the_load_limit_comes_from_machine_yaml_and_env_wins() {
    let mut w = World::new("load-yaml");
    w.card("p", "k", "");
    w.load = FakeLoad(Some(5.5), 4);
    w.machine = machine_yaml("  load:\n    max: 5.5\n");
    let e = waiting(w.engine(T0).enqueue("p", "k", &w.host()).unwrap());
    assert_eq!(e.text, "the 1-minute load average 5.50 is not below 5.5");
    w.load_max = Some(6.0);
    assert_eq!(
        blockers(&w.engine(T0).tick("p", &w.host()).unwrap()),
        vec![pair("k", "started")]
    );
}

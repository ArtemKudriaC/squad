use squad_adapters::FileStore;
use squad_core::cmds::{Exit, Ops};
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
use squad_core::queue::{Forge, Host, Launch, Load, Step};
use squad_core::{Clock, Engine};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

const T0: f64 = 1_764_700_000.0;
const ENDED_AT: &str = "2025-12-02T18:28:20Z";

struct At(f64);

impl Clock for At {
    fn now(&self) -> f64 {
        self.0
    }
}

struct Idle;

impl Load for Idle {
    fn load1(&self) -> Option<f64> {
        Some(0.1)
    }
    fn cpus(&self) -> usize {
        4
    }
}

struct NoForge;

impl Forge for NoForge {
    fn mr_state(&self, _repo: &str, _url: &str) -> Option<String> {
        None
    }
    fn shipped_mr(&self, _task_id: &str) -> Option<String> {
        None
    }
}

#[derive(Default)]
struct FakeLaunch {
    started: Mutex<Vec<String>>,
    killed: Mutex<Vec<i64>>,
    on_kill: Option<(PathBuf, String)>,
}

impl Launch for FakeLaunch {
    fn card(&self, p: &str, key: &str) -> String {
        format!("{p}/cards/{key}.md")
    }
    fn start(
        &self,
        _: &str,
        key: &str,
        _: &[String],
        _: &[(String, String)],
    ) -> Result<u32, String> {
        self.started.lock().unwrap().push(key.into());
        Ok(4242)
    }
    fn alive(&self, pid: i64) -> bool {
        pid != 999999
    }
    fn kill(&self, pid: i64) {
        self.killed.lock().unwrap().push(pid);
        if let Some((record, json)) = &self.on_kill {
            fs::write(record, json).unwrap();
        }
    }
}

struct As(String);

impl Ops for As {
    fn actor(&self) -> String {
        self.0.clone()
    }
    fn agent(&self) -> bool {
        false
    }
    fn pid(&self) -> u32 {
        1
    }
    fn alive(&self, pid: i64) -> bool {
        pid != 999999
    }
    fn main_red(&self, _repo: &str) -> Option<Value> {
        None
    }
    fn drift(&self, _: &str, _: &str, _: &[(String, String)]) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn transcript(&self, _session: &str) -> bool {
        false
    }
    fn watcher(&self, _p: &str) -> Option<u32> {
        None
    }
    fn listening(&self, _p: &str) -> bool {
        true
    }
    fn root_file(&self, _rel: &str) -> Option<(Vec<u8>, f64)> {
        None
    }
    fn root_append(&self, _rel: &str, _row: &Value) -> io::Result<()> {
        Ok(())
    }
    fn main_health(&self, _p: &str, _repos: &[String]) {}
    fn progress(&self, _w: &Value) -> u64 {
        0
    }
    fn ask(&self, _: &str, _: &str, _: &Value, _: &str) -> String {
        String::new()
    }
    fn ship_held(&self, _p: &str, _runner: &str) -> Vec<String> {
        vec![]
    }
    fn stop_session(&self, _session: &str) -> Result<(), String> {
        Ok(())
    }
    fn shown(&self, state_path: &str) -> String {
        state_path.into()
    }
    fn not_listening(&self, _p: &str) -> String {
        String::new()
    }
}

struct World {
    dir: PathBuf,
    launch: FakeLaunch,
    machine: Machine,
}

impl World {
    fn new(name: &str) -> World {
        let dir =
            std::env::temp_dir().join(format!("squad-end-complete-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/cards")).unwrap();
        fs::create_dir_all(dir.join("p/workers")).unwrap();
        fs::create_dir_all(dir.join("p/applied")).unwrap();
        fs::write(
            dir.join("p/applied/squad.yaml"),
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [worker]\n",
        )
        .unwrap();
        World {
            dir,
            launch: FakeLaunch::default(),
            machine: Machine::default(),
        }
    }

    fn engine(&self, now: f64) -> Engine<FileStore, At> {
        Engine {
            store: FileStore::new(&self.dir),
            clock: At(now),
            yaml: squad_adapters::yaml::node,
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            load: &Idle,
            forge: &NoForge,
            launch: &self.launch,
            load_max: None,
            machine: &self.machine,
        }
    }

    fn card(&self, key: &str, meta: &str) {
        fs::write(
            self.dir.join(format!("p/cards/{key}.md")),
            format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
        )
        .unwrap();
    }

    fn worker(&self, key: &str, json: &str) {
        fs::write(self.dir.join(format!("p/workers/{key}.json")), json).unwrap();
    }

    fn raw(&self, key: &str) -> String {
        fs::read_to_string(self.dir.join(format!("p/workers/{key}.json"))).unwrap()
    }

    fn record(&self, key: &str) -> Value {
        parse(&self.raw(key)).unwrap()
    }

    fn events(&self, key: &str) -> Vec<Value> {
        fs::read_to_string(self.dir.join(format!("p/cards/{key}.events.jsonl")))
            .unwrap_or_default()
            .lines()
            .map(|l| parse(l).unwrap())
            .collect()
    }

    fn end(&self, actor: &str, key: &str, what: &str) -> Result<Value, Exit> {
        self.engine(T0 + 100.0)
            .end("p", key, what, "", &self.host(), &As(actor.into()))
    }

    fn started(&self) -> Vec<String> {
        self.launch.started.lock().unwrap().clone()
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn ended(status: &str) -> String {
    format!(
        r#"{{"key": "a", "status": "{status}", "hold": "owner", "reason": "no run dir carries this card's queue-card line", "dispatch": "d1", "attempt": 1, "failures": 2}}"#
    )
}

fn complete_closes_a_and_the_card_after_it_starts(test: &str, actor: &str, status: &str) {
    let w = World::new(&format!("{test}-{actor}-{status}"));
    w.card("a", "");
    w.worker("a", &ended(status));
    w.card("k", "after: a\n");
    match w.engine(T0).enqueue("p", "k", &w.host()).unwrap() {
        Step::Waiting(e) => assert_eq!(e.text, format!("after a, which has not merged ({status})")),
        other => panic!("{actor} {status}: k did not wait: {other:?}"),
    }

    let out = w.end(actor, "a", "complete").unwrap();
    assert_eq!(s(&out, "outcome"), "complete");

    let r = w.record("a");
    assert_eq!(s(&r, "status"), "done", "{actor} {status}");
    assert_eq!(r.get("hold"), Some(&Value::Null), "{actor} {status}: hold");
    assert_eq!(
        s(&r, "prior_reason"),
        "no run dir carries this card's queue-card line",
        "{actor} {status}"
    );
    assert_eq!(s(&r, "finished"), ENDED_AT, "{actor} {status}");
    let last = w.events("a").pop().expect("an outcome event");
    assert_eq!(s(&last, "type"), "outcome");
    assert_eq!(s(&last, "outcome"), "complete");
    assert_eq!(s(&last, "actor"), actor);

    let steps = w.engine(T0 + 200.0).tick("p", &w.host()).unwrap();
    assert!(
        steps.contains(&Step::Started("k".into())),
        "{actor} {status}: {steps:?}"
    );
    assert_eq!(w.started(), vec!["k"], "{actor} {status}");
}

#[test]
fn the_owner_closes_a_failed_card_and_the_card_after_it_starts() {
    complete_closes_a_and_the_card_after_it_starts("one", "owner", "failed");
}

#[test]
fn the_lead_and_the_owner_close_stopped_interrupted_waits_owner_and_stalled_cards() {
    for actor in ["owner", "lead-p"] {
        for status in ["failed", "stopped", "interrupted", "waits_owner", "stalled"] {
            complete_closes_a_and_the_card_after_it_starts("all", actor, status);
        }
    }
}

#[test]
fn on_a_running_card_the_owners_complete_stops_the_attempt_and_sets_done() {
    let w = World::new("running");
    w.card("a", "");
    w.worker(
        "a",
        r#"{"key": "a", "status": "running", "pid": 777, "dispatch": "d1", "attempt": 1}"#,
    );
    fs::create_dir_all(w.dir.join("p/locks")).unwrap();
    fs::write(w.dir.join("p/locks/a"), r#"{"dispatch": "d1"}"#).unwrap();
    let out = w.end("owner", "a", "complete").unwrap();
    assert!(
        s(&out, "message").contains("its worker was stopped"),
        "{out:?}"
    );
    assert_eq!(*w.launch.killed.lock().unwrap(), vec![777]);
    assert!(!w.dir.join("p/locks/a").exists(), "the lease lock stays");
    let r = w.record("a");
    assert_eq!(s(&r, "status"), "done");
    assert_eq!(s(&r, "finished"), ENDED_AT);
}

#[test]
fn a_workers_own_complete_changes_nothing_but_the_event() {
    for status in ["running", "failed"] {
        let w = World::new(&format!("worker-{status}"));
        w.card("a", "");
        w.worker("a", &ended(status));
        let before = w.raw("a");
        let out = w.end("worker-a", "a", "complete").unwrap();
        assert!(
            s(&out, "message").contains("end your session now"),
            "{out:?}"
        );
        assert_eq!(w.raw("a"), before, "{status}: the record changed");
        assert_eq!(s(&w.events("a")[0], "outcome"), "complete");
    }
}

#[test]
fn complete_on_a_done_or_cancelled_card_is_refused() {
    for status in ["done", "cancelled"] {
        let w = World::new(&format!("final-{status}"));
        w.card("a", "");
        w.worker("a", &format!(r#"{{"key": "a", "status": "{status}"}}"#));
        let before = w.raw("a");
        let err = w.end("owner", "a", "complete").unwrap_err();
        assert_eq!(err.0, format!("squad: card a is {status} already"));
        assert_eq!(w.raw("a"), before);
        assert!(w.events("a").is_empty(), "{status}: an event was written");
    }
}

#[test]
fn complete_on_a_card_with_an_open_merge_request_is_refused_like_cancel() {
    let w = World::new("mr");
    w.card("a", "");
    w.worker(
        "a",
        r#"{"key": "a", "status": "waits_owner", "repo": "r", "mr_url": "https://forge/r/-/merge_requests/12"}"#,
    );
    let before = w.raw("a");
    let err = w.end("owner", "a", "complete").unwrap_err();
    assert!(
        err.0.starts_with(
            "squad: a's merge request https://forge/r/-/merge_requests/12 waits on the owner"
        ),
        "{}",
        err.0
    );
    assert_eq!(w.raw("a"), before);
    assert!(w.events("a").is_empty());
}

#[test]
fn a_running_card_that_moved_on_during_the_stop_is_not_completed() {
    let mut w = World::new("raced");
    w.card("a", "");
    w.worker(
        "a",
        r#"{"key": "a", "status": "running", "pid": 777, "dispatch": "d1", "attempt": 1}"#,
    );
    let next = r#"{"key": "a", "status": "running", "pid": 888, "dispatch": "d2", "attempt": 2}"#;
    w.launch.on_kill = Some((w.dir.join("p/workers/a.json"), next.into()));
    let out = w.end("owner", "a", "complete").unwrap();
    assert!(!s(&out, "message").contains("is done"), "{out:?}");
    assert_eq!(w.raw("a"), next, "the new attempt's record was overwritten");
}

#[test]
fn end_block_refuses_whitespace_only_reason_and_reaps_stale_coordinator_lock() {
    let w = World::new("block-ws-coord");
    w.card("a", "");
    w.worker("a", r#"{"key": "a", "status": "running"}"#);
    let e = w.engine(T0);
    let ops = As("owner".into());
    let err = e
        .end("p", "a", "block", "   \t\n ", &w.host(), &ops)
        .unwrap_err();
    assert_eq!(err.0, "squad: block needs its reason");

    fs::write(
        w.dir.join("coordinator.lock"),
        r#"{"pid": 999999, "project": "p"}"#,
    )
    .unwrap();
    assert!(e.reap_stale_coordinator_lock(&ops).unwrap());
    assert!(!w.dir.join("coordinator.lock").exists());

    fs::write(
        w.dir.join("coordinator.lock"),
        r#"{"pid": 42, "project": "p"}"#,
    )
    .unwrap();
    assert!(!e.reap_stale_coordinator_lock(&ops).unwrap());
    assert!(w.dir.join("coordinator.lock").exists());
}

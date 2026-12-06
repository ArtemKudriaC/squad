//! A worker process that dies before its result goes back to the queue once; a second loss fails it.
use squad_core::config::{ConfigError, Machine, Node};
use squad_core::json::{parse, Value};
use squad_core::queue::{Forge, Host, Launch, Load, Step};
use squad_core::{Clock, Engine, Store};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;

use squad_core::result::{DIED, LOST};
const RUN: &str = "2026-12-01-app-1";

#[derive(Default)]
struct Mem(RefCell<BTreeMap<String, Vec<u8>>>);

impl Store for Mem {
    type Lock = ();
    fn lock(&self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let files = self.0.borrow();
        files
            .get(path)
            .cloned()
            .ok_or(io::ErrorKind::NotFound.into())
    }
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.borrow_mut().insert(path.into(), bytes.to_vec());
        Ok(())
    }
    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.borrow_mut().remove(path))
    }
    fn is_dir(&self, _: &str) -> bool {
        false
    }
    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let pre = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut out: Vec<String> = (self.0.borrow().keys())
            .filter_map(|k| k.strip_prefix(&pre))
            .map(|k| k.split('/').next().unwrap_or(k).to_string())
            .collect();
        out.dedup();
        Ok(out)
    }
}

struct At;

impl Clock for At {
    fn now(&self) -> f64 {
        1_764_590_400.0
    }
}

struct Runs(Option<&'static str>);

impl Forge for Runs {
    fn mr_state(&self, _: &str, _: &str) -> Option<String> {
        None
    }
    fn shipped_mr(&self, _: &str) -> Option<String> {
        None
    }
    fn run_file(&self, task: &str, file: &str) -> Value {
        match (task, file, self.0) {
            (RUN, "verdict.json", Some(v)) => parse(v).unwrap(),
            _ => Value::Obj(Vec::new()),
        }
    }
}

#[derive(Default)]
struct Dead(RefCell<Vec<Vec<String>>>);

impl Launch for Dead {
    fn card(&self, p: &str, key: &str) -> String {
        format!("{p}/cards/{key}.md")
    }
    fn start(
        &self,
        _: &str,
        _: &str,
        argv: &[String],
        _: &[(String, String)],
    ) -> Result<u32, String> {
        self.0.borrow_mut().push(argv.to_vec());
        Ok(5000)
    }
    fn alive(&self, _: i64) -> bool {
        false
    }
    fn kill(&self, _: i64) {}
}

struct Idle;

impl Load for Idle {
    fn load1(&self) -> Option<f64> {
        None
    }
    fn cpus(&self) -> usize {
        8
    }
}

fn s(v: &str) -> Node {
    Node::Scalar(v.into())
}

fn squad_yaml(_: &str) -> Result<Node, ConfigError> {
    let worker = Node::Map(vec![(
        7,
        "command".into(),
        Node::List(vec![(7, s("work"))]),
    )]);
    Ok(Node::Map(vec![
        (1, "apiVersion".into(), s("squad/v1")),
        (2, "kind".into(), s("Squad")),
        (
            3,
            "metadata".into(),
            Node::Map(vec![(4, "name".into(), s("app"))]),
        ),
        (
            5,
            "spec".into(),
            Node::Map(vec![(6, "worker".into(), worker)]),
        ),
    ]))
}

fn app(restarts: Option<&str>) -> Engine<Mem, At> {
    let e = Engine {
        store: Mem::default(),
        clock: At,
        yaml: squad_yaml,
    };
    let files = [
        ("app/applied/squad.yaml", "spec: from squad_yaml\n"),
        (
            "app/cards/card.md",
            include_str!("fixtures/lost-worker/card.md"),
        ),
        (
            "app/workers/card.json",
            include_str!("fixtures/lost-worker/running.json"),
        ),
    ];
    for (path, text) in files {
        e.store.write(path, text.as_bytes()).unwrap();
    }
    if let Some(r) = restarts {
        e.store.write("app/restarts.json", r.as_bytes()).unwrap();
    }
    e
}

fn record(e: &Engine<Mem, At>) -> Value {
    parse(&String::from_utf8(e.store.read("app/workers/card.json").unwrap()).unwrap()).unwrap()
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn file(e: &Engine<Mem, At>, path: &str) -> String {
    String::from_utf8(e.store.read(path).unwrap_or_default()).unwrap()
}

#[test]
fn a_lost_worker_goes_back_to_the_queue_once_and_resumes_its_session() {
    let (forge, launch, machine) = (Runs(None), Dead::default(), Machine::default());
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let e = app(None);
    assert_eq!(
        LOST,
        "the worker process ended without writing its result; back in the queue"
    );

    let steps = e.reap("app", &host).unwrap();
    assert_eq!(steps, [Step::Note("card: died, back in the queue".into())]);
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "queued");
    assert_eq!(field(&rec, "reason"), LOST);
    assert_eq!(field(&rec, "prior_status"), "interrupted");
    assert_eq!(
        rec.get("failures"),
        Some(&Value::int(1)),
        "failures unchanged"
    );
    let q = e.queue("app");
    assert_eq!(
        (q.len(), q[0].key.as_str(), q[0].kind.as_str()),
        (1, "card", "lost")
    );
    assert_eq!(q[0].text, LOST);

    let steps = e.tick("app", &host).unwrap();
    assert_eq!(steps, [Step::Started("card".into())]);
    assert_eq!(launch.0.borrow()[0], ["work", "--resume", "sess-1"]);
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "running");
    assert_eq!(field(&rec, "session"), "sess-1");
    assert_eq!(rec.get("attempt"), Some(&Value::int(2)));
    assert_eq!(
        file(&e, "app/restarts.json"),
        format!("{{\n \"card\": 1,\n \"_why\": {{\n  \"card\": [\n   \"{LOST}\"\n  ]\n }}\n}}")
    );

    let steps = e.reap("app", &host).unwrap();
    assert_eq!(steps, [Step::Note("card: died".into())]);
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "failed");
    assert_eq!(field(&rec, "reason"), DIED);
    assert_eq!(rec.get("failures"), Some(&Value::int(2)));
}

#[test]
fn a_lost_worker_whose_run_has_a_verdict_ends_as_today() {
    let (forge, launch, machine) = (
        Runs(Some(include_str!("fixtures/lost-worker/verdict.json"))),
        Dead::default(),
        Machine::default(),
    );
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let e = app(None);
    assert_eq!(
        e.reap("app", &host).unwrap(),
        [Step::Note("card: died".into())]
    );
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "unmet");
    assert_eq!(
        rec.get("failures"),
        Some(&Value::int(1)),
        "unmet counts no failure, as today"
    );
    assert!(e.queue("app").is_empty());
}

#[test]
fn restart_max_still_bounds_the_requeue() {
    let (forge, launch, machine) = (Runs(None), Dead::default(), Machine::default());
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let e = app(Some(r#"{"card": 3, "_why": {"card": ["a", "b", "c"]}}"#));
    assert_eq!(
        e.reap("app", &host).unwrap(),
        [Step::Note("card: died".into())]
    );
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "failed");
    assert_eq!(field(&rec, "reason"), DIED);
    assert_eq!(rec.get("failures"), Some(&Value::int(2)));
}

struct DeadOps;

impl squad_core::cmds::Ops for DeadOps {
    fn actor(&self) -> String {
        "squad".into()
    }
    fn agent(&self) -> bool {
        false
    }
    fn pid(&self) -> u32 {
        1
    }
    fn alive(&self, _: i64) -> bool {
        false
    }
    fn main_red(&self, _: &str) -> Option<Value> {
        None
    }
    fn drift(&self, _: &str, _: &str, _: &[(String, String)]) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn transcript(&self, _: &str) -> bool {
        false
    }
    fn watcher(&self, _: &str) -> Option<u32> {
        None
    }
    fn listening(&self, _: &str) -> bool {
        false
    }
    fn root_file(&self, _: &str) -> Option<(Vec<u8>, f64)> {
        None
    }
    fn root_append(&self, _: &str, _: &Value) -> io::Result<()> {
        Ok(())
    }
    fn main_health(&self, _: &str, _: &[String]) {}
    fn progress(&self, _: &Value) -> u64 {
        0
    }
    fn ask(&self, _: &str, _: &str, _: &Value, _: &str) -> String {
        String::new()
    }
    fn ship_held(&self, _: &str, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn stop_session(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn shown(&self, _: &str) -> String {
        String::new()
    }
    fn not_listening(&self, _: &str) -> String {
        String::new()
    }
}

#[test]
fn a_one_shot_watch_also_puts_a_lost_worker_back_once() {
    let (forge, launch, machine) = (Runs(None), Dead::default(), Machine::default());
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let e = app(None);
    let out = e.watch("app", &host, &DeadOps, Value::Null).unwrap();
    assert!(
        out.iter().any(|l| l == "card: died, back in the queue"),
        "{out:?}"
    );
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "queued");
    assert_eq!(field(&rec, "reason"), LOST);
    assert_eq!(rec.get("failures"), Some(&Value::int(1)));
    let batches = e.store.list("app/batches").unwrap();
    assert_eq!(batches.len(), 1, "the requeued card joins a batch");
    let b = file(&e, &format!("app/batches/{}", batches[0]));
    assert!(b.contains("\"card\""), "{b}");
}

#[test]
fn a_lost_worker_with_no_run_yet_fails_as_today() {
    let (forge, launch, machine) = (Runs(None), Dead::default(), Machine::default());
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let e = app(None);
    let mut rec = record(&e);
    rec.set("task_id", Value::Null);
    let body = squad_core::json::dumps(&rec, Some(1));
    e.store
        .write("app/workers/card.json", body.as_bytes())
        .unwrap();
    assert_eq!(
        e.reap("app", &host).unwrap(),
        [Step::Note("card: died".into())]
    );
    let rec = record(&e);
    assert_eq!(field(&rec, "status"), "failed");
    assert_eq!(rec.get("failures"), Some(&Value::int(2)));
}

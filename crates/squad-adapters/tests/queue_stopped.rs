use squad_adapters::FileStore;
use squad_core::config::Machine;
use squad_core::json::{dumps, parse, Value};
use squad_core::queue::{Forge, Host, Launch, Load, Step};
use squad_core::{Clock, Engine};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

const T0: f64 = 1_764_700_000.0;

struct FixedClock(f64);

impl Clock for FixedClock {
    fn now(&self) -> f64 {
        self.0
    }
    fn sleep(&self, _secs: f64) {}
}

struct FakeLoad(f64);

impl Load for FakeLoad {
    fn load1(&self) -> Option<f64> {
        Some(self.0)
    }
    fn cpus(&self) -> usize {
        1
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
struct FakeLaunch(Mutex<Vec<String>>);

impl Launch for FakeLaunch {
    fn card(&self, p: &str, key: &str) -> String {
        format!("{p}/cards/{key}.md")
    }
    fn start(
        &self,
        _p: &str,
        key: &str,
        _argv: &[String],
        _env: &[(String, String)],
    ) -> Result<u32, String> {
        self.0.lock().unwrap().push(key.into());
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
    launch: FakeLaunch,
    machine: Machine,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-stopped-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/cards")).unwrap();
        fs::create_dir_all(dir.join("p/applied")).unwrap();
        fs::write(
            dir.join("p/applied/squad.yaml"),
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [worker]\n",
        )
        .unwrap();
        World {
            dir,
            load: FakeLoad(100.0),
            launch: FakeLaunch::default(),
            machine: Machine::default(),
        }
    }

    fn engine(&self, now: f64) -> Engine<FileStore, FixedClock> {
        Engine {
            store: FileStore::new(&self.dir),
            clock: FixedClock(now),
            yaml: squad_adapters::yaml::node,
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            load: &self.load,
            forge: &NoForge,
            launch: &self.launch,
            load_max: None,
            machine: &self.machine,
        }
    }

    fn run_under_high_load(&self, key: &str, meta: &str, at: f64) {
        fs::write(
            self.dir.join(format!("p/cards/{key}.md")),
            format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
        )
        .unwrap();
        let step = self.engine(at).enqueue("p", key, &self.host()).unwrap();
        assert!(matches!(step, Step::Waiting(_)), "{key}: {step:?}");
    }

    fn set_record_status(&self, key: &str, status: &str) {
        let f = self.dir.join(format!("p/workers/{key}.json"));
        let Value::Obj(mut m) = parse(&fs::read_to_string(&f).unwrap()).unwrap() else {
            panic!("{key}: record is not an object");
        };
        m.retain(|(k, _)| k != "status");
        m.push(("status".into(), Value::str(status)));
        fs::write(f, dumps(&Value::Obj(m), Some(1))).unwrap();
    }

    fn listed(&self) -> Vec<String> {
        let raw = fs::read_to_string(self.dir.join("p/queue.json")).unwrap();
        match parse(&raw).unwrap() {
            Value::Arr(a) => a
                .iter()
                .map(|e| e.get("key").and_then(Value::as_str).unwrap().to_string())
                .collect(),
            other => panic!("queue.json is not a list: {other:?}"),
        }
    }

    fn status(&self, key: &str) -> String {
        let raw = fs::read_to_string(self.dir.join(format!("p/workers/{key}.json"))).unwrap();
        let w = parse(&raw).unwrap();
        w.get("status").and_then(Value::as_str).unwrap().to_string()
    }

    fn started(&self) -> Vec<String> {
        self.launch.0.lock().unwrap().clone()
    }

    fn tick_at_low_load(&mut self, at: f64) -> Vec<Step> {
        self.load = FakeLoad(0.1);
        self.engine(at).tick("p", &self.host()).unwrap()
    }
}

const ENDED: [&str; 5] = ["stopped", "cancelled", "done", "failed", "needs_owner"];

#[test]
fn a_listed_card_whose_record_is_no_longer_queued_is_dropped_not_started() {
    for status in ENDED {
        let mut w = World::new(status);
        w.run_under_high_load("k", "", T0);
        assert_eq!(w.listed(), vec!["k"]);
        w.set_record_status("k", status);
        let steps = w.tick_at_low_load(T0 + 60.0);
        assert_eq!(
            steps,
            vec![Step::Dropped("k".into(), format!("it is {status}"))],
            "{status}"
        );
        assert!(
            w.started().is_empty(),
            "{status}: started {:?}",
            w.started()
        );
        assert!(w.listed().is_empty(), "{status}: still listed");
        assert_eq!(w.status("k"), status, "the tick left the record alone");
    }
}

#[test]
fn a_listed_card_whose_record_is_queued_starts() {
    let mut w = World::new("queued");
    w.run_under_high_load("k", "", T0);
    assert_eq!(
        w.tick_at_low_load(T0 + 60.0),
        vec![Step::Started("k".into())]
    );
    assert_eq!(w.started(), vec!["k"]);
    assert!(w.listed().is_empty());
    assert_eq!(w.status("k"), "running");
}

#[test]
fn a_queued_record_missing_from_queue_json_is_still_picked_up() {
    let mut w = World::new("unlisted");
    w.run_under_high_load("k", "", T0);
    fs::write(w.dir.join("p/queue.json"), "[]").unwrap();
    assert_eq!(
        w.tick_at_low_load(T0 + 60.0),
        vec![Step::Started("k".into())]
    );
    assert_eq!(w.started(), vec!["k"]);
}

#[test]
fn order_stays_priority_then_queued_at_and_a_stopped_card_takes_no_slot() {
    let mut w = World::new("order");
    fs::write(w.dir.join("p/model.json"), "{\"workers\": 1}").unwrap();
    w.run_under_high_load("stopped-top", "priority: 9\n", T0);
    w.run_under_high_load("old", "", T0 + 1.0);
    w.run_under_high_load("new", "", T0 + 2.0);
    w.run_under_high_load("top", "priority: 5\n", T0 + 3.0);
    w.set_record_status("stopped-top", "stopped");
    let shown: Vec<(String, String)> = w
        .tick_at_low_load(T0 + 60.0)
        .iter()
        .map(|s| match s {
            Step::Started(k) => (k.clone(), "started".into()),
            Step::Dropped(k, _) => (k.clone(), "dropped".into()),
            Step::Waiting(e) => (e.key.clone(), e.kind.clone()),
            other => panic!("{other:?}"),
        })
        .collect();
    let want: Vec<(String, String)> = [
        ("stopped-top", "dropped"),
        ("top", "started"),
        ("old", "slots"),
        ("new", "slots"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(shown, want);
    assert_eq!(w.started(), vec!["top"]);
    assert_eq!(w.listed(), vec!["old", "new"]);
}

#[test]
fn a_listed_card_with_no_worker_record_still_starts_as_today() {
    let mut w = World::new("unrecorded");
    w.run_under_high_load("k", "", T0);
    fs::remove_file(w.dir.join("p/workers/k.json")).unwrap();
    assert_eq!(
        w.tick_at_low_load(T0 + 60.0),
        vec![Step::Started("k".into())]
    );
    assert_eq!(w.started(), vec!["k"]);
}

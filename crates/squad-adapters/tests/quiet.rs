use squad_adapters::{live_child, FileStore};
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
use squad_core::queue::{Forge, Host, Launch, Load};
use squad_core::{Clock, Engine};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::path::PathBuf;

const T0: f64 = 1_764_700_000.0;
const MIN: f64 = 60.0;
const WORKER: i64 = 4242;
const ASKED: &str = "k: quiet 15 minutes, asked what blocks it (p/logs/k-ask.log)";
const STOPPED: &str = "k: stopped, stalled";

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

struct FakeProcessTree(RefCell<String>);

impl Launch for FakeProcessTree {
    fn card(&self, p: &str, key: &str) -> String {
        format!("{p}/cards/{key}.md")
    }
    fn start(&self, _: &str, _: &str, _: &[String], _: &[(String, String)]) -> Result<u32, String> {
        Err("no start in this test".into())
    }
    fn alive(&self, _pid: i64) -> bool {
        true
    }
    fn busy(&self, w: &Value) -> bool {
        let pid = w.get("pid").and_then(Value::as_f64).unwrap_or(0.0) as i64;
        live_child(&self.0.borrow(), pid)
    }
    fn kill(&self, _pid: i64) {}
}

#[derive(Default)]
struct SilentWorkerOps {
    asked: Cell<usize>,
}

impl Ops for SilentWorkerOps {
    fn actor(&self) -> String {
        "owner".into()
    }
    fn agent(&self) -> bool {
        false
    }
    fn pid(&self) -> u32 {
        1
    }
    fn alive(&self, _pid: i64) -> bool {
        true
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
        100
    }
    fn ask(&self, p: &str, key: &str, _w: &Value, _runner: &str) -> String {
        self.asked.set(self.asked.get() + 1);
        format!("{p}/logs/{key}-ask.log")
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
    tree: FakeProcessTree,
    ops: SilentWorkerOps,
    machine: Machine,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-quiet-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/cards")).unwrap();
        fs::create_dir_all(dir.join("p/workers")).unwrap();
        fs::write(
            dir.join("p/cards/k.md"),
            "---\ntitle: k\nrepo: r\n---\nbody\n",
        )
        .unwrap();
        let worker = format!(
            r#"{{"key": "k", "project": "p", "repo": "r", "status": "running", "pid": {WORKER}, "dispatch": "d1", "attempt": 1}}"#
        );
        fs::write(dir.join("p/workers/k.json"), worker).unwrap();
        World {
            dir,
            tree: FakeProcessTree(RefCell::new(String::new())),
            ops: SilentWorkerOps::default(),
            machine: Machine::default(),
        }
    }

    fn worker_runs_sh_cargo_rustc(&self) {
        *self.tree.0.borrow_mut() = format!(
            "    1     0 Ss\n {WORKER}     1 S\n 5000 {WORKER} S\n 5001  5000 S+\n 5002  5001 R+\n"
        );
    }

    fn worker_child_exited(&self) {
        *self.tree.0.borrow_mut() =
            format!("    1     0 Ss\n {WORKER}     1 S\n 5000 {WORKER} Z\n");
    }

    fn watch(&self, minute: f64) -> Vec<String> {
        let engine = Engine {
            store: FileStore::new(&self.dir),
            clock: At(T0 + minute * MIN),
            yaml: squad_adapters::yaml::node,
        };
        let host = Host {
            load: &Idle,
            forge: &NoForge,
            launch: &self.tree,
            load_max: None,
            machine: &self.machine,
        };
        let out = engine.watch("p", &host, &self.ops, Value::Null).unwrap();
        out.into_iter().filter(|l| l.starts_with("k: ")).collect()
    }

    fn status(&self) -> String {
        let w = parse(&fs::read_to_string(self.dir.join("p/workers/k.json")).unwrap()).unwrap();
        w.get("status").and_then(Value::as_str).unwrap_or("").into()
    }

    fn quiet_since(&self) -> f64 {
        let seen = parse(&fs::read_to_string(self.dir.join("p/watch.json")).unwrap()).unwrap();
        seen.get("k")
            .and_then(|k| k.get("at"))
            .and_then(Value::as_f64)
            .unwrap()
    }
}

#[test]
fn a_worker_with_a_live_child_at_any_depth_is_left_alone_for_45_silent_minutes() {
    let w = World::new("busy");
    w.worker_runs_sh_cargo_rustc();
    for minute in 0..=45 {
        let out = w.watch(minute as f64);
        assert!(out.is_empty(), "minute {minute}: {out:?}");
        assert_eq!(
            w.quiet_since(),
            T0 + minute as f64 * MIN,
            "minute {minute}: quiet timer not reset"
        );
    }
    assert_eq!(w.ops.asked.get(), 0);
    assert_eq!(w.status(), "running");
}

#[test]
fn a_worker_with_no_child_is_asked_at_15_minutes_and_stopped_at_30() {
    let w = World::new("idle");
    w.worker_child_exited();
    assert!(w.watch(0.0).is_empty());
    assert!(w.watch(14.0).is_empty());
    assert_eq!(w.watch(15.0), [ASKED]);
    assert_eq!(w.ops.asked.get(), 1);
    assert!(w.watch(29.0).is_empty());
    assert_eq!(w.status(), "running");
    assert_eq!(w.watch(30.0), [STOPPED]);
    assert_eq!(w.status(), "stalled");
}

#[test]
fn a_child_that_exits_starts_the_30_minute_window_from_that_moment() {
    let w = World::new("exits");
    w.worker_runs_sh_cargo_rustc();
    for minute in [0.0, 20.0, 40.0] {
        assert!(w.watch(minute).is_empty());
    }
    w.worker_child_exited();
    assert!(w.watch(41.0).is_empty());
    assert!(w.watch(54.0).is_empty(), "asked before 15 quiet minutes");
    assert_eq!(w.ops.asked.get(), 0);
    assert_eq!(w.watch(55.0), [ASKED]);
    assert!(w.watch(69.0).is_empty());
    assert_eq!(w.status(), "running");
    assert_eq!(w.watch(70.0), [STOPPED]);
    assert_eq!(w.status(), "stalled");
}

#[test]
fn only_a_live_child_of_the_worker_counts() {
    assert!(!live_child(
        " 5000 4242 Z\n 5001 4242 Z+\n 9999 7777 S\n",
        4242
    ));
    assert!(live_child(" 5000 4242 S\n", 4242));
    assert!(!live_child("", 4242));
}

#[test]
fn a_live_grandchild_under_a_zombie_child_counts_at_any_depth() {
    assert!(live_child(" 5000 4242 Z\n 5001 5000 S\n", 4242));
    assert!(live_child(
        " 5000 4242 Z\n 5001 5000 Z\n 5002 5001 R+\n",
        4242
    ));
    assert!(!live_child(" 5000 4242 Z\n 5001 5000 Z\n", 4242));
    assert!(
        !live_child(" 5000 4242 Z\n 4242 5000 Z\n", 4242),
        "a ppid loop ends"
    );
}

#[test]
fn a_worker_whose_only_live_process_is_a_grandchild_is_left_alone() {
    let w = World::new("grandchild");
    *w.tree.0.borrow_mut() = format!(" {WORKER}     1 S\n 5000 {WORKER} Z\n 5001  5000 S\n");
    for minute in [0.0, 15.0, 30.0, 45.0] {
        assert!(w.watch(minute).is_empty(), "minute {minute}");
    }
    assert_eq!(w.ops.asked.get(), 0);
    assert_eq!(w.status(), "running");
}

#[test]
fn the_applied_quiet_thresholds_set_when_a_worker_is_asked_and_stopped() {
    let w = World::new("thresholds");
    let spec = |ask: u32, stop: u32| {
        format!("apiVersion: squad/v1\nkind: Squad\nspec:\n  watch:\n    quietAskSeconds: {ask}\n    quietStopSeconds: {stop}\n")
    };
    fs::create_dir_all(w.dir.join("p/applied")).unwrap();
    fs::write(w.dir.join("p/applied/squad.yaml"), spec(300, 1200)).unwrap();
    fs::write(w.dir.join("p/squad.yaml"), spec(60, 120)).unwrap();
    w.worker_child_exited();
    assert!(w.watch(0.0).is_empty());
    assert!(w.watch(4.0).is_empty());
    assert_eq!(
        w.watch(5.0),
        ["k: quiet 5 minutes, asked what blocks it (p/logs/k-ask.log)"]
    );
    assert!(w.watch(19.0).is_empty());
    assert_eq!(w.status(), "running");
    assert_eq!(w.watch(20.0), [STOPPED]);
    let rec = fs::read_to_string(w.dir.join("p/workers/k.json")).unwrap();
    assert!(rec.contains("no progress for 20 minutes"), "{rec}");
}

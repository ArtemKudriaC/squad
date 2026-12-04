use squad_adapters::{AdapterForge, CommandLaunch, FileStore, FORGE_TIMEOUT};
use squad_core::config::Machine;
use squad_core::fence::Want;
use squad_core::json::{parse, Value};
use squad_core::queue::{Host, Launch, Load, Step};
use squad_core::{Clock, Engine};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

const T0: f64 = 1_764_700_000.0;
const T0_ISO: &str = "2025-12-02T18:26:40Z";
const LEASE_RAN_OUT: f64 = T0 + 300.0;

struct At(f64);

impl Clock for At {
    fn now(&self) -> f64 {
        self.0
    }
    fn mono(&self) -> Option<f64> {
        None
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

struct RunningWorkerWithAnExpiredLease {
    root: PathBuf,
    state: PathBuf,
    pid: i64,
}

impl RunningWorkerWithAnExpiredLease {
    fn new(name: &str, worker_script: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("squad-heartbeat-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let state = root.join(".claude/squad");
        fs::create_dir_all(state.join("p/cards")).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(
            state.join("p/cards/k.md"),
            "---\ntitle: k\nrepo: r\n---\nbody\n",
        )
        .unwrap();
        fs::write(
            state.join("p/queue.json"),
            r#"[{"project": "p", "key": "k", "priority": 0, "queued_at": "2025-12-02T00:00:00Z", "blocker": {"kind": "new", "text": ""}}]"#,
        )
        .unwrap();
        fs::create_dir_all(state.join("p/applied")).unwrap();
        fs::write(
            state.join("p/applied/squad.yaml"),
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/worker]\n",
        )
        .unwrap();
        let worker = root.join("bin/worker");
        fs::write(&worker, format!("#!/bin/sh\n{worker_script}\n")).unwrap();
        fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
        let mut w = Self {
            root,
            state,
            pid: 0,
        };
        assert_eq!(w.tick(T0, 1000.0), ["started k"]);
        let mut rec = w.record();
        w.pid = rec.get("pid").and_then(Value::as_f64).expect("a pid") as i64;
        let dispatch = rec
            .get("dispatch")
            .and_then(Value::as_str)
            .unwrap()
            .to_string();
        rec.set("started", Value::str(T0_ISO));
        let still_this_start = [
            ("dispatch", Want::Is(Value::str(&dispatch))),
            ("attempt", Want::Is(Value::int(1))),
            ("status", Want::Is(Value::str("running"))),
        ];
        w.engine(T0)
            .put_worker("p", "k", rec, &still_this_start)
            .unwrap();
        fs::create_dir_all(w.state.join("p/leases")).unwrap();
        fs::write(
            w.state.join("p/leases/k.json"),
            format!(r#"{{"until": "2025-12-02T18:31:40Z", "at": "{T0_ISO}"}}"#),
        )
        .unwrap();
        w
    }

    fn engine(&self, now: f64) -> Engine<FileStore, At> {
        Engine {
            store: FileStore::new(&self.state),
            clock: At(now),
            yaml: squad_adapters::yaml::node,
        }
    }

    fn launch(&self) -> CommandLaunch {
        CommandLaunch {
            root: self.root.clone(),
            state: self.state.clone(),
        }
    }

    fn tick(&self, now: f64, load_max: f64) -> Vec<String> {
        let launch = self.launch();
        let forge = AdapterForge {
            root: self.root.clone(),
            command: None,
            timeout: FORGE_TIMEOUT,
        };
        let host = Host {
            load: &Idle,
            forge: &forge,
            launch: &launch,
            load_max: Some(load_max),
            machine: &Machine::default(),
        };
        let steps = self.engine(now).tick("p", &host).unwrap();
        steps.iter().map(Step::to_string).collect()
    }

    fn tick_with_no_new_start(&self, now: f64) -> Vec<String> {
        self.tick(now, 0.0)
    }

    fn status(&self) -> String {
        let rec = parse(&fs::read_to_string(self.state.join("p/workers/k.json")).unwrap()).unwrap();
        rec.get("status")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }

    fn record(&self) -> Value {
        parse(&fs::read_to_string(self.state.join("p/workers/k.json")).unwrap()).unwrap()
    }

    fn lease_renewed_by(&self) -> String {
        fs::read_to_string(self.state.join("p/leases/k.json"))
            .ok()
            .and_then(|t| parse(&t).ok())
            .map(|l| {
                l.get("by")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            })
            .unwrap_or_else(|| "no lease".into())
    }

    fn wait_for_processes_below_the_worker(&self, n: usize, ps_state: &str) {
        let t = Instant::now();
        loop {
            let out = Command::new("/bin/ps")
                .args(["-A", "-o", "pid=,ppid=,stat="])
                .output()
                .unwrap();
            let rows: Vec<Vec<String>> = String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|r| r.split_whitespace().map(str::to_string).collect())
                .filter(|f: &Vec<String>| f.len() == 3)
                .collect();
            let mut tree = vec![self.pid.to_string()];
            let mut i = 0;
            while i < tree.len() {
                let parent = tree[i].clone();
                tree.extend(rows.iter().filter(|r| r[1] == parent).map(|r| r[0].clone()));
                i += 1;
            }
            let found = rows
                .iter()
                .filter(|r| tree[1..].contains(&r[0]) && r[2].starts_with(ps_state))
                .count();
            if found >= n {
                return;
            }
            assert!(
                t.elapsed() < Duration::from_secs(10),
                "ps never showed {n} processes in state {ps_state} below the worker {}",
                self.pid
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for RunningWorkerWithAnExpiredLease {
    fn drop(&mut self) {
        self.launch().kill(self.pid);
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn a_worker_with_one_plain_child_in_the_workers_process_group_keeps_its_lease_by_heartbeat() {
    let drain_running_evidence = RunningWorkerWithAnExpiredLease::new("plain", "sleep 30\ntrue");
    drain_running_evidence.wait_for_processes_below_the_worker(1, "S");
    assert_eq!(
        drain_running_evidence.tick_with_no_new_start(LEASE_RAN_OUT),
        Vec::<String>::new()
    );
    assert_eq!(drain_running_evidence.lease_renewed_by(), "heartbeat");
    assert_eq!(drain_running_evidence.status(), "running");
}

#[test]
fn a_worker_with_a_live_child_three_levels_down_keeps_its_lease_by_heartbeat() {
    let drain_evidence_verify_step_cargo = RunningWorkerWithAnExpiredLease::new(
        "deep",
        "sh -c 'sh -c \"sleep 30; true\"; true'\ntrue",
    );
    drain_evidence_verify_step_cargo.wait_for_processes_below_the_worker(3, "S");
    assert_eq!(
        drain_evidence_verify_step_cargo.tick_with_no_new_start(LEASE_RAN_OUT),
        Vec::<String>::new()
    );
    assert_eq!(
        drain_evidence_verify_step_cargo.lease_renewed_by(),
        "heartbeat"
    );
    assert_eq!(drain_evidence_verify_step_cargo.status(), "running");
}

#[test]
fn a_worker_with_no_child_and_nothing_written_loses_its_lease() {
    let idle = RunningWorkerWithAnExpiredLease::new("none", "exec sleep 30");
    let out = idle.tick_with_no_new_start(LEASE_RAN_OUT);
    assert_eq!(out[0], "k: lease lost, back in the queue", "{out:?}");
    assert_eq!(idle.lease_renewed_by(), "no lease");
    assert_eq!(idle.status(), "queued");
}

#[test]
fn a_worker_whose_only_child_exited_and_was_never_reaped_loses_its_lease() {
    let zombie_child_only =
        RunningWorkerWithAnExpiredLease::new("zombie", "sleep 1 &\nexec sleep 30");
    zombie_child_only.wait_for_processes_below_the_worker(1, "Z");
    let out = zombie_child_only.tick_with_no_new_start(LEASE_RAN_OUT);
    assert_eq!(out[0], "k: lease lost, back in the queue", "{out:?}");
    assert_eq!(zombie_child_only.status(), "queued");
}

#[test]
fn a_live_child_keeps_the_lease_only_up_to_the_heartbeat_cap() {
    let drain_running_evidence = RunningWorkerWithAnExpiredLease::new("cap", "sleep 30\ntrue");
    drain_running_evidence.wait_for_processes_below_the_worker(1, "S");
    let out = drain_running_evidence.tick_with_no_new_start(T0 + 3600.0);
    assert_eq!(out[0], "k: lease lost, back in the queue", "{out:?}");
    assert!(drain_running_evidence.record().get("pid") == Some(&Value::Null));
}

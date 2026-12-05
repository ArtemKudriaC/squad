use squad_adapters::{AdapterForge, CommandLaunch, FileStore, FORGE_TIMEOUT};
use squad_core::config::Machine;
use squad_core::queue::{Host, Load};
use squad_core::{Clock, Engine};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const T0: f64 = 1_764_700_000.0;

struct At(f64);

impl Clock for At {
    fn now(&self) -> f64 {
        self.0
    }
    fn mono(&self) -> Option<f64> {
        Some(1000.0)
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

fn failed_worker(name: &str, overall: &str, mr: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("squad-verdict-v1-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let state = root.join(".claude/squad");
    fs::create_dir_all(state.join("p/cards")).unwrap();
    fs::create_dir_all(state.join("p/workers")).unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join("runs/t-1")).unwrap();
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
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/worker, --card, \"{card}\"]\n",
    )
    .unwrap();
    let seen = root.join("seen");
    let worker = root.join("bin/worker");
    fs::write(
        &worker,
        format!(
            "#!/bin/sh\necho \"$*\" > {0}.tmp\nmv {0}.tmp {0}\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        root.join("runs/t-1/verdict.json"),
        format!(r#"{{"schema": "squad.verdict/v1", "task_id": "t-1", "overall": "{overall}", "criteria": []}}"#),
    )
    .unwrap();
    fs::write(
        root.join("runs/t-1/SHIPPED.json"),
        format!(r#"{{"schema": "squad.shipped/v1", "mr_url": "{mr}"}}"#),
    )
    .unwrap();
    fs::write(
        state.join("p/workers/k.json"),
        r#"{"key": "k", "repo": "r", "status": "failed", "session": "sess-9", "dispatch": "d0", "attempt": 1, "failures": 1, "task_id": "t-1"}"#,
    )
    .unwrap();
    (root, state)
}

fn tick_args(root: &Path, state: &Path) -> String {
    let launch = CommandLaunch {
        root: root.to_path_buf(),
        state: state.to_path_buf(),
    };
    let forge = AdapterForge {
        root: root.to_path_buf(),
        command: None,
        timeout: FORGE_TIMEOUT,
    };
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: Some(1000.0),
        machine: &Machine::default(),
    };
    let engine = Engine {
        store: FileStore::new(state),
        clock: At(T0),
        yaml: squad_adapters::yaml::node,
    };
    let steps = [engine.enqueue("p", "k", &host).unwrap().to_string()];
    assert_eq!(steps, ["started k"]);
    let f = root.join("seen");
    let t = Instant::now();
    while !f.exists() && t.elapsed() < Duration::from_secs(5) {
        std::thread::sleep(Duration::from_millis(20));
    }
    fs::read_to_string(f).unwrap_or_default()
}

#[test]
fn a_failed_worker_with_a_v1_verdict_starts_a_fresh_session() {
    for (name, overall, mr, resumes) in [
        ("met", "met", "", false),
        ("met-unverified", "met-with-unverified", "", false),
        ("met-shipped", "met", "https://forge/mr/3", false),
        ("unmet", "unmet", "", false),
    ] {
        let (root, state) = failed_worker(name, overall, mr);
        let args = tick_args(&root, &state);
        assert_eq!(args.contains("--resume sess-9"), resumes, "{name}: {args}");
    }
}

#[test]
fn a_failed_worker_with_an_unshipped_passing_verdict_resumes_its_session() {
    for (name, overall, mr, restarts, resumes) in [
        ("all-met", "all-met", "", None, true),
        (
            "all-met-unverified",
            "all-met-with-unverified",
            "",
            None,
            true,
        ),
        (
            "all-met-shipped",
            "all-met",
            "https://forge/mr/3",
            None,
            false,
        ),
        ("all-met-unmet", "unmet", "", None, false),
        ("all-met-capped", "all-met", "", Some(3), false),
        ("all-met-under-cap", "all-met", "", Some(2), true),
    ] {
        let (root, state) = failed_worker(name, overall, mr);
        if let Some(n) = restarts {
            fs::write(state.join("p/restarts.json"), format!(r#"{{"k": {n}}}"#)).unwrap();
        }
        let args = tick_args(&root, &state);
        assert_eq!(args.contains("--resume sess-9"), resumes, "{name}: {args}");
        let runs: Vec<_> = fs::read_dir(root.join("runs")).unwrap().collect();
        assert_eq!(runs.len(), 1, "{name}: no new run dir");
    }
}

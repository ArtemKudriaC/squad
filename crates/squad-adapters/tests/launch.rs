use squad_adapters::{AdapterForge, CommandLaunch, FileStore, FORGE_TIMEOUT};
use squad_core::config::Machine;
use squad_core::fence::Want;
use squad_core::json::{parse, Value};
use squad_core::queue::{Host, Launch, Load, Step};
use squad_core::{Clock, Engine, Store};
use std::cell::Cell;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const T0: f64 = 1_764_700_000.0;
const T0_ISO: &str = "2025-12-02T18:26:40Z";

struct At(f64, Option<f64>);

impl Clock for At {
    fn now(&self) -> f64 {
        self.0
    }
    fn mono(&self) -> Option<f64> {
        self.1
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

struct World {
    root: PathBuf,
    state: PathBuf,
    mono: Cell<Option<f64>>,
}

impl World {
    fn new(name: &str) -> World {
        let root = std::env::temp_dir().join(format!("squad-launch-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let state = root.join(".claude/squad");
        fs::create_dir_all(state.join("p/cards")).unwrap();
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
        World {
            root,
            state,
            mono: Cell::new(None),
        }
    }

    fn stub(&self, then: &str) {
        let f = self.root.join("bin/worker");
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        let seen = self.root.join("seen");
        fs::write(
            &f,
            format!(
                "#!/bin/sh\necho \"$* | $SQUAD_PROJECT $SQUAD_KEY $SQUAD_DISPATCH $SQUAD_ATTEMPT $SQUAD_MODEL | $(pwd -P)\" > {}.tmp\nmv {0}.tmp {0}\n{then}\n",
                seen.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(self.state.join("p/applied")).unwrap();
        fs::write(
            self.state.join("p/applied/squad.yaml"),
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/worker, --root, \"{root}\", --card, \"{card}\", --name, \"{key}\"]\n",
        )
        .unwrap();
    }

    fn engine(&self, now: f64) -> Engine<FileStore, At> {
        Engine {
            store: FileStore::new(&self.state),
            clock: At(now, self.mono.get()),
            yaml: squad_adapters::yaml::node,
        }
    }

    fn launch(&self) -> CommandLaunch {
        CommandLaunch {
            root: self.root.clone(),
            state: self.state.clone(),
        }
    }

    fn forge(&self) -> AdapterForge {
        AdapterForge {
            root: self.root.clone(),
            command: None,
            timeout: FORGE_TIMEOUT,
        }
    }

    fn tick(&self, now: f64, load_max: Option<f64>) -> Vec<String> {
        let (launch, forge) = (self.launch(), self.forge());
        let host = Host {
            load: &Idle,
            forge: &forge,
            launch: &launch,
            load_max,
            machine: &Machine::default(),
        };
        let steps = self.engine(now).tick("p", &host).unwrap();
        steps.iter().map(Step::to_string).collect()
    }

    fn run(&self, now: f64, load_max: Option<f64>) -> Vec<String> {
        let (launch, forge) = (self.launch(), self.forge());
        let host = Host {
            load: &Idle,
            forge: &forge,
            launch: &launch,
            load_max,
            machine: &Machine::default(),
        };
        vec![self
            .engine(now)
            .enqueue("p", "k", &host)
            .unwrap()
            .to_string()]
    }

    fn record(&self) -> Value {
        parse(&fs::read_to_string(self.state.join("p/workers/k.json")).unwrap()).unwrap()
    }

    fn put(&self, json: &str) {
        fs::create_dir_all(self.state.join("p/workers")).unwrap();
        fs::write(self.state.join("p/workers/k.json"), json).unwrap();
    }

    fn seen(&self) -> String {
        let f = self.root.join("seen");
        let t = Instant::now();
        while !f.exists() && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::read_to_string(f).unwrap_or_default()
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn pid_of(v: &Value) -> i64 {
    v.get("pid").and_then(Value::as_f64).expect("a pid") as i64
}

fn gone(pid: i64) -> bool {
    let launch = CommandLaunch {
        root: PathBuf::new(),
        state: PathBuf::new(),
    };
    let t = Instant::now();
    while launch.alive(pid) {
        if t.elapsed() > Duration::from_secs(5) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn on_attempt(dispatch: &str, attempt: i64) -> [(&'static str, Want); 3] {
    [
        ("dispatch", Want::Is(Value::str(dispatch))),
        ("attempt", Want::Is(Value::int(attempt))),
        ("status", Want::Is(Value::str("running"))),
    ]
}

#[test]
fn start_runs_the_worker_command_and_writes_the_record_fields_in_the_recorded_order() {
    let w = World::new("start");
    w.stub("");
    fs::write(w.state.join("p/model.json"), r#"{"model": "m1"}"#).unwrap();
    assert_eq!(w.tick(T0, Some(1000.0)), ["started k"]);
    let rec = w.record();
    let card = w.state.join("p/cards/k.md");
    let (dispatch, pid) = (s(&rec, "dispatch").to_string(), pid_of(&rec));
    assert_eq!(dispatch.len(), 12);
    assert!(dispatch.bytes().all(|c| c.is_ascii_hexdigit()));
    let root = w.root.canonicalize().unwrap();
    assert_eq!(
        w.seen(),
        format!(
            "--root {} --card {} --name k | p k {dispatch} 1 m1 | {}\n",
            w.root.display(),
            card.display(),
            root.display()
        )
    );
    let want = format!(
        "{{\n \"key\": \"k\",\n \"repo\": \"r\",\n \"card\": \"{}\",\n \"status\": \"running\",\n \"pid\": {pid},\n \"reserved\": \"{T0_ISO}\",\n \"dispatch\": \"{dispatch}\",\n \"attempt\": 1,\n \"retry_of\": null,\n \"prior_status\": null,\n \"prior_reason\": null,\n \"failures\": 0\n}}",
        card.display()
    );
    assert_eq!(
        fs::read_to_string(w.state.join("p/workers/k.json")).unwrap(),
        want
    );
    assert_eq!(
        fs::read_to_string(w.state.join("p/restarts.json")).unwrap(),
        "{}"
    );
    assert!(w.state.join("p/logs/k.drain.log").is_file());
    assert_eq!(
        fs::read_to_string(w.state.join("p/queue.json")).unwrap(),
        "[]"
    );

    let e = w.engine(T0);
    let mut drains_running_write = rec.clone();
    drains_running_write.set("started", Value::str("2025-12-02T18:26:41Z"));
    drains_running_write.set("session", Value::str("s-1"));
    assert!(e
        .put_worker(
            "p",
            "k",
            drains_running_write.clone(),
            &on_attempt("000000000000", 1)
        )
        .is_err());
    e.put_worker("p", "k", drains_running_write, &on_attempt(&dispatch, 1))
        .unwrap();
    let rec = w.record();
    assert_eq!(
        (s(&rec, "session"), s(&rec, "started")),
        ("s-1", "2025-12-02T18:26:41Z")
    );
    assert!(gone(pid));
}

#[test]
fn a_worker_that_ends_with_its_result_keeps_it_and_one_that_dies_without_it_fails() {
    for (end, mr) in [
        ("waits_owner", "https://forge/mr/1"),
        ("done", "https://forge/mr/2"),
    ] {
        let w = World::new(end);
        w.stub("");
        assert_eq!(w.tick(T0, Some(1000.0)), ["started k"]);
        let rec = w.record();
        assert!(gone(pid_of(&rec)));
        let mut drains_end_write = rec.clone();
        for (k, v) in [
            ("status", end),
            ("reason", "all-met"),
            ("task_id", "t-1"),
            ("mr_url", mr),
        ] {
            drains_end_write.set(k, Value::str(v));
        }
        drains_end_write.set("pid", Value::Null);
        w.engine(T0)
            .put_worker(
                "p",
                "k",
                drains_end_write,
                &on_attempt(s(&rec, "dispatch"), 1),
            )
            .unwrap();
        assert_eq!(w.tick(T0 + 60.0, Some(1000.0)), Vec::<String>::new());
        let rec = w.record();
        assert_eq!((s(&rec, "status"), s(&rec, "mr_url")), (end, mr));
    }

    let w = World::new("died");
    w.stub("");
    assert_eq!(w.tick(T0, Some(1000.0)), ["started k"]);
    let rec = w.record();
    assert!(gone(pid_of(&rec)));
    fs::create_dir_all(w.state.join("p/locks")).unwrap();
    fs::write(
        w.state.join("p/locks/k"),
        format!(
            "{{\"dispatch\": \"{}\", \"pid\": 1}}\n",
            s(&rec, "dispatch")
        ),
    )
    .unwrap();
    assert_eq!(w.tick(T0 + 60.0, Some(1000.0)), ["k: died"]);
    let rec = w.record();
    assert_eq!(s(&rec, "status"), "failed");
    assert_eq!(
        s(&rec, "reason"),
        "the worker process ended without writing its result"
    );
    assert_eq!(s(&rec, "finished"), "2025-12-02T18:27:40Z");
    assert_eq!(rec.get("failures"), Some(&Value::int(1)));
    assert!(!w.state.join("p/locks/k").exists());
}

struct AnotherStartWinsFirst {
    inner: FileStore,
    raced: Cell<bool>,
}

impl Store for AnotherStartWinsFirst {
    type Lock = File;
    fn lock(&self, path: &str) -> io::Result<File> {
        if path == "p/workers/k.json" && !self.raced.replace(true) {
            let other = r#"{"key": "k", "repo": "r", "status": "running", "dispatch": "otherstart00", "attempt": 1, "pid": 1}"#;
            self.inner.write(path, other.as_bytes())?;
        }
        self.inner.lock(path)
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.inner.read(path)
    }
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.inner.write(path, bytes)
    }
    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        self.inner.take(path)
    }
    fn is_dir(&self, path: &str) -> bool {
        self.inner.is_dir(path)
    }
    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        self.inner.list(dir)
    }
}

#[test]
fn a_start_that_loses_the_compare_and_set_starts_nothing() {
    let w = World::new("race");
    w.stub("");
    let e = Engine {
        store: AnotherStartWinsFirst {
            inner: FileStore::new(&w.state),
            raced: Cell::new(false),
        },
        clock: At(T0, None),
        yaml: squad_adapters::yaml::node,
    };
    let (launch, forge) = (w.launch(), w.forge());
    let host = Host {
        load: &Idle,
        forge: &forge,
        launch: &launch,
        load_max: Some(1000.0),
        machine: &Machine::default(),
    };
    let steps: Vec<String> = e
        .tick("p", &host)
        .unwrap()
        .iter()
        .map(Step::to_string)
        .collect();
    assert_eq!(
        steps,
        ["waiting k: start: the record's status is 'running', not None: squad moved on from this attempt"]
    );
    std::thread::sleep(Duration::from_millis(300));
    assert!(!w.root.join("seen").exists(), "the stub worker ran");
    assert_eq!(s(&w.record(), "dispatch"), "otherstart00");
}

#[test]
fn a_lease_that_ran_out_stops_the_worker_and_its_next_start_continues_its_session() {
    let w = World::new("lease");
    w.stub("exec sleep 30");
    assert_eq!(w.tick(T0, Some(1000.0)), ["started k"]);
    let rec = w.record();
    let pid = pid_of(&rec);
    w.seen();
    let mut drains_running_write = rec.clone();
    drains_running_write.set("started", Value::str(T0_ISO));
    drains_running_write.set("session", Value::str("sess-1"));
    w.engine(T0)
        .put_worker(
            "p",
            "k",
            drains_running_write,
            &on_attempt(s(&rec, "dispatch"), 1),
        )
        .unwrap();
    fs::create_dir_all(w.state.join("p/leases")).unwrap();
    fs::write(
        w.state.join("p/leases/k.json"),
        format!(r#"{{"until": "2025-12-02T18:31:40Z", "at": "{T0_ISO}"}}"#),
    )
    .unwrap();

    assert_eq!(w.tick(T0 + 299.0, Some(0.0)), Vec::<String>::new());
    let held_by_the_load_limit = w.tick(T0 + 300.0, Some(0.0));
    assert_eq!(
        held_by_the_load_limit[0],
        "k: lease lost, back in the queue"
    );
    assert!(
        held_by_the_load_limit[1].starts_with("waiting k: load:"),
        "{held_by_the_load_limit:?}"
    );
    assert!(gone(pid), "the worker's process group got no SIGTERM");
    let rec = w.record();
    assert_eq!(s(&rec, "status"), "queued");
    assert_eq!(s(&rec, "prior_status"), "interrupted");
    assert_eq!(rec.get("pid"), Some(&Value::Null));
    assert_eq!(rec.get("failures"), Some(&Value::int(1)));
    assert!(!w.state.join("p/leases/k.json").exists());
    let events = fs::read_to_string(w.state.join("p/cards/k.events.jsonl")).unwrap();
    let why = "lease lost: no step since its lease ran out at 2025-12-02T18:31:40Z";
    assert_eq!(
        events,
        format!(
            "{{\"n\": 1, \"ts\": \"2025-12-02T18:31:40Z\", \"thread\": \"k\", \"actor\": \"squad\", \"type\": \"lease_lost\", \"text\": \"{why}; the card is back in the queue\"}}\n\
             {{\"n\": 2, \"ts\": \"2025-12-02T18:31:40Z\", \"thread\": \"k\", \"actor\": \"squad\", \"type\": \"outcome\", \"text\": \"{why}\", \"outcome\": \"release\"}}\n"
        )
    );

    fs::remove_file(w.root.join("seen")).unwrap();
    w.stub("");
    assert_eq!(w.tick(T0 + 360.0, Some(1000.0)), ["started k"]);
    assert!(w.seen().starts_with(&format!(
        "--root {} --card {} --name k --resume sess-1 | p k ",
        w.root.display(),
        w.state.join("p/cards/k.md").display()
    )));
    let rec = w.record();
    assert_eq!(rec.get("attempt"), Some(&Value::int(2)));
    assert_eq!(s(&rec, "prior_status"), "interrupted");
    assert_eq!(
        fs::read_to_string(w.state.join("p/restarts.json")).unwrap(),
        "{\n \"k\": 1,\n \"_why\": {\n  \"k\": [\n   \"the 1-minute load average 0.10 is not below 0\"\n  ]\n }\n}"
    );
    assert!(gone(pid_of(&rec)));
}

#[test]
fn a_failed_worker_continues_its_session_only_when_its_run_has_no_verdict() {
    let cases = [
        ("no-run", "", "", "", true),
        ("unjudged", "t-1", "", "", true),
        ("passed-unshipped", "t-1", "all-met", "", true),
        (
            "passed-shipped",
            "t-1",
            "all-met",
            "https://forge/mr/3",
            false,
        ),
        ("unmet", "t-1", "unmet", "", false),
    ];
    for (name, task, overall, mr, resumes) in cases {
        let w = World::new(name);
        w.stub("");
        if !overall.is_empty() {
            fs::create_dir_all(w.root.join("runs/t-1")).unwrap();
            fs::write(
                w.root.join("runs/t-1/verdict.json"),
                format!("{{\"overall\": \"{overall}\"}}"),
            )
            .unwrap();
            fs::write(
                w.root.join("runs/t-1/SHIPPED.json"),
                format!("{{\"mr_url\": \"{mr}\"}}"),
            )
            .unwrap();
        }
        let task = if task.is_empty() {
            String::new()
        } else {
            format!(", \"task_id\": \"{task}\"")
        };
        w.put(&format!(
            "{{\"key\": \"k\", \"repo\": \"r\", \"status\": \"failed\", \"session\": \"sess-9\", \"dispatch\": \"d0\", \"attempt\": 1, \"failures\": 1{task}}}"
        ));
        assert_eq!(w.run(T0, Some(1000.0)), ["started k"], "{name}");
        let args = w.seen();
        assert_eq!(args.contains("--resume sess-9"), resumes, "{name}: {args}");
        assert!(gone(pid_of(&w.record())));
    }
}

#[test]
fn the_binary_names_no_pipeline_path_and_the_command_comes_from_squad_yaml() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    for dir in [here.join("src"), here.join("../squad-cli/src")] {
        for f in fs::read_dir(&dir).unwrap() {
            let text = fs::read_to_string(f.unwrap().path())
                .unwrap()
                .to_lowercase();
            for banned in [concat!("ai", "-core"), "bin/drain", "squad_worker_command"] {
                assert!(!text.contains(banned), "{} names {banned}", dir.display());
            }
        }
    }
    let w = World::new("no-command");
    assert_eq!(
        w.tick(T0, Some(1000.0)),
        ["waiting k: start: no worker command; set spec.worker.command in p/squad.yaml, then run squad apply p"]
    );
    assert_eq!(s(&w.record(), "status"), "queued");
}

fn started_with_a_lease(w: &World, extra: &[(&str, &str)]) -> (Value, i64) {
    w.stub("sleep 30");
    assert_eq!(w.tick(T0, Some(1000.0)), ["started k"]);
    let rec = w.record();
    w.seen();
    let mut drains_running_write = rec.clone();
    drains_running_write.set("started", Value::str(T0_ISO));
    for (k, v) in extra {
        drains_running_write.set(k, Value::str(v));
    }
    w.engine(T0)
        .put_worker(
            "p",
            "k",
            drains_running_write,
            &on_attempt(s(&rec, "dispatch"), 1),
        )
        .unwrap();
    fs::create_dir_all(w.state.join("p/leases")).unwrap();
    fs::write(
        w.state.join("p/leases/k.json"),
        format!(r#"{{"until": "2025-12-02T18:31:40Z", "at": "{T0_ISO}"}}"#),
    )
    .unwrap();
    let pid = pid_of(&rec);
    (w.record(), pid)
}

#[test]
fn a_worker_whose_log_still_grows_gets_its_lease_renewed_up_to_the_heartbeat_cap() {
    let w = World::new("heartbeat");
    let (_, pid) = started_with_a_lease(&w, &[("log", "work.log")]);
    fs::write(w.root.join("work.log"), "step\n").unwrap();
    assert_eq!(w.tick(T0 + 300.0, Some(0.0)), Vec::<String>::new());
    assert_eq!(
        fs::read_to_string(w.state.join("p/leases/k.json")).unwrap(),
        format!("{{\n \"until\": \"2025-12-02T18:36:40Z\",\n \"at\": \"2025-12-02T18:31:40Z\",\n \"by\": \"heartbeat\",\n \"step\": \"{T0_ISO}\"\n}}")
    );
    assert_eq!(s(&w.record(), "status"), "running");
    assert!(CommandLaunch {
        root: PathBuf::new(),
        state: PathBuf::new()
    }
    .alive(pid));
    let past_the_cap = w.tick(T0 + 3600.0, Some(0.0));
    assert_eq!(past_the_cap[0], "k: lease lost, back in the queue");
    assert!(gone(pid));
}

#[test]
fn a_host_that_slept_moves_every_running_lease_by_the_sleep() {
    let w = World::new("slept");
    let (_, pid) = started_with_a_lease(&w, &[]);
    fs::write(
        w.state.join("p/watch.json"),
        format!(r#"{{"k": {{"size": 5, "at": {}.5, "stalls": 0}}, "_pass": {{"wall": {}.0, "mono": 100.0}}}}"#, T0 as i64, T0 as i64 - 1300),
    )
    .unwrap();
    w.mono.set(Some(200.0));
    assert_eq!(w.tick(T0 + 300.0, Some(0.0)), Vec::<String>::new());
    assert_eq!(
        fs::read_to_string(w.state.join("p/leases/k.json")).unwrap(),
        format!("{{\n \"until\": \"2025-12-02T18:56:40Z\",\n \"at\": \"{T0_ISO}\"\n}}")
    );
    assert_eq!(
        fs::read_to_string(w.state.join("p/watch.json")).unwrap(),
        format!("{{\n \"k\": {{\n  \"size\": 5,\n  \"at\": {}.5,\n  \"stalls\": 0\n }},\n \"_pass\": {{\n  \"wall\": {}.0,\n  \"mono\": 200.0\n }}\n}}", T0 as i64 + 1500, T0 as i64 + 300)
    );
    assert_eq!(s(&w.record(), "status"), "running");
    CommandLaunch {
        root: PathBuf::new(),
        state: PathBuf::new(),
    }
    .kill(pid);
    assert!(gone(pid));
}

#[test]
fn a_worker_that_did_not_start_keeps_the_prior_status_of_this_start() {
    let w = World::new("no-spawn");
    w.stub("");
    fs::remove_file(w.root.join("bin/worker")).unwrap();
    w.put(r#"{"key": "k", "repo": "r", "status": "failed", "prior_status": "interrupted", "reason": "boom", "session": "s", "dispatch": "d0", "attempt": 1, "failures": 1, "task_id": "t-9"}"#);
    fs::create_dir_all(w.root.join("runs/t-9")).unwrap();
    fs::write(
        w.root.join("runs/t-9/verdict.json"),
        r#"{"overall": "unmet"}"#,
    )
    .unwrap();
    let out = w.run(T0, Some(1000.0));
    assert!(
        out[0].starts_with("waiting k: start: the worker did not start: bin/worker:"),
        "{out:?}"
    );
    let rec = w.record();
    assert_eq!(s(&rec, "status"), "queued");
    assert_eq!(s(&rec, "prior_status"), "failed");
    assert_eq!(s(&rec, "prior_reason"), "boom");
}

#[test]
fn the_applied_max_failures_decides_when_a_start_clears_the_failure_count() {
    for (max_failures, failures_after) in [(None, 2), (Some(2), 0)] {
        let w = World::new(&format!("max-failures-{failures_after}"));
        w.stub("");
        if let Some(n) = max_failures {
            let f = w.state.join("p/applied/squad.yaml");
            let mut spec = fs::read_to_string(&f).unwrap();
            spec += &format!("  retries:\n    maxFailures: {n}\n");
            fs::write(&f, &spec).unwrap();
            fs::write(
                w.state.join("p/squad.yaml"),
                spec.replace(&format!("maxFailures: {n}"), "maxFailures: 9"),
            )
            .unwrap();
        }
        w.put(r#"{"key": "k", "repo": "r", "status": "queued", "dispatch": "d0", "attempt": 2, "failures": 2}"#);
        assert_eq!(w.tick(T0, Some(1000.0)), ["started k"], "{max_failures:?}");
        let rec = w.record();
        assert_eq!(
            rec.get("failures"),
            Some(&Value::int(failures_after)),
            "{max_failures:?}"
        );
        assert!(gone(pid_of(&rec)));
    }
}

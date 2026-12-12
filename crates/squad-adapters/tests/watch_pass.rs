use squad_adapters::board::status_text;
use squad_adapters::FileStore;
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
use squad_core::queue::{Entry, Forge, Host, Launch, Load, Step};
use squad_core::{Clock, Engine};
use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::PathBuf;

const T0: f64 = 1_764_700_000.0;
const KINDS: [&str; 5] = ["after", "touches", "slots", "drift", "main"];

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
struct Starts(RefCell<Vec<String>>, Option<String>, RefCell<u32>);

impl Launch for Starts {
    fn card(&self, p: &str, key: &str) -> String {
        format!("{p}/cards/{key}.md")
    }
    fn start(
        &self,
        _p: &str,
        key: &str,
        _: &[String],
        _: &[(String, String)],
    ) -> Result<u32, String> {
        self.0.borrow_mut().push(key.into());
        Ok(4300 + self.0.borrow().len() as u32)
    }
    fn alive(&self, _pid: i64) -> bool {
        true
    }
    fn kill(&self, _pid: i64) {}
    fn signed_out(&self) -> Option<String> {
        *self.2.borrow_mut() += 1;
        self.1.clone()
    }
}

#[derive(Default)]
struct Repo {
    red: Option<Value>,
    drift: Option<String>,
}

impl Ops for Repo {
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
        self.red.clone()
    }
    fn drift(&self, _: &str, _: &str, _: &[(String, String)]) -> Result<Option<String>, String> {
        Ok(self.drift.clone())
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
    launch: Starts,
    machine: Machine,
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-pass-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/cards")).unwrap();
        fs::create_dir_all(dir.join("p/workers")).unwrap();
        fs::write(dir.join("p/SQUAD.md"), "# squad: p\n\nrepos: r\n").unwrap();
        fs::create_dir_all(dir.join("p/applied")).unwrap();
        fs::write(
            dir.join("p/applied/squad.yaml"),
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/worker, --name, \"{key}\"]\n",
        )
        .unwrap();
        World {
            dir,
            launch: Starts::default(),
            machine: Machine::default(),
        }
    }

    fn card(&self, key: &str, meta: &str) {
        fs::write(
            self.dir.join(format!("p/cards/{key}.md")),
            format!("---\ntitle: {key}\nrepo: r\n{meta}---\nbody\n"),
        )
        .unwrap();
    }

    fn record(&self, key: &str, json: &str) {
        fs::write(self.dir.join(format!("p/workers/{key}.json")), json).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.dir.join(rel)).unwrap_or_default()
    }

    fn engine(&self) -> Engine<FileStore, At> {
        Engine {
            store: FileStore::new(&self.dir),
            clock: At(T0),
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

    fn pass(&self) -> Vec<String> {
        self.engine()
            .watch_pass("p", &self.host(), &Repo::default(), Value::Null)
            .unwrap()
    }

    fn run(&self, keys: &[&str], ops: &Repo) -> Vec<String> {
        let keys: Vec<String> = keys.iter().map(|k| k.to_string()).collect();
        self.engine().run("p", &keys, &self.host(), ops).unwrap()
    }

    fn tick(&self) -> Vec<String> {
        let steps = self.engine().tick("p", &self.host()).unwrap();
        steps.iter().map(ToString::to_string).collect()
    }

    fn status(&self) -> String {
        let st = self.engine().status("p", &NoForge, Value::Null).unwrap();
        status_text(&st)
    }
}

fn twice(kind: &str) -> String {
    format!("{kind}: {kind}:")
}

#[test]
fn one_pass_ticks_first_so_a_card_whose_hold_cleared_starts_and_the_watch_sees_it() {
    let w = World::new("pass");
    w.card("a", "touches: crates/**\n");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "hold": "touches", "reason": "touches: crates/** overlaps crates/** of b in r; run it again when b leaves running", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    assert!(!w.dir.join("p/queue.json").exists());

    let out = w.pass();

    assert_eq!(
        out.first().map(String::as_str),
        Some("started a"),
        "{out:?}"
    );
    assert_eq!(*w.launch.0.borrow(), ["a"]);
    assert_eq!(parse(&w.read("p/queue.json")).unwrap(), Value::Arr(vec![]));
    let rec = parse(&w.read("p/workers/a.json")).unwrap();
    assert_eq!(rec.get("status").and_then(Value::as_str), Some("running"));
    let seen = parse(&w.read("p/watch.json")).unwrap();
    assert!(
        seen.get("a").is_some(),
        "the watch ran after the tick, so it tracks the started card: {}",
        w.read("p/watch.json")
    );
}

#[test]
fn one_pass_writes_queue_json_for_a_card_still_held() {
    let w = World::new("held");
    w.card("a", "after: gone\n");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "hold": "after", "reason": "after gone, which has not merged (no worker yet); run it again once it merges", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    let out = w.pass();
    assert_eq!(
        out.first().map(String::as_str),
        Some("waiting a: after: after gone, which has not merged (no worker yet)")
    );
    let Value::Arr(q) = parse(&w.read("p/queue.json")).unwrap() else {
        panic!("queue.json is not a list")
    };
    assert_eq!(q.len(), 1);
    assert!(w.launch.0.borrow().is_empty());
}

fn held_by_run(w: &World, kind: &str) -> String {
    let mut ops = Repo::default();
    match kind {
        "after" => w.card("k", "after: gone\n"),
        "touches" => {
            w.card("b", "touches: crates/**\n");
            w.card("k", "touches: crates/**\n");
            w.record(
                "b",
                r#"{"key": "b", "repo": "r", "status": "running", "pid": 4242, "dispatch": "d1", "attempt": 1}"#,
            );
        }
        "slots" => {
            w.card("k", "");
            for b in ["b1", "b2", "b3"] {
                w.card(b, "");
                w.record(
                    b,
                    &format!(r#"{{"key": "{b}", "repo": "r", "status": "running", "pid": 4242, "dispatch": "d", "attempt": 1}}"#),
                );
            }
        }
        "drift" => {
            w.card("k", "touches: crates/**\nbase: b0b0b0b0b0b0b0b0\n");
            ops.drift = Some(
                "drift: origin/main changed its paths since base b0b0b0b0b0b0: 1 file changed"
                    .into(),
            );
        }
        "main" => {
            w.card("k", "");
            ops.red = parse(r#"{"sha": "abc1234ffff", "card": null}"#).ok();
        }
        _ => unreachable!(),
    }
    let out = w.run(&["k"], &ops);
    out.into_iter()
        .find(|l| l.starts_with("waiting k:"))
        .unwrap_or_else(|| panic!("run did not hold k on {kind}"))
}

#[test]
fn each_hold_kind_names_itself_once_in_run_status_and_the_record() {
    for kind in KINDS {
        let w = World::new(&format!("once-{kind}"));
        let line = held_by_run(&w, kind);
        let rec = parse(&w.read("p/workers/k.json")).unwrap();
        assert_eq!(
            rec.get("hold").and_then(Value::as_str),
            Some(kind),
            "{line}"
        );
        let status = w.status();
        let row = status
            .lines()
            .find(|l| l.starts_with("k: "))
            .unwrap()
            .to_string();
        for (what, text) in [
            ("run", &line),
            ("status", &row),
            ("record", &w.read("p/workers/k.json")),
        ] {
            assert!(!text.contains(&twice(kind)), "{kind} {what}: {text}");
        }
    }
}

#[test]
fn each_hold_kind_the_tick_makes_names_itself_once_in_tick_output_queue_json_and_status() {
    for kind in ["after", "touches", "slots"] {
        let w = World::new(&format!("tick-{kind}"));
        held_by_run(&w, kind);
        let out = w.tick();
        let line = out.iter().find(|l| l.starts_with("waiting k:")).unwrap();
        assert!(line.starts_with(&format!("waiting k: {kind}: ")), "{line}");
        let queue = w.read("p/queue.json");
        let status = w.status();
        for (what, text) in [
            ("tick", line.as_str()),
            ("queue.json", &queue),
            ("status", &status),
        ] {
            assert!(!text.contains(&twice(kind)), "{kind} {what}: {text}");
        }
        let Value::Arr(q) = parse(&queue).unwrap() else {
            panic!("{queue}")
        };
        let b = q[0].get("blocker").cloned().unwrap();
        assert_eq!(b.get("kind").and_then(Value::as_str), Some(kind));
    }
}

#[test]
fn a_waiting_line_names_the_kind_once_for_every_hold_text() {
    let texts = [
        ("after", "after a, which has not merged (failed)", "waiting k: after: after a, which has not merged (failed)"),
        ("touches", "touches: crates/** overlaps crates/** of b in r", "waiting k: touches: crates/** overlaps crates/** of b in r"),
        ("slots", "3 workers run", "waiting k: slots: 3 workers run"),
        ("drift", "drift: origin/main changed its paths since base b0b0b0b0b0b0: 1 file changed", "waiting k: drift: origin/main changed its paths since base b0b0b0b0b0b0: 1 file changed"),
        ("main", "main red at abc1234; fix-main-r-abc1234 first", "waiting k: main: main red at abc1234; fix-main-r-abc1234 first"),
    ];
    for (kind, text, want) in texts {
        let e = Entry {
            project: "p".into(),
            key: "k".into(),
            priority: 0,
            queued_at: "2025-12-02T00:00:00Z".into(),
            kind: kind.into(),
            text: text.into(),
            rank: None,
        };
        assert_eq!(Step::Waiting(e).to_string(), want);
    }
}

#[test]
fn the_loop_goes_on_while_a_queued_card_can_start_but_not_for_one_held_on_after() {
    let w = World::new("more");
    w.card("a", "after: gone\n");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "hold": "after", "reason": "after gone, which has not merged (no worker yet); run it again once it merges", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    assert!(!w.engine().watch_more("p").unwrap());
    w.card("b", "");
    w.record(
        "b",
        r#"{"key": "b", "repo": "r", "status": "queued", "hold": "slots", "reason": "3 workers run; run it again when one finishes", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    assert!(w.engine().watch_more("p").unwrap());
}

#[test]
fn the_loop_ends_when_every_queued_card_waits_on_a_person() {
    let w = World::new("person");
    for (key, hold) in [("a", "after"), ("b", "waits_owner"), ("c", "start")] {
        w.card(key, "");
        w.record(
            key,
            &format!(r#"{{"key": "{key}", "repo": "r", "status": "queued", "hold": "{hold}", "reason": "r", "queued_at": "2025-12-02T00:00:00Z"}}"#),
        );
    }
    assert!(!w.engine().watch_more("p").unwrap());
}

extern "C" {
    fn getsid(pid: i32) -> i32;
    fn kill(pid: i32, sig: i32) -> i32;
}

static EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

fn squad_that_prints_two_lines_then_sleeps() -> &'static std::path::Path {
    EXE.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("squad-watcher-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let f = d.join("squad");
        fs::write(
            &f,
            "#!/bin/sh\necho \"out $2 $3\"\necho \"err $2\" >&2\nexec sleep 30\n",
        )
        .unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        f
    })
}

fn watch_ops(name: &str) -> squad_adapters::ops::SystemOps {
    let root = std::env::temp_dir().join(format!("squad-watcher-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("state/p")).unwrap();
    squad_adapters::ops::SystemOps {
        state: root.join("state"),
        root,
    }
}

struct KilledOnDrop(u32);

impl Drop for KilledOnDrop {
    fn drop(&mut self) {
        let pid = self.0 as i32;
        unsafe { kill(pid, 9) };
        for _ in 0..200 {
            if unsafe { kill(pid, 0) } != 0 {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

fn start(ops: &squad_adapters::ops::SystemOps) -> Option<KilledOnDrop> {
    ops.watcher_of("p", squad_that_prints_two_lines_then_sleeps())
        .map(KilledOnDrop)
}

fn log_with(f: &std::path::Path, want: usize) -> String {
    for _ in 0..100 {
        let t = fs::read_to_string(f).unwrap_or_default();
        if t.lines().count() >= want {
            return t;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    fs::read_to_string(f).unwrap_or_default()
}

#[test]
fn the_watcher_appends_its_stdout_and_stderr_to_the_watch_log_and_makes_the_logs_folder() {
    let ops = watch_ops("log");
    let log = ops.state.join("p/logs/watch.log");
    assert!(!log.parent().unwrap().exists());
    let first = start(&ops).expect("a watcher starts");
    let t = log_with(&log, 2);
    drop(first);
    assert!(t.contains("out p --loop\n"), "{t:?}");
    assert!(t.contains("err p\n"), "{t:?}");
    fs::remove_file(ops.state.join("p/watch.pid")).unwrap();
    let _second = start(&ops).expect("a second watcher starts");
    let t = log_with(&log, 4);
    assert_eq!(t.matches("out p --loop\n").count(), 2, "{t:?}");
    assert_eq!(t.matches("err p\n").count(), 2, "{t:?}");
}

#[test]
fn the_watcher_is_a_session_leader_so_the_callers_hang_up_does_not_stop_it() {
    let ops = watch_ops("session");
    let w = start(&ops).expect("a watcher starts");
    assert_eq!(unsafe { getsid(w.0 as i32) }, w.0 as i32);
}

#[test]
fn a_watcher_whose_pid_file_names_a_live_pid_starts_nothing() {
    let ops = watch_ops("live");
    fs::write(
        ops.state.join("p/watch.pid"),
        format!("{}\n", std::process::id()),
    )
    .unwrap();
    assert_eq!(ops.watcher("p"), None);
    assert!(start(&ops).is_none());
    assert!(!ops.state.join("p/logs").exists());
}

#[test]
fn an_unwritable_watch_log_still_starts_the_watcher_and_returns_its_pid() {
    let ops = watch_ops("nolog");
    fs::write(ops.state.join("p/logs"), "a file, not a folder").unwrap();
    let w = start(&ops).expect("a watcher starts without its log");
    assert!(unsafe { getsid(w.0 as i32) } > 0);
    let had = fs::read_to_string(ops.state.join("p/watch.pid")).unwrap();
    assert_eq!(had, format!("{}\n", w.0));
    let left = fs::read_to_string(ops.state.join("p/logs")).unwrap();
    assert_eq!(left, "a file, not a folder");
    assert_eq!(fs::read_dir(ops.state.join("p")).unwrap().count(), 2);
}

#[test]
fn a_usage_limit_on_one_card_holds_every_queued_card_of_the_project_until_the_reset() {
    let w = World::new("limit-project");
    w.card("a", "");
    w.card("b", "");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "hold": "limit", "until": "2025-12-02T22:00:00Z", "reason": "the usage limit before any work; it starts again after 2025-12-02T22:00:00Z", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    w.record(
        "b",
        r#"{"key": "b", "repo": "r", "status": "queued", "queued_at": "2025-12-02T00:01:00Z"}"#,
    );

    let out = w.tick();

    assert!(
        w.launch.0.borrow().is_empty(),
        "no card starts before the reset: {out:?}"
    );
    assert!(
        out.iter()
            .any(|l| l.starts_with("waiting b: limit:") && l.contains("2025-12-02T22:00:00Z")),
        "{out:?}"
    );
    let rec = parse(&w.read("p/workers/b.json")).unwrap();
    assert_eq!(rec.get("hold").and_then(Value::as_str), Some("limit"));
}

#[test]
fn a_usage_limit_that_has_reset_holds_no_other_card() {
    let w = World::new("limit-reset");
    w.card("b", "");
    w.card("a", "");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "hold": "limit", "until": "2025-12-01T00:00:00Z", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    w.record(
        "b",
        r#"{"key": "b", "repo": "r", "status": "queued", "queued_at": "2025-12-02T00:01:00Z"}"#,
    );
    let out = w.tick();
    assert!(w.launch.0.borrow().contains(&"b".to_string()), "{out:?}");
}

#[test]
fn no_worker_starts_while_claude_is_logged_out_and_the_owner_gets_one_ask() {
    let mut w = World::new("login");
    w.launch.1 = Some("claude is not logged in on this machine; run `claude /login`".into());
    builtin_worker(&w);
    for k in ["a", "b"] {
        w.card(k, "");
        w.record(
            k,
            &format!(r#"{{"key": "{k}", "repo": "r", "status": "queued", "queued_at": "2025-12-02T00:00:00Z"}}"#),
        );
    }

    let out = w.tick();
    let again = w.tick();

    assert!(w.launch.0.borrow().is_empty(), "{out:?}");
    assert_eq!(
        *w.launch.2.borrow(),
        2,
        "one login check per pass, not one per card"
    );
    for k in ["a", "b"] {
        assert!(
            out.iter()
                .any(|l| l.starts_with(&format!("waiting {k}: login:"))),
            "{out:?}"
        );
    }
    assert!(again.iter().all(|l| l.starts_with("waiting")), "{again:?}");
    let asks: Vec<String> = w
        .read("needs-you.jsonl")
        .lines()
        .filter(|l| l.contains("\"kind\": \"login\""))
        .map(String::from)
        .collect();
    assert_eq!(asks.len(), 1, "one ask over two passes: {asks:?}");
    assert!(asks[0].contains("claude /login"), "{}", asks[0]);
}

#[test]
fn a_logged_in_claude_lets_the_card_start_without_an_ask() {
    let w = World::new("login-ok");
    builtin_worker(&w);
    w.card("a", "");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    let out = w.tick();
    assert_eq!(*w.launch.0.borrow(), ["a"], "{out:?}");
    assert!(!w.read("needs-you.jsonl").contains("login"));
}

fn builtin_worker(w: &World) {
    fs::write(
        w.dir.join("p/applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [\"{squad}\", work, \"{project}\", \"{key}\"]\n",
    )
    .unwrap();
}

#[test]
fn a_worker_that_is_not_squad_work_is_not_held_on_claude_s_login() {
    let mut w = World::new("login-other");
    w.launch.1 = Some("claude is not logged in on this machine; run `claude /login`".into());
    w.card("a", "");
    w.record(
        "a",
        r#"{"key": "a", "repo": "r", "status": "queued", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    let out = w.tick();
    assert_eq!(*w.launch.0.borrow(), ["a"], "{out:?}");
    assert_eq!(*w.launch.2.borrow(), 0, "no login check for another worker");
}

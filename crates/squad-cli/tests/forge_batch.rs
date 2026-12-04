use squad_adapters::{AdapterForge, FileStore, FORGE_TIMEOUT};
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::forge::{forge_budget, FORGE_BUDGET};
use squad_core::json::{parse, Value};
use squad_core::queue::{Forge, Host, Launch, Load};
use squad_core::{Clock, Engine};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const T0: f64 = 1_764_700_000.0;
const PR: &str = "https://forge.example/r/pull/";

const FAKE_FORGE: &str = r#"#!/bin/sh
d=$(dirname "$0")
req=$(cat)
printf '%s\n' "$req" >> "$d/requests.log"
case "$req" in
*'"op": "mr-states"'*)
  if [ -f "$d/old" ]; then echo '{"error": "no op mr-states for role Forge here"}'; exit 2; fi
  cat "$d/batch.json"; exit 0 ;;
*'"op": "mr-state"'*)
  url=${req##*'"url": "'}; url=${url%%'"'*}; n=${url##*/}
  cat "$d/state-$n" 2>/dev/null || echo '{"state": null}'; exit 0 ;;
esac
exit 2
"#;

struct At(Cell<f64>);

impl Clock for At {
    fn now(&self) -> f64 {
        self.0.get()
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

#[derive(Default)]
struct Starts(RefCell<Vec<String>>);

impl Launch for Starts {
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
        self.0.borrow_mut().push(key.into());
        Ok(4300)
    }
    fn alive(&self, _pid: i64) -> bool {
        true
    }
    fn kill(&self, _pid: i64) {}
}

struct Quiet;

impl Ops for Quiet {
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
    clock: At,
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-forge-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        put(&dir, "p/SQUAD.md", "# squad: p\n\nrepos: r\n");
        put(
            &dir,
            "p/applied/squad.yaml",
            "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/worker, \"{key}\"]\n",
        );
        fs::create_dir_all(dir.join("p/workers")).unwrap();
        put(&dir, "fake/forge", FAKE_FORGE);
        fs::set_permissions(dir.join("fake/forge"), fs::Permissions::from_mode(0o755)).unwrap();
        World {
            dir,
            launch: Starts::default(),
            machine: Machine::default(),
            clock: At(Cell::new(T0)),
        }
    }

    fn put(&self, rel: &str, text: &str) {
        put(&self.dir, rel, text);
    }

    fn waits_on(&self, key: &str, n: u32) {
        self.put(
            &format!("p/workers/{key}.json"),
            &format!(r#"{{"key": "{key}", "repo": "r", "status": "waits_owner", "mr_url": "{PR}{n}", "attempt": 1}}"#),
        );
    }

    fn answers(&self, batch: &str) {
        self.put("fake/batch.json", batch);
    }

    fn requests(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.join("fake/requests.log"))
            .unwrap_or_default()
            .lines()
            .map(|l| parse(l).unwrap())
            .collect()
    }

    fn status(&self, key: &str) -> String {
        let w = parse(&fs::read_to_string(self.dir.join(format!("p/workers/{key}.json"))).unwrap())
            .unwrap();
        w.get("status").and_then(Value::as_str).unwrap_or("").into()
    }

    fn forge(&self) -> AdapterForge {
        AdapterForge {
            root: self.dir.clone(),
            command: Some(self.dir.join("fake/forge").to_string_lossy().into_owned()),
            timeout: FORGE_TIMEOUT,
        }
    }

    fn engine(&self) -> Engine<FileStore, &At> {
        Engine {
            store: FileStore::new(&self.dir),
            clock: &self.clock,
            yaml: squad_adapters::yaml::node,
        }
    }

    fn pass_with(&self, forge: &dyn Forge) -> Vec<String> {
        let host = Host {
            load: &Idle,
            forge,
            launch: &self.launch,
            load_max: None,
            machine: &self.machine,
        };
        self.engine()
            .watch_pass("p", &host, &Quiet, Value::Null)
            .unwrap()
    }

    fn pass(&self) -> Vec<String> {
        self.pass_with(&self.forge())
    }
}

impl Clock for &At {
    fn now(&self) -> f64 {
        self.0.get()
    }
}

fn op(v: &Value) -> &str {
    v.get("op").and_then(Value::as_str).unwrap_or("")
}

fn urls(v: &Value) -> Vec<String> {
    match v.get("urls") {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => vec![],
    }
}

fn after_card(w: &World) {
    w.put(
        "p/cards/next.md",
        "---\ntitle: next\nrepo: r\nafter: shipped\n---\nbody\n",
    );
    w.put(
        "p/workers/next.json",
        r#"{"key": "next", "repo": "r", "status": "queued", "hold": "after", "reason": "after shipped, which has not merged (waits_owner)", "queued_at": "2025-12-02T00:00:00Z"}"#,
    );
    w.put(
        "p/cards/shipped.md",
        "---\ntitle: shipped\nrepo: r\n---\nbody\n",
    );
    w.put(
        "p/workers/shipped.json",
        r#"{"key": "shipped", "repo": "r", "status": "stopped", "task_id": "t-shipped"}"#,
    );
    w.put(
        "runs/t-shipped/SHIPPED.json",
        &format!(r#"{{"mr_url": "{PR}3"}}"#),
    );
}

fn has(out: &[String], start: &str) -> usize {
    out.iter().filter(|l| l.starts_with(start)).count()
}

#[test]
fn one_pass_sends_one_mr_states_request_and_applies_every_answer() {
    let w = World::new("batch");
    w.waits_on("merged", 1);
    w.waits_on("closed", 2);
    w.waits_on("open", 4);
    after_card(&w);
    w.answers(&format!(
        r#"{{"states": {{"{PR}1": "merged", "{PR}2": "closed", "{PR}3": "merged", "{PR}4": "open"}}}}"#
    ));

    let out = w.pass();

    let reqs = w.requests();
    assert_eq!(reqs.len(), 1, "one forge request per pass: {reqs:?}");
    assert_eq!(op(&reqs[0]), "mr-states");
    assert!(
        reqs[0].get("cwd").is_none(),
        "the urls can name several repos, so the batch names no one repo: {reqs:?}"
    );
    let mut sent = urls(&reqs[0]);
    sent.sort();
    assert_eq!(
        sent,
        (1..=4).map(|n| format!("{PR}{n}")).collect::<Vec<_>>()
    );
    assert_eq!(w.status("merged"), "done");
    assert_eq!(w.status("closed"), "stopped");
    assert_eq!(w.status("open"), "waits_owner");
    assert_eq!(
        *w.launch.0.borrow(),
        ["next"],
        "the tick's after: check read the pass's answer: {out:?}"
    );
    assert!(
        out.contains(&"forge: requests this pass: 1; this hour: 1 of 60".to_string()),
        "{out:?}"
    );
}

#[test]
fn the_tick_sends_no_forge_request_of_its_own_and_reads_the_pass_answers() {
    let w = World::new("tick-reads");
    after_card(&w);
    w.answers(&format!(r#"{{"states": {{"{PR}3": "open"}}}}"#));

    let out = w.pass();

    assert_eq!(w.requests().len(), 1, "{:?}", w.requests());
    assert!(w.launch.0.borrow().is_empty(), "{out:?}");
    assert!(
        out.iter().any(|l| l.starts_with("waiting next: after:")),
        "{out:?}"
    );
}

#[test]
fn a_pass_with_nothing_to_ask_sends_nothing_and_writes_no_forge_file() {
    let w = World::new("nothing");
    w.put(
        "p/workers/done.json",
        r#"{"key": "done", "repo": "r", "status": "done", "mr_url": "u"}"#,
    );

    let out = w.pass();

    assert!(w.requests().is_empty());
    assert_eq!(has(&out, "forge:"), 0, "{out:?}");
    assert!(!w.dir.join("p/forge.json").exists());
}

#[test]
fn a_rate_limit_answer_stops_forge_requests_until_its_reset_without_retry_and_is_logged_once() {
    let w = World::new("rate-limit");
    w.waits_on("a", 1);
    let reset = T0 + 600.0;
    w.answers(&format!(r#"{{"error": "rate-limit", "reset": {reset}}}"#));

    let first = w.pass();
    w.clock.0.set(T0 + 60.0);
    let second = w.pass();
    w.clock.0.set(T0 + 599.0);
    let third = w.pass();

    assert_eq!(
        w.requests().len(),
        1,
        "no retry, no request before the reset"
    );
    assert!(
        first.contains(&format!(
            "forge: rate-limited until {}; no forge request before then",
            squad_core::iso(reset)
        )),
        "{first:?}"
    );
    assert_eq!(
        has(&second, "forge:") + has(&third, "forge:"),
        0,
        "{second:?} {third:?}"
    );
    assert_eq!(w.status("a"), "waits_owner");

    w.answers(&format!(r#"{{"states": {{"{PR}1": "merged"}}}}"#));
    w.clock.0.set(reset);
    w.pass();
    assert_eq!(w.requests().len(), 2, "requests resume at the reset");
    assert_eq!(w.status("a"), "done");
}

#[test]
fn the_budget_holds_and_its_spent_line_comes_once_per_hour() {
    let w = World::new("budget");
    w.waits_on("a", 1);
    w.answers(&format!(r#"{{"states": {{"{PR}1": "open"}}}}"#));
    let engine = w.engine();
    let forge = w.forge();

    let lines = |budget| engine.forge_pass("p", &forge, budget).unwrap().1;
    assert_eq!(
        lines(2),
        ["forge: requests this pass: 1; this hour: 1 of 2"]
    );
    assert_eq!(
        lines(2),
        ["forge: requests this pass: 1; this hour: 2 of 2"]
    );
    let spent = format!("forge: budget spent until {}", squad_core::iso(T0 + 3600.0));
    assert_eq!(lines(2), [spent.as_str()]);
    assert!(lines(2).is_empty(), "the spent line comes once");
    assert_eq!(w.requests().len(), 2);

    w.clock.0.set(T0 + 3600.0);
    assert_eq!(
        lines(2),
        ["forge: requests this pass: 1; this hour: 1 of 2"]
    );
    assert_eq!(w.requests().len(), 3, "a new hour has a new budget");
}

#[test]
fn the_budget_is_60_unless_squad_forge_budget_sets_it() {
    assert_eq!(FORGE_BUDGET, 60);
    assert_eq!(forge_budget(None), 60);
    assert_eq!(forge_budget(Some("5".into())), 5);
    assert_eq!(forge_budget(Some("lots".into())), 60);
}

#[test]
fn an_adapter_without_mr_states_gets_one_mr_state_per_url_each_counted() {
    let w = World::new("old-adapter");
    w.put("fake/old", "");
    w.waits_on("merged", 1);
    w.waits_on("closed", 2);
    w.put("fake/state-1", r#"{"state": "merged"}"#);
    w.put("fake/state-2", r#"{"state": "closed"}"#);

    let out = w.pass();

    let ops: Vec<String> = w.requests().iter().map(|r| op(r).to_string()).collect();
    assert_eq!(ops, ["mr-states", "mr-state", "mr-state"]);
    assert_eq!(w.status("merged"), "done");
    assert_eq!(w.status("closed"), "stopped");
    assert!(
        out.contains(&"forge: requests this pass: 2; this hour: 2 of 60".to_string()),
        "{out:?}"
    );
}

fn squad(root: &Path, budget: &str) -> Vec<String> {
    let o = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["watch", "p"])
        .current_dir(root)
        .env("HOME", root)
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("TZ", "UTC")
        .env("SQUAD_NOW", "2026-12-04T12:00:00Z")
        .env("SQUAD_FORGE_BUDGET", budget)
        .env("SQUAD_FORGE_COMMAND", root.join("fake/forge"))
        .env_remove("SQUAD_PROJECT")
        .env_remove("SQUAD_KEY")
        .env_remove("SQUAD_MACHINE")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(String::from)
        .collect()
}

#[test]
fn squad_forge_budget_caps_the_watch_and_the_old_adapter_fallback_counts_in_it() {
    let w = World::new("cli-budget");
    let root = w.dir.join("ws");
    put(
        &root,
        ".claude/squad/p/SQUAD.md",
        "# squad: p\n\nrepos: r\n",
    );
    put(&root, "fake/forge", FAKE_FORGE);
    fs::set_permissions(root.join("fake/forge"), fs::Permissions::from_mode(0o755)).unwrap();
    put(&root, "fake/old", "");
    for n in 1..=3 {
        put(
            &root,
            &format!(".claude/squad/p/workers/w{n}.json"),
            &format!(
                r#"{{"key": "w{n}", "repo": "r", "status": "waits_owner", "mr_url": "{PR}{n}", "attempt": 1}}"#
            ),
        );
    }
    let log = || {
        fs::read_to_string(root.join("fake/requests.log"))
            .unwrap_or_default()
            .lines()
            .count()
    };

    let first = squad(&root, "2");
    let second = squad(&root, "2");
    let third = squad(&root, "2");

    assert_eq!(
        log(),
        1 + 2,
        "the unknown-op answer and two mr-state; the spent budget sends nothing"
    );
    assert!(
        first.contains(&"forge: requests this pass: 2; this hour: 2 of 2".to_string()),
        "{first:?}"
    );
    assert!(
        second.contains(&"forge: budget spent until 2026-12-04T13:00:00Z".to_string()),
        "{second:?}"
    );
    assert_eq!(has(&third, "forge:"), 0, "{third:?}");
}

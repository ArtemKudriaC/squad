use squad_adapters::FileStore;
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
use squad_core::owner::{Desk, Resume};
use squad_core::queue::{Forge, Host, Launch, Load};
use squad_core::{Clock, Engine};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const T0: f64 = 1_764_900_000.0;
const DAY: f64 = 86_400.0;
const PR: &str = "https://forge.example/r/pull/";

struct At(Cell<f64>);

impl Clock for &At {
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

#[derive(Default)]
struct StatePerUrl(HashMap<String, String>);

impl Forge for StatePerUrl {
    fn mr_state(&self, _repo: &str, url: &str) -> Option<String> {
        self.0.get(url).cloned()
    }
    fn shipped_mr(&self, _task_id: &str) -> Option<String> {
        None
    }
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

struct NoDesk;

impl Desk for NoDesk {
    fn runs(&self) -> Vec<String> {
        vec![]
    }
    fn mr_infos(&self, asks: &[(String, String)]) -> Vec<Option<Value>> {
        vec![None; asks.len()]
    }
    fn description(&self, _repo: &str, _url: &str) -> Option<String> {
        None
    }
    fn ready(&self, _repo: &str, _url: &str) -> Result<(), String> {
        Err("no forge".into())
    }
    fn merge(&self, _repo: &str, _url: &str) -> Result<(), String> {
        Err("no forge".into())
    }
    fn close(&self, _repo: &str, _url: &str, _reason: &str) -> Result<(), String> {
        Err("no forge".into())
    }
    fn write(&self, _rel: &str, _text: &str) -> io::Result<()> {
        Err(io::Error::other("no desk"))
    }
    fn resume(&self, _r: &Resume) -> Result<u32, String> {
        Err("no desk".into())
    }
    fn apply_patch(&self, _rel: &str, _diff: &str, _message: &str) -> (String, String) {
        (String::new(), String::new())
    }
    fn session(&self) -> String {
        String::new()
    }
    fn home_repo(&self) -> String {
        String::new()
    }
}

struct World {
    dir: PathBuf,
    launch: Starts,
    machine: Machine,
    clock: At,
    forge: StatePerUrl,
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

impl World {
    fn new(name: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-answer-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for p in ["p", "q"] {
            put(
                &dir,
                &format!("{p}/SQUAD.md"),
                &format!("# squad: {p}\n\nrepos: r\n"),
            );
            put(
                &dir,
                &format!("{p}/applied/squad.yaml"),
                "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/worker, \"{key}\"]\n",
            );
            fs::create_dir_all(dir.join(format!("{p}/workers"))).unwrap();
        }
        World {
            dir,
            launch: Starts::default(),
            machine: Machine::default(),
            clock: At(Cell::new(T0)),
            forge: StatePerUrl::default(),
        }
    }

    fn put(&self, rel: &str, text: &str) {
        put(&self.dir, rel, text);
    }

    fn card(&self, p: &str, key: &str, after: &str) {
        let after = if after.is_empty() {
            String::new()
        } else {
            format!("after: {after}\n")
        };
        self.put(
            &format!("{p}/cards/{key}.md"),
            &format!("---\ntitle: {key}\nrepo: r\n{after}---\nbody\n"),
        );
    }

    fn worker(&self, p: &str, key: &str, status: &str, extra: &str) {
        self.card(p, key, "");
        self.put(
            &format!("{p}/workers/{key}.json"),
            &format!(
                r#"{{"key": "{key}", "repo": "r", "status": "{status}", "attempt": 1{extra}}}"#
            ),
        );
    }

    fn merges(&mut self, p: &str, key: &str, n: u32) {
        self.worker(p, key, "waits_owner", &format!(r#", "mr_url": "{PR}{n}""#));
        self.forge.0.insert(format!("{PR}{n}"), "merged".into());
    }

    fn record(&self, p: &str, key: &str) -> Option<Value> {
        let t = fs::read_to_string(self.dir.join(format!("{p}/workers/{key}.json"))).ok()?;
        parse(&t).ok()
    }

    fn field(&self, p: &str, key: &str, f: &str) -> String {
        self.record(p, key)
            .and_then(|w| w.get(f).and_then(Value::as_str).map(String::from))
            .unwrap_or_default()
    }

    fn status(&self, p: &str, key: &str) -> String {
        self.field(p, key, "status")
    }

    fn events(&self, p: &str, key: &str) -> Vec<Value> {
        fs::read_to_string(self.dir.join(format!("{p}/cards/{key}.events.jsonl")))
            .unwrap_or_default()
            .lines()
            .map(|l| parse(l).unwrap())
            .collect()
    }

    fn questions(&self, p: &str, key: &str) -> Vec<Value> {
        self.events(p, key)
            .into_iter()
            .filter(|e| e.get("schema").and_then(Value::as_str) == Some("decision@1"))
            .collect()
    }

    fn all_questions(&self, p: &str) -> usize {
        fs::read_dir(self.dir.join(format!("{p}/cards")))
            .unwrap()
            .filter_map(Result::ok)
            .filter_map(|e| {
                e.file_name()
                    .to_str()?
                    .strip_suffix(".md")
                    .map(String::from)
            })
            .map(|k| self.questions(p, &k).len())
            .sum()
    }

    fn at(&self, t: f64) {
        self.clock.0.set(t);
    }

    fn pass(&self) -> Vec<String> {
        let host = Host {
            load: &Idle,
            forge: &self.forge,
            launch: &self.launch,
            load_max: None,
            machine: &self.machine,
        };
        let e = Engine {
            store: FileStore::new(&self.dir),
            clock: &self.clock,
            yaml: squad_adapters::yaml::node,
        };
        e.watch_pass("p", &host, &Quiet, Value::Null).unwrap()
    }

    fn decide(&self, id: &str, verb: &str) -> Result<Value, String> {
        let e = Engine {
            store: FileStore::new(&self.dir),
            clock: &self.clock,
            yaml: squad_adapters::yaml::node,
        };
        e.decide(id, verb, "", &NoDesk, &Quiet).map_err(|x| x.0)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

#[test]
fn the_owner_answer_restarts_or_cancels_the_card() {
    let w = World::new("answer");
    w.worker("p", "a", "failed", "");
    w.card("p", "b", "a");
    w.card("p", "o", "");
    w.card("p", "c", "a");

    let early = w.decide("p:orphan-o", "restart");
    assert!(
        early.unwrap_err().contains("no queue item"),
        "no question yet"
    );
    w.pass();
    assert_eq!(w.all_questions("p"), 3);

    let bad = w.decide("p:orphan-o", "approve").unwrap_err();
    assert_eq!(bad, "squad: p:orphan-o takes restart, cancel");

    let r = w.decide("p:orphan-o", "restart").unwrap();
    assert_eq!(str_of(&r, "status"), Some("applied"), "{r:?}");
    assert_eq!(w.status("p", "o"), "queued");
    assert_eq!(w.field("p", "o", "reason"), "restarted by owner");

    w.decide("p:after-b", "cancel").unwrap();
    assert_eq!(w.status("p", "b"), "cancelled");
    let ev = w.events("p", "b");
    let out = ev
        .iter()
        .rfind(|e| str_of(e, "type") == Some("outcome"))
        .expect("an outcome event");
    assert_eq!(str_of(out, "outcome"), Some("cancel"));
    assert_eq!(str_of(out, "actor"), Some("owner"));
    assert!(ev
        .iter()
        .any(|e| str_of(e, "type") == Some("decision") && str_of(e, "id") == Some("p:after-b")));

    let again = w.decide("p:after-b", "cancel").unwrap_err();
    assert!(again.contains("no queue item"), "answered once: {again}");
    assert_eq!(w.status("p", "a"), "failed", "the dead target stays");

    w.at(T0 + DAY + 60.0);
    w.pass();
    assert_eq!(w.questions("p", "o").len(), 1, "restarted: no orphan");
    assert_eq!(w.questions("p", "b").len(), 1, "cancelled: no dead wait");
    assert_eq!(w.questions("p", "c").len(), 1, "c is not answered yet");
}

#[test]
fn a_merge_whose_pass_stopped_before_its_done_record_closes_the_rest_on_the_next_pass() {
    let mut w = World::new("retry");
    w.worker(
        "p",
        "k",
        "cancelled",
        &format!(r#", "reason": "superseded: k-2, {PR}2""#),
    );
    w.worker("p", "k-1", "failed", "");
    w.merges("p", "k-2", 2);

    let out = w.pass();

    assert_eq!(w.status("p", "k-1"), "cancelled", "{out:?}");
    assert_eq!(
        w.field("p", "k-1", "reason"),
        format!("superseded: k-2, {PR}2")
    );
    assert_eq!(w.status("p", "k-2"), "done");
    let closed = w.events("p", "k");
    assert!(
        !closed.iter().any(|e| str_of(e, "type") == Some("outcome")),
        "a card closed before is not closed again: {closed:?}"
    );
}

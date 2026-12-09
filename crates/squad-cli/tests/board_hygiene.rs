use squad_adapters::FileStore;
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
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
        let dir = std::env::temp_dir().join(format!("squad-hygiene-{}-{name}", std::process::id()));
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

    fn answer(&self, id: &str) {
        let ts = squad_core::iso(self.clock.0.get());
        let row = format!(
            "{{\"ts\": \"{ts}\", \"id\": \"{id}\", \"verb\": \"cancel\", \"feedback\": \"\", \"kind\": \"card\", \"project\": \"p\", \"status\": \"applied\", \"message\": \"\"}}\n"
        );
        let f = self.dir.join("decisions.jsonl");
        let had = fs::read_to_string(&f).unwrap_or_default();
        fs::write(f, had + &row).unwrap();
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
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn arr(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => vec![],
    }
}

fn str_of<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

#[test]
fn case1_a_merged_replacement_closes_the_failed_unmet_stopped_and_waiting_cards_it_replaced() {
    let mut w = World::new("closes");
    w.worker("p", "k", "failed", "");
    w.worker("p", "k-1", "stopped", "");
    w.worker("p", "k-2", "unmet", "");
    w.card("p", "k-4", "");
    w.worker("p", "k-5", "failed", "");
    w.worker("p", "kx", "failed", "");
    w.worker("p", "k-x", "failed", "");
    w.merges("p", "k-3", 3);
    w.card("p", "w", "");
    w.merges("p", "w-2", 7);

    let out = w.pass();

    assert_eq!(w.status("p", "k-3"), "done", "{out:?}");
    let why = format!("superseded: k-3, {PR}3");
    for k in ["k", "k-1", "k-2"] {
        assert_eq!(w.status("p", k), "cancelled", "{k}: {out:?}");
        assert_eq!(w.field("p", k, "reason"), why, "{k}");
        let ev = w.events("p", k);
        let last = ev
            .iter()
            .rfind(|e| str_of(e, "type") == Some("outcome"))
            .expect("an outcome event");
        assert_eq!(str_of(last, "outcome"), Some("cancel"));
        assert_eq!(str_of(last, "actor"), Some("squad"));
        assert_eq!(str_of(last, "text"), Some(why.as_str()));
        assert!(out.contains(&format!("{k}: cancelled, {why}")), "{out:?}");
    }
    assert_eq!(
        w.status("p", "w"),
        "cancelled",
        "a waiting card with no record"
    );
    assert_eq!(
        w.field("p", "w", "reason"),
        format!("superseded: w-2, {PR}7")
    );
    for k in ["k-5", "kx", "k-x"] {
        assert_eq!(w.status("p", k), "failed", "{k} is no older sibling");
    }
    assert!(w.record("p", "k-4").is_none(), "k-4 is newer than k-3");
}

#[test]
fn case2_a_running_card_or_one_with_an_open_merge_request_is_not_closed() {
    let mut w = World::new("open");
    w.worker("p", "k", "running", r#", "pid": 1"#);
    w.worker("p", "k-1", "failed", &format!(r#", "mr_url": "{PR}9""#));
    w.forge.0.insert(format!("{PR}9"), "opened".into());
    w.worker("p", "k-2", "stopped", &format!(r#", "mr_url": "{PR}8""#));
    w.merges("p", "k-3", 3);

    let out = w.pass();

    assert_eq!(w.status("p", "k-3"), "done", "{out:?}");
    assert_eq!(w.status("p", "k"), "running");
    assert_eq!(w.status("p", "k-1"), "failed");
    assert_eq!(
        w.status("p", "k-2"),
        "stopped",
        "an unknown forge state counts as open"
    );
}

#[test]
fn case3_a_merged_card_with_no_original_and_no_sibling_closes_nothing() {
    let mut w = World::new("alone");
    w.worker("p", "other", "failed", "");
    w.merges("p", "solo-2", 2);

    let out = w.pass();

    assert_eq!(w.status("p", "solo-2"), "done");
    assert!(w.record("p", "solo").is_none());
    assert_eq!(w.status("p", "other"), "failed");
    assert!(!out.iter().any(|l| l.contains("superseded")), "{out:?}");
}

#[test]
fn case4_a_base_key_that_belongs_to_another_project_is_not_touched() {
    let mut w = World::new("project");
    w.worker("q", "k", "failed", "");
    w.merges("p", "k-2", 2);

    w.pass();

    assert_eq!(w.status("p", "k-2"), "done");
    assert_eq!(w.status("q", "k"), "failed");
    assert!(w.events("q", "k").is_empty());
}

#[test]
fn case5_a_dead_wait_is_asked_once_a_day_and_again_only_after_the_answer() {
    let w = World::new("daily");
    w.worker("p", "a", "failed", "");
    w.worker("p", "z", "cancelled", "");
    w.card("p", "b", "a");
    w.card("p", "c", "z");
    w.put(
        "p/workers/c.json",
        r#"{"key": "c", "repo": "r", "status": "queued", "hold": "after", "queued_at": "2026-12-01T00:00:00Z"}"#,
    );
    w.worker("p", "live", "running", r#", "pid": 1"#);
    w.card("p", "d", "live");

    w.pass();

    assert_eq!(w.questions("p", "b").len(), 1);
    assert_eq!(w.questions("p", "c").len(), 1);
    assert!(w.questions("p", "d").is_empty(), "d waits on a live card");
    assert!(
        w.questions("p", "a").is_empty(),
        "a failed card has a record: no orphan"
    );
    assert_eq!(w.all_questions("p"), 2);

    w.at(T0 + 3600.0);
    w.answer("p:after-b");
    w.pass();
    assert_eq!(w.all_questions("p"), 2, "one pass a day");

    w.at(T0 + DAY + 60.0);
    w.pass();
    assert_eq!(
        w.questions("p", "b").len(),
        2,
        "answered and still dead: asked again"
    );
    assert_eq!(
        w.questions("p", "c").len(),
        1,
        "not answered: not asked again"
    );

    w.at(T0 + 2.0 * DAY + 120.0);
    w.answer("p:after-b");
    w.worker("p", "a", "done", "");
    w.put(
        "p/workers/b.json",
        r#"{"key": "b", "repo": "r", "status": "queued", "queued_at": "2026-12-01T00:00:00Z"}"#,
    );
    w.at(T0 + 3.0 * DAY + 180.0);
    w.pass();
    assert_eq!(
        w.questions("p", "b").len(),
        2,
        "the state did not come back"
    );
}

#[test]
fn case6_the_watch_never_restarts_or_cancels_an_orphan_or_a_dead_wait() {
    let w = World::new("hands-off");
    w.worker("p", "a", "failed", "");
    w.card("p", "b", "a");
    w.card("p", "o", "");
    w.card("p", "c", "a");
    w.put(
        "p/workers/c.json",
        r#"{"key": "c", "repo": "r", "status": "queued", "hold": "after", "queued_at": "2026-12-01T00:00:00Z"}"#,
    );

    for day in 0..3 {
        w.at(T0 + day as f64 * DAY);
        w.pass();
    }

    assert_eq!(w.status("p", "a"), "failed");
    assert!(w.record("p", "b").is_none());
    assert!(w.record("p", "o").is_none());
    assert_eq!(w.status("p", "c"), "queued");
    assert!(w.launch.0.borrow().is_empty());
    assert_eq!(w.questions("p", "o").len(), 1);
    assert_eq!(w.questions("p", "b").len(), 1);
}

#[test]
fn case7_an_orphan_and_the_three_cards_waiting_on_it_get_one_question_that_names_them_and_no_action(
) {
    let w = World::new("feed");
    let orphan = "squad-needs-you-feed";
    let waits = [
        "squad-chief-rules",
        "squad-chief-dispatcher",
        "squad-owner-answer-routing",
    ];
    w.card("p", orphan, "");
    for k in waits {
        w.card("p", k, orphan);
    }

    w.pass();

    let q = w.questions("p", orphan);
    assert_eq!(q.len(), 1, "{q:?}");
    let data = q[0].get("data").unwrap();
    assert_eq!(str_of(data, "id"), Some(&*format!("p:orphan-{orphan}")));
    assert_eq!(arr(data.get("actions")), ["restart", "cancel"]);
    assert_eq!(arr(q[0].get("mentions")), ["owner"]);
    assert_eq!(str_of(&q[0], "actor"), Some("squad"));
    assert_eq!(
        str_of(&q[0], "text"),
        Some(&*format!(
            "{orphan} is orphaned: the card file has no worker record; 3 cards wait on it: \
             squad-chief-dispatcher, squad-chief-rules, squad-owner-answer-routing. \
             Restart {orphan} or cancel {orphan}?"
        ))
    );
    for k in waits {
        assert!(w.questions("p", k).is_empty(), "{k}: asked about its root");
    }
    assert_eq!(w.all_questions("p"), 1);
    let made: Vec<_> = fs::read_dir(w.dir.join("p/workers")).unwrap().collect();
    assert!(made.is_empty(), "the watch took an action: {made:?}");
    assert!(w.launch.0.borrow().is_empty());
}

#[test]
fn case8_a_dead_wait_question_names_the_card_to_restart_or_cancel() {
    let w = World::new("names");
    w.worker("p", "a", "failed", "");
    w.card("p", "b", "a");

    w.pass();

    let q = w.questions("p", "b");
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(
        str_of(&q[0], "text"),
        Some("b waits after a, which is failed. Restart b or cancel b?")
    );
}

fn withdrawn(w: &World, p: &str, key: &str, id: &str) -> bool {
    w.events(p, key).iter().any(|e| {
        str_of(e, "type") == Some("decision")
            && str_of(e, "id") == Some(id)
            && str_of(e, "verb") == Some("withdrawn")
            && str_of(e, "actor") == Some("squad")
    })
}

fn needs_you_lines(w: &World) -> Vec<String> {
    let e = Engine {
        store: FileStore::new(&w.dir),
        clock: &w.clock,
        yaml: squad_adapters::yaml::node,
    };
    let mut out = Vec::new();
    if let Value::Arr(groups) = e.needs_you().unwrap() {
        for g in groups {
            if let Some(Value::Arr(items)) = g.get("items") {
                for i in items {
                    out.push(format!(
                        "{} {}",
                        str_of(i, "id").unwrap_or(""),
                        str_of(i, "question").unwrap_or("")
                    ));
                }
            }
        }
    }
    out
}

#[test]
fn case9_a_question_that_no_longer_holds_is_withdrawn_and_leaves_needs_you() {
    let w = World::new("withdraw");
    w.card("p", "o", "");
    w.card("p", "x", "o");
    w.put(
        "p/cards/x.events.jsonl",
        "{\"n\": 1, \"ts\": \"2025-12-01T00:00:00Z\", \"thread\": \"x\", \"actor\": \"squad\", \"type\": \"message\", \
         \"text\": \"x waits after o, which is orphaned. Restart it or cancel it?\", \"mentions\": [\"owner\"], \
         \"schema\": \"decision@1\", \"data\": {\"id\": \"p:after-x\", \"actions\": [\"restart\", \"cancel\"]}}\n",
    );

    w.pass();
    assert_eq!(w.questions("p", "o").len(), 1, "the root is asked");
    assert!(
        withdrawn(&w, "p", "x", "p:after-x"),
        "{:?}",
        w.events("p", "x")
    );
    let lines = needs_you_lines(&w);
    assert!(
        lines.iter().any(|l| l.starts_with("thread:p/o ")),
        "{lines:?}"
    );
    assert!(
        !lines.iter().any(|l| l.starts_with("thread:p/x ")),
        "{lines:?}"
    );

    w.at(T0 + 600.0);
    w.put(
        "p/workers/o.json",
        r#"{"key": "o", "repo": "r", "status": "queued", "queued_at": "2026-12-01T00:00:00Z"}"#,
    );
    w.pass();
    assert!(
        withdrawn(&w, "p", "o", "p:orphan-o"),
        "{:?}",
        w.events("p", "o")
    );
    let lines = needs_you_lines(&w);
    assert!(
        !lines.iter().any(|l| l.starts_with("thread:p/o ")),
        "{lines:?}"
    );

    w.at(T0 + DAY + 60.0);
    w.pass();
    assert_eq!(w.questions("p", "o").len(), 1, "queued: not asked again");
    assert_eq!(
        w.questions("p", "x").len(),
        1,
        "x is not asked: its root is queued"
    );
}

#[test]
fn case10_a_needs_you_item_shows_the_open_question_not_the_last_status_line() {
    let w = World::new("shows");
    w.card("p", "o", "");
    w.pass();
    w.at(T0 + 60.0);
    let had = fs::read_to_string(w.dir.join("p/cards/o.events.jsonl")).unwrap();
    w.put(
        "p/cards/o.events.jsonl",
        &format!(
            "{had}{{\"n\": 9, \"ts\": \"2025-12-05T00:01:00Z\", \"thread\": \"o\", \"actor\": \"worker-o\", \
             \"type\": \"state\", \"text\": \"quota reserve reached: runs 4/4\", \"status\": \"queued\"}}\n"
        ),
    );

    let lines = needs_you_lines(&w);
    let o: Vec<_> = lines
        .iter()
        .filter(|l| l.starts_with("thread:p/o "))
        .collect();
    assert_eq!(o.len(), 1, "{lines:?}");
    assert!(
        o[0].ends_with("Restart o or cancel o?"),
        "the item hides the question: {}",
        o[0]
    );
    assert!(!o[0].contains("quota"), "{}", o[0]);
}

#[test]
fn case11_cards_behind_an_orphan_that_waits_on_a_cancelled_card_are_named_in_its_question() {
    let w = World::new("chain");
    w.worker("p", "z", "cancelled", "");
    w.card("p", "o", "z");
    w.card("p", "a", "o");

    w.pass();

    let q = w.questions("p", "o");
    assert_eq!(q.len(), 1, "{q:?}");
    assert_eq!(
        str_of(&q[0], "text"),
        Some("o waits after z, which is cancelled; 1 card waits on it: a. Restart o or cancel o?")
    );
    assert!(w.questions("p", "a").is_empty());
}

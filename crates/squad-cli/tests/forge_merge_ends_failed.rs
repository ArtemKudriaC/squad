use squad_adapters::{AdapterForge, FileStore, FORGE_TIMEOUT};
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::json::{parse, Value};
use squad_core::queue::{Forge, Host, Launch, Load};
use squad_core::{Clock, Engine};
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const T0: f64 = 1_764_700_000.0;
const PR: &str = "https://forge.example/r/pull/";

const FAKE_FORGE: &str = r#"#!/bin/sh
d=$(dirname "$0")
req=$(cat)
printf '%s\n' "$req" >> "$d/requests.log"
case "$req" in
*'"op": "mr-states"'*)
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
        let dir =
            std::env::temp_dir().join(format!("squad-forge-merge-{}-{name}", std::process::id()));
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

const MERGED: &str = "approved by the owner: merged in the forge";
const FIX: &str = "tests/fixtures/forge-merge";

impl World {
    fn record(&self, key: &str, status: &str, mr: Option<u32>) {
        let url = mr.map_or(String::new(), |n| format!(r#", "mr_url": "{PR}{n}""#));
        self.put(
            &format!("p/workers/{key}.json"),
            &format!(
                r#"{{"key": "{key}", "repo": "r", "status": "{status}", "reason": "it failed", "dispatch": "d-{key}", "attempt": 1, "failures": 1, "task_id": "t-{key}"{url}}}"#
            ),
        );
    }

    fn raw(&self, key: &str) -> String {
        fs::read_to_string(self.dir.join(format!("p/workers/{key}.json"))).unwrap()
    }

    fn field(&self, key: &str, name: &str) -> String {
        let w = parse(&self.raw(key)).unwrap();
        w.get(name).and_then(Value::as_str).unwrap_or("").into()
    }

    fn sent(&self) -> Vec<String> {
        let mut all: Vec<String> = self.requests().iter().flat_map(urls).collect();
        all.sort();
        all
    }

    fn decisions(&self) -> Vec<Value> {
        fs::read_to_string(self.dir.join("decisions.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| parse(l).unwrap())
            .collect()
    }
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

fn get<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

#[test]
fn a_merged_failed_unmet_or_verified_record_ends_done_as_a_waits_owner_one_does() {
    let w = World::new("merged");
    w.record("failed", "failed", Some(1));
    w.record("unmet", "unmet", Some(2));
    w.record("verified", "verified", Some(3));
    w.waits_on("waits", 4);
    w.answers(&format!(
        r#"{{"states": {{"{PR}1": "merged", "{PR}2": "merged", "{PR}3": "merged", "{PR}4": "merged"}}}}"#
    ));

    let out = w.pass();

    assert_eq!(w.requests().len(), 1, "one batch: {:?}", w.requests());
    assert_eq!(
        w.sent(),
        (1..=4).map(|n| format!("{PR}{n}")).collect::<Vec<_>>()
    );
    for key in ["failed", "unmet", "verified", "waits"] {
        assert_eq!(w.status(key), "done", "{key}: {out:?}");
        assert_eq!(w.field(key, "reason"), MERGED, "{key}");
        assert!(!w.field(key, "finished").is_empty(), "{key}");
        assert!(
            out.contains(&format!(
                "{key}: merged in the forge, approved by the owner"
            )),
            "{key}: {out:?}"
        );
    }
    let rows = w.decisions();
    assert!(!rows.is_empty(), "{out:?}");
    for d in &rows {
        assert_eq!(get(d, "verb"), "approve");
        assert_eq!(get(d, "kind"), "merge");
        assert_eq!(get(d, "status"), "applied");
        assert_eq!(get(d, "message"), "merged by the owner in the forge");
        assert_eq!(get(d, "project"), "p");
    }
}

#[test]
fn a_closed_open_or_unanswered_merge_request_leaves_a_failed_record_as_it_is() {
    let w = World::new("unchanged");
    w.record("closed", "failed", Some(1));
    w.record("open", "unmet", Some(2));
    w.record("silent", "verified", Some(3));
    w.waits_on("waits", 4);
    w.answers(&format!(
        r#"{{"states": {{"{PR}1": "closed", "{PR}2": "open", "{PR}4": "open"}}}}"#
    ));
    let before: Vec<String> = ["closed", "open", "silent"].map(|k| w.raw(k)).into();

    let out = w.pass();

    assert_eq!(
        w.sent(),
        (1..=4).map(|n| format!("{PR}{n}")).collect::<Vec<_>>()
    );
    let after: Vec<String> = ["closed", "open", "silent"].map(|k| w.raw(k)).into();
    assert_eq!(before, after, "{out:?}");
    assert!(w.decisions().is_empty());
}

#[test]
fn a_record_with_no_mr_url_is_never_sent_to_the_forge() {
    let w = World::new("no-url");
    w.record("bare", "failed", None);
    w.record("unmet", "unmet", None);
    w.waits_on("waits", 4);
    w.answers(&format!(r#"{{"states": {{"{PR}4": "open"}}}}"#));

    w.pass();

    assert_eq!(w.sent(), [format!("{PR}4")]);
    assert_eq!(w.status("bare"), "failed");
    assert_eq!(w.status("unmet"), "unmet");
}

#[test]
fn todays_compaction_diff_check_2_ends_done_and_the_card_after_it_starts() {
    let w = World::new("fixture");
    let key = "compaction-diff-check-2";
    let pr134 = "https://forge.example/app/pull/134";
    let fix = Path::new(env!("CARGO_MANIFEST_DIR")).join(FIX);
    w.put(
        &format!("p/workers/{key}.json"),
        &fs::read_to_string(fix.join(format!("{key}.json"))).unwrap(),
    );
    w.put(
        &format!("p/cards/{key}.events.jsonl"),
        &fs::read_to_string(fix.join(format!("{key}.journal"))).unwrap(),
    );
    w.put(
        &format!("p/cards/{key}.md"),
        "---\ntitle: compaction diff check\nrepo: app\n---\nbody\n",
    );
    w.put(
        "p/cards/next.md",
        &format!("---\ntitle: next\nrepo: r\nafter: {key}\n---\nbody\n"),
    );
    w.put(
        "p/workers/next.json",
        &format!(
            r#"{{"key": "next", "repo": "r", "status": "queued", "hold": "after", "reason": "after {key}, which has not merged (failed)", "queued_at": "2025-12-02T00:00:00Z"}}"#
        ),
    );
    w.record("bare", "failed", None);
    w.record("compaction-diff-check", "failed", None);
    w.answers(&format!(r#"{{"states": {{"{pr134}": "merged"}}}}"#));

    let out = w.pass();

    assert_eq!(w.sent(), [pr134.to_string()]);
    assert_eq!(w.status(key), "done", "{out:?}");
    assert_eq!(w.field(key, "reason"), MERGED);
    assert_eq!(
        w.field(key, "prior_reason"),
        "2026-12-03-app-3: verdict unmet"
    );
    assert_eq!(w.status("bare"), "failed");
    assert_eq!(
        w.status("compaction-diff-check"),
        "cancelled",
        "supersede ran"
    );
    assert_eq!(
        w.field("compaction-diff-check", "reason"),
        format!("superseded: {key}, {pr134}")
    );
    assert_eq!(*w.launch.0.borrow(), ["next"], "{out:?}");
    assert_eq!(w.decisions().len(), 1);
}

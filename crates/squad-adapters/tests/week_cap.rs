use squad_adapters::FileStore;
use squad_core::config::Machine;
use squad_core::queue::{Forge, Host, Launch, Load, Step};
use squad_core::{iso, Clock, Engine};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

const T0: f64 = 1_764_700_000.0;
const DAY: f64 = 86_400.0;
const CAP2: &str = "  starts:\n    perWeek: 2\n";
const AT_CAP: &str = "2 of 2 card runs started in the last 7 days";

struct FakeClock(f64);

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        self.0
    }
    fn sleep(&self, _secs: f64) {}
}

struct FakeLoad;

impl Load for FakeLoad {
    fn load1(&self) -> Option<f64> {
        Some(0.1)
    }
    fn cpus(&self) -> usize {
        4
    }
}

struct FakeForge;

impl Forge for FakeForge {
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
        p: &str,
        key: &str,
        _argv: &[String],
        _env: &[(String, String)],
    ) -> Result<u32, String> {
        self.0.lock().unwrap().push(format!("{p}/{key}"));
        Ok(4242)
    }
    fn alive(&self, _pid: i64) -> bool {
        true
    }
    fn kill(&self, _pid: i64) {}
}

struct World {
    dir: PathBuf,
    launch: FakeLaunch,
    machine: Machine,
}

impl World {
    fn with_spec(name: &str, extra_spec: &str) -> World {
        let dir = std::env::temp_dir().join(format!("squad-week-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("p/cards")).unwrap();
        fs::create_dir_all(dir.join("p/applied")).unwrap();
        let spec = format!("spec:\n  worker:\n    command: [worker]\n{extra_spec}");
        fs::write(
            dir.join("p/applied/squad.yaml"),
            format!("apiVersion: squad/v1\nkind: Squad\n{spec}"),
        )
        .unwrap();
        World {
            dir,
            launch: FakeLaunch::default(),
            machine: Machine::default(),
        }
    }

    fn engine(&self) -> Engine<FileStore, FakeClock> {
        Engine {
            store: FileStore::new(&self.dir),
            clock: FakeClock(T0),
            yaml: squad_adapters::yaml::node,
        }
    }

    fn host(&self) -> Host<'_> {
        Host {
            load: &FakeLoad,
            forge: &FakeForge,
            launch: &self.launch,
            load_max: None,
            machine: &self.machine,
        }
    }

    fn card(&self, key: &str, meta: &str) {
        let extra = if meta.is_empty() {
            String::new()
        } else {
            format!("{meta}\n")
        };
        fs::write(
            self.dir.join(format!("p/cards/{key}.md")),
            format!("---\ntitle: {key}\nrepo: r\n{extra}---\nbody\n"),
        )
        .unwrap();
    }

    fn ran_days_ago(&self, key: &str, days: f64, status: &str) {
        self.card(key, "");
        let f = self.dir.join(format!("p/workers/{key}.json"));
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        let started = iso(T0 - days * DAY);
        let rec =
            format!("{{\"status\": \"{status}\", \"repo\": \"r\", \"started\": \"{started}\"}}");
        fs::write(f, rec).unwrap();
    }

    fn run(&self, key: &str) -> (String, String) {
        outcome(&self.engine().enqueue("p", key, &self.host()).unwrap())
    }
}

fn outcome(step: &Step) -> (String, String) {
    match step {
        Step::Started(k) => (k.clone(), "started".into()),
        Step::Waiting(e) => (e.kind.clone(), e.text.clone()),
        other => panic!("unexpected step: {other:?}"),
    }
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.into(), b.into())
}

#[test]
fn a_project_at_its_weekly_cap_waits_with_kind_week() {
    let w = World::with_spec("at-cap", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    w.ran_days_ago("b", 6.5, "cancelled");
    w.card("k", "");
    assert_eq!(w.run("k"), pair("week", AT_CAP));
    assert!(w.launch.0.lock().unwrap().is_empty());
}

#[test]
fn a_start_older_than_seven_days_does_not_count() {
    let w = World::with_spec("old", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    w.ran_days_ago("b", 7.5, "done");
    w.card("k", "");
    assert_eq!(w.run("k"), pair("k", "started"));
}

#[test]
fn a_fix_main_card_starts_over_the_cap() {
    let w = World::with_spec("fix-main", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    w.ran_days_ago("b", 2.0, "done");
    w.card("fix-main-r-abc", "kind: fix-main");
    assert_eq!(w.run("fix-main-r-abc"), pair("fix-main-r-abc", "started"));
}

#[test]
fn a_cards_own_earlier_start_does_not_count_against_it() {
    let w = World::with_spec("own", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    w.ran_days_ago("k", 0.5, "queued");
    assert_eq!(w.run("k"), pair("k", "started"));
}

#[test]
fn with_no_key_there_is_no_weekly_cap() {
    let w = World::with_spec("none", "");
    for (i, k) in ["a", "b", "c", "d", "e"].iter().enumerate() {
        w.ran_days_ago(k, i as f64, "done");
    }
    w.card("k", "");
    assert_eq!(w.run("k"), pair("k", "started"));
}

#[test]
fn one_tick_counts_the_cards_it_starts() {
    let w = World::with_spec("tick", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    w.card("x", "priority: 1");
    w.card("y", "");
    let q = "[{\"project\": \"p\", \"key\": \"x\", \"priority\": 1, \"queued_at\": \"2025-12-01T00:00:00Z\"}, \
             {\"project\": \"p\", \"key\": \"y\", \"priority\": 0, \"queued_at\": \"2025-12-01T00:00:00Z\"}]";
    fs::write(w.dir.join("p/queue.json"), q).unwrap();
    let steps = w.engine().tick("p", &w.host()).unwrap();
    let got: Vec<(String, String)> = steps.iter().map(outcome).collect();
    assert_eq!(got, vec![pair("x", "started"), pair("week", AT_CAP)]);
}

#[test]
fn the_key_parses_validates_and_shows_in_the_applied_values() {
    let yaml = squad_adapters::yaml::node;
    let text = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n  starts:\n    perWeek: 30\n";
    let cfg = squad_core::config::parse(yaml, text).unwrap();
    assert_eq!(cfg.limits.get("starts.perWeek"), Some(30.0));
    let want = squad_core::applied::number(30.0);
    assert!(squad_core::applied::values(&cfg)
        .iter()
        .any(|(k, v)| k == "starts.perWeek" && *v == want));
    let zero = text.replace("perWeek: 30", "perWeek: 0");
    assert!(squad_core::config::parse(yaml, &zero).is_err());
    let default = squad_core::config::Config::default();
    assert_eq!(default.limits.get("starts.perWeek"), Some(0.0));
}

#[test]
fn a_card_held_by_the_weekly_cap_is_not_an_owner_digest_item() {
    let w = World::with_spec("digest", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    w.ran_days_ago("b", 2.0, "done");
    w.card("k", "");
    assert_eq!(w.run("k"), pair("week", AT_CAP));
    let later = Engine {
        store: FileStore::new(&w.dir),
        clock: FakeClock(T0 + 3.0 * 3600.0),
        yaml: squad_adapters::yaml::node,
    };
    assert!(later.digest("p").is_empty());
}

#[test]
fn a_card_the_engine_just_claimed_counts_before_its_worker_writes_started() {
    let w = World::with_spec("claimed", "  starts:\n    perWeek: 1\n");
    w.card("a", "");
    w.card("b", "");
    assert_eq!(w.run("a"), pair("a", "started"));
    let rec = fs::read_to_string(w.dir.join("p/workers/a.json")).unwrap();
    assert!(!rec.contains("\"started\""), "{rec}");
    assert_eq!(
        w.run("b"),
        pair("week", "1 of 1 card runs started in the last 7 days")
    );
}

#[test]
fn a_restart_counts_at_its_new_claim_not_its_old_start() {
    let w = World::with_spec("restart", CAP2);
    w.ran_days_ago("a", 1.0, "done");
    let f = w.dir.join("p/workers/old.json");
    w.card("old", "");
    let rec = format!(
        "{{\"status\": \"running\", \"repo\": \"r\", \"started\": \"{}\", \"reserved\": \"{}\"}}",
        iso(T0 - 9.0 * DAY),
        iso(T0 - DAY)
    );
    fs::write(f, rec).unwrap();
    w.card("k", "");
    assert_eq!(w.run("k"), pair("week", AT_CAP));
}

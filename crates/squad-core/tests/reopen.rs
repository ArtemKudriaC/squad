use squad_core::cmds::Ops;
use squad_core::config::{ConfigError, Node, Wake};
use squad_core::fence::{self, FenceError};
use squad_core::json::{parse, Value};
use squad_core::{Clock, Engine, Store};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io;

#[derive(Default)]
struct Mem(RefCell<BTreeMap<String, Vec<u8>>>);

impl Store for Mem {
    type Lock = ();
    fn lock(&self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0
            .borrow()
            .get(path)
            .cloned()
            .ok_or(io::ErrorKind::NotFound.into())
    }
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.borrow_mut().insert(path.into(), bytes.to_vec());
        Ok(())
    }
    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        Ok(self.0.borrow_mut().remove(path))
    }
    fn is_dir(&self, path: &str) -> bool {
        let pre = format!("{path}/");
        self.0.borrow().keys().any(|k| k.starts_with(&pre))
    }
    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let pre = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut out: Vec<String> = self
            .0
            .borrow()
            .keys()
            .filter_map(|k| k.strip_prefix(&pre))
            .map(|k| k.split('/').next().unwrap_or(k).to_string())
            .collect();
        out.dedup();
        Ok(out)
    }
}

struct At(f64);

impl Clock for At {
    fn now(&self) -> f64 {
        self.0
    }
}

struct TestOps;

impl Ops for TestOps {
    fn actor(&self) -> String {
        "owner".into()
    }
    fn agent(&self) -> bool {
        false
    }
    fn pid(&self) -> u32 {
        1
    }
    fn shown(&self, rel: &str) -> String {
        rel.into()
    }
    fn alive(&self, _: i64) -> bool {
        false
    }
    fn main_red(&self, _: &str) -> Option<Value> {
        None
    }
    fn drift(&self, _: &str, _: &str, _: &[(String, String)]) -> Result<Option<String>, String> {
        Ok(None)
    }
    fn transcript(&self, _: &str) -> bool {
        false
    }
    fn watcher(&self, _: &str) -> Option<u32> {
        None
    }
    fn listening(&self, _: &str) -> bool {
        false
    }
    fn wake(&self) -> Wake {
        Wake::default()
    }
    fn root_file(&self, _: &str) -> Option<(Vec<u8>, f64)> {
        None
    }
    fn root_append(&self, _: &str, _: &Value) -> io::Result<()> {
        Ok(())
    }
    fn main_health(&self, _: &str, _: &[String]) {}
    fn progress(&self, _: &Value) -> u64 {
        0
    }
    fn ask(&self, _: &str, _: &str, _: &Value, _: &str) -> String {
        String::new()
    }
    fn ship_held(&self, _: &str, _: &str) -> Vec<String> {
        Vec::new()
    }
    fn stop_session(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn not_listening(&self, _: &str) -> String {
        String::new()
    }
}

fn no_yaml(_: &str) -> Result<Node, ConfigError> {
    Ok(Node::Map(Vec::new()))
}

fn setup(worker_json: &str, card_md: &str) -> Engine<Mem, At> {
    let e = Engine {
        store: Mem::default(),
        clock: At(1_764_600_000.0),
        yaml: no_yaml,
    };
    e.store
        .write("app/SQUAD.md", b"# app\n\nrepos: brain\n")
        .unwrap();
    e.store
        .write("app/cards/card.md", card_md.as_bytes())
        .unwrap();
    e.store
        .write("app/workers/card.json", worker_json.as_bytes())
        .unwrap();
    e
}

#[test]
fn reopen_moves_done_to_queued_clears_fields_increments_reopens_and_enqueues() {
    let e = setup(
        r#"{"key":"card","repo":"brain","status":"done","finished":"2026-12-01T00:00:00Z","mr_url":"https://forge.example/mr/1","hold":"main","failures":0}"#,
        "---\nrepo: brain\ntitle: Fix brain\n---\nbody\n",
    );
    let updated = e.reopen("app", "card", "regression", &TestOps).unwrap();
    assert_eq!(
        updated.get("status").and_then(Value::as_str),
        Some("queued")
    );
    assert_eq!(
        updated.get("prior_status").and_then(Value::as_str),
        Some("done")
    );
    assert_eq!(
        updated.get("reason").and_then(Value::as_str),
        Some("regression")
    );
    assert_eq!(updated.get("reopens").and_then(Value::as_f64), Some(1.0));
    assert!(updated.get("finished").is_none());
    assert!(updated.get("mr_url").is_none());
    assert!(updated.get("hold").is_none());

    let q = e.queue("app");
    assert_eq!(q.len(), 1);
    assert_eq!(q[0].key, "card");

    let events = String::from_utf8(e.store.read("app/cards/card.events.jsonl").unwrap()).unwrap();
    let last: Value = parse(events.lines().last().unwrap()).unwrap();
    assert_eq!(last.get("type").and_then(Value::as_str), Some("reopened"));
    assert_eq!(last.get("reopens").and_then(Value::as_f64), Some(1.0));

    let mut done_again = updated.clone();
    done_again.set("status", Value::str("done"));
    done_again.set("finished", Value::str("2026-12-02T00:00:00Z"));
    e.store
        .write(
            "app/workers/card.json",
            squad_core::json::dumps(&done_again, Some(1)).as_bytes(),
        )
        .unwrap();

    let second = e
        .reopen("app", "card", "second regression", &TestOps)
        .unwrap();
    assert_eq!(second.get("reopens").and_then(Value::as_f64), Some(2.0));
}

#[test]
fn reopen_refuses_non_done_and_wontfix_or_rejected_cards() {
    for status in ["cancelled", "running", "queued", "stopped"] {
        let e = setup(
            &format!(
                r#"{{"key":"card","repo":"brain","status":"{status}","reason":"owner rejected"}}"#
            ),
            "---\nrepo: brain\n---\nbody\n",
        );
        let err = e.reopen("app", "card", "regression", &TestOps).unwrap_err();
        assert!(
            !err.0.is_empty(),
            "expected error reopening status {status}"
        );
    }

    for res in ["wontfix", "rejected"] {
        let e = setup(
            r#"{"key":"card","repo":"brain","status":"done"}"#,
            &format!("---\nrepo: brain\nresolution: {res}\n---\nbody\n"),
        );
        let err = e.reopen("app", "card", "regression", &TestOps).unwrap_err();
        assert!(err.0.contains(res), "expected {res} in {}", err.0);
    }
}

#[test]
fn fence_put_still_refuses_done_to_queued() {
    let e = setup(
        r#"{"key":"card","repo":"brain","status":"done"}"#,
        "---\nrepo: brain\n---\nbody\n",
    );
    let mut data = fence::read(&e.store, "app/workers/card.json");
    data.set("status", Value::str("queued"));
    let err = fence::put(&e.store, "app/workers/card.json", data, &[]).unwrap_err();
    match err {
        FenceError::Refused(msg) => assert!(msg.contains("done is final"), "{msg}"),
        FenceError::Io(e) => panic!("unexpected io error: {e}"),
    }
}

use squad_adapters::{lease_hook_output, FileStore};
use squad_core::fence::{moves, FenceError, Want};
use squad_core::json::{dumps, parse, Value};
use squad_core::{Clock, Engine};
use std::fs;
use std::path::{Path, PathBuf};

struct Fixed(f64);

impl Clock for Fixed {
    fn now(&self) -> f64 {
        self.0
    }
}

fn fixture(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/py")
        .join(name);
    fs::read_to_string(p).unwrap()
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-compat-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn engine(dir: &Path, now: f64) -> Engine<FileStore, Fixed> {
    Engine {
        store: FileStore::new(dir),
        clock: Fixed(now),
        yaml: squad_adapters::yaml::node,
    }
}

fn text(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str).map(String::from)
}

#[test]
fn every_move_of_the_status_graph_writes_or_refuses_as_recorded() {
    let rows = parse(&fixture("fence-moves.json")).unwrap();
    let Value::Arr(rows) = rows else { panic!() };
    assert_eq!(rows.len(), 13 * 13);
    let mut allowed = 0;
    for (n, row) in rows.iter().enumerate() {
        let dir = tmp(&format!("move-{n}"));
        let wf = dir.join("p/workers/k.json");
        let start = text(row.get("start"));
        if let Some(s) = &start {
            fs::create_dir_all(wf.parent().unwrap()).unwrap();
            fs::write(&wf, s).unwrap();
        }
        let mut data = start
            .as_deref()
            .map_or(Value::Obj(vec![]), |s| parse(s).unwrap());
        data.set("status", row.get("to").unwrap().clone());
        data.set("note", Value::str("ü"));
        let got = engine(&dir, 0.0).put_worker("p", "k", data, &[]);
        let label = format!("{:?} -> {:?}", row.get("from"), row.get("to"));
        match (got, text(row.get("wrote")), text(row.get("refused"))) {
            (Ok(_), Some(want), None) => {
                assert_eq!(fs::read_to_string(&wf).unwrap(), want, "{label}");
                allowed += 1;
            }
            (Err(FenceError::Refused(why)), None, Some(want)) => {
                assert_eq!(why, want, "{label}");
                assert_eq!(
                    fs::read_to_string(&wf).ok(),
                    start,
                    "{label} wrote on a refusal"
                );
            }
            (got, wrote, refused) => {
                panic!("{label}: got {got:?}, recorded wrote {wrote:?} refused {refused:?}")
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }
    let from: [Option<&str>; 11] = [
        None,
        Some("queued"),
        Some("running"),
        Some("stopping"),
        Some("interrupted"),
        Some("failed"),
        Some("stalled"),
        Some("waits_owner"),
        Some("stopped"),
        Some("needs_owner"),
        Some("done"),
    ];
    let graph: usize = from.iter().map(|f| moves(*f).len()).sum();
    assert!(
        allowed > graph,
        "{allowed} written moves cover the {graph} graph edges and the same-status writes"
    );
}

#[test]
fn compare_and_set_on_expect_matches_the_recording() {
    let Value::Arr(cases) = parse(&fixture("fence-expect.json")).unwrap() else {
        panic!()
    };
    for (n, case) in cases.iter().enumerate() {
        let dir = tmp(&format!("cas-{n}"));
        let wf = dir.join("p/workers/k.json");
        fs::create_dir_all(wf.parent().unwrap()).unwrap();
        let start = text(case.get("start")).unwrap();
        fs::write(&wf, &start).unwrap();
        let Some(Value::Arr(rules)) = case.get("expect") else {
            panic!()
        };
        let keys: Vec<String> = rules
            .iter()
            .map(|r| text(Some(&array(r)[0])).unwrap())
            .collect();
        let expect: Vec<(&str, Want)> = rules
            .iter()
            .zip(&keys)
            .map(|(r, k)| {
                let r = array(r);
                let want = match (&r[1], &r[2]) {
                    (Value::Arr(a), Value::Bool(true)) => Want::AnyOf(a.clone()),
                    (v, _) => Want::Is(v.clone()),
                };
                (k.as_str(), want)
            })
            .collect();
        let got =
            engine(&dir, 0.0).put_worker("p", "k", case.get("data").unwrap().clone(), &expect);
        match (got, text(case.get("wrote")), text(case.get("refused"))) {
            (Ok(_), Some(want), None) => {
                assert_eq!(fs::read_to_string(&wf).unwrap(), want, "case {n}")
            }
            (Err(FenceError::Refused(why)), None, Some(want)) => {
                assert_eq!(why, want, "case {n}");
                assert_eq!(
                    fs::read_to_string(&wf).unwrap(),
                    start,
                    "case {n}: a stale expect wrote"
                );
            }
            (got, wrote, refused) => {
                panic!("case {n}: got {got:?}, recorded wrote {wrote:?} refused {refused:?}")
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}

fn array(v: &Value) -> &[Value] {
    match v {
        Value::Arr(a) => a,
        _ => panic!("not a list: {v:?}"),
    }
}

#[test]
fn a_recorded_record_the_binary_moves_equals_the_recorded_result() {
    let before = fixture("record-before.json");
    assert_eq!(dumps(&parse(&before).unwrap(), Some(1)), before);
    let dir = tmp("record");
    let wf = dir.join("p/workers/k.json");
    fs::create_dir_all(wf.parent().unwrap()).unwrap();
    fs::write(&wf, &before).unwrap();
    let mut data = parse(&fs::read_to_string(&wf).unwrap()).unwrap();
    data.set("status", Value::str("failed"));
    data.set("reason", Value::str("lease lost"));
    let e = engine(&dir, 0.0);
    e.put_worker(
        "p",
        "k",
        data,
        &[("status", Want::Is(Value::str("running")))],
    )
    .unwrap();
    assert_eq!(
        fs::read_to_string(&wf).unwrap(),
        fixture("record-after.json")
    );
    assert!(fs::read_dir(wf.parent().unwrap()).unwrap().all(|e| !e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .ends_with(".tmp")));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn recorded_number_and_string_forms_survive_a_round_trip() {
    for (input, want) in [
        ("1E5", "100000.0"),
        ("-0", "0"),
        ("1.50", "1.5"),
        ("1e16", "1e+16"),
        ("123456789012345.6", "123456789012345.6"),
        ("0.0001", "0.0001"),
        ("0.00001", "1e-05"),
        ("[\"\\u00e9\\ud83d\\ude00\\/\"]", "[\n \"é😀/\"\n]"),
        (
            "{\"a\": 1, \"b\": 2, \"a\": 3}",
            "{\n \"a\": 3,\n \"b\": 2\n}",
        ),
    ] {
        assert_eq!(dumps(&parse(input).unwrap(), Some(1)), want, "{input}");
    }
    assert!(parse("{\"a\": \"x\ny\"}").is_err());
    assert!(parse("{} x").is_err());
    assert!(parse(&"[".repeat(100_000)).is_err());
    assert!(parse(&format!("{}{}", "[".repeat(400), "]".repeat(400))).is_ok());
}

#[test]
fn engine_lease_renews_reads_and_consumes_news_as_recorded() {
    let doc = parse(&fixture("lease.json")).unwrap();
    let now = doc.get("now").and_then(Value::as_f64).unwrap();
    let Some(Value::Arr(cases)) = doc.get("cases") else {
        panic!()
    };
    assert!(cases.len() >= 10);
    for case in cases {
        let name = text(case.get("name")).unwrap();
        let key = text(case.get("key")).unwrap();
        let dir = tmp(&format!("lease-{name}"));
        let news = dir.join(format!("p1/news/{key}.md"));
        fs::create_dir_all(news.parent().unwrap()).unwrap();
        if let Some(words) = text(case.get("news")) {
            fs::write(&news, words).unwrap();
        }
        let payload = text(case.get("payload")).unwrap();
        let got = engine(&dir, now)
            .lease("p1", &key, &payload, 300.0)
            .unwrap();
        let stdout = got.map_or(String::new(), |w| lease_hook_output("p1", &key, &w) + "\n");
        assert_eq!(stdout, text(case.get("stdout")).unwrap(), "{name}: stdout");
        let lease = fs::read_to_string(dir.join(format!("p1/leases/{key}.json"))).ok();
        assert_eq!(lease, text(case.get("lease")), "{name}: lease file");
        assert_eq!(
            fs::read_to_string(&news).ok(),
            text(case.get("news_left")),
            "{name}: news left"
        );
        let left: Vec<String> = fs::read_dir(news.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".taken-"))
            .collect();
        assert!(left.is_empty(), "{name}: {left:?}");
        fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn a_recorded_lease_the_binary_renews_equals_the_recorded_result() {
    let doc = parse(&fixture("lease.json")).unwrap();
    let now = doc.get("now").and_then(Value::as_f64).unwrap();
    let Some(Value::Arr(cases)) = doc.get("cases") else {
        panic!()
    };
    let plain = cases
        .iter()
        .find(|c| text(c.get("name")).as_deref() == Some("pre-plain"))
        .unwrap();
    let dir = tmp("lease-renew");
    let lf = dir.join("p1/leases/k1.json");
    fs::create_dir_all(lf.parent().unwrap()).unwrap();
    fs::write(
        &lf,
        "{\n \"until\": \"2025-12-03T18:00:00Z\",\n \"at\": \"2025-12-03T17:55:00Z\"\n}",
    )
    .unwrap();
    engine(&dir, now)
        .lease("p1", "k1", &text(plain.get("payload")).unwrap(), 300.0)
        .unwrap();
    assert_eq!(fs::read_to_string(&lf).ok(), text(plain.get("lease")));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn config_reads_the_applied_snapshot_or_gives_defaults() {
    let dir = tmp("config");
    fs::create_dir_all(dir.join("p/applied")).unwrap();
    let e = engine(&dir, 0.0);
    assert_eq!(e.config("p").unwrap(), Default::default());
    let four = "apiVersion: squad/v1\nkind: Squad\nspec:\n  workers:\n    max: 4\n";
    fs::write(dir.join("p/squad.yaml"), four).unwrap();
    assert_eq!(e.config("p").unwrap().workers_max, 3);
    fs::write(dir.join("p/applied/squad.yaml"), four).unwrap();
    assert_eq!(e.config("p").unwrap().workers_max, 4);
    fs::write(
        dir.join("p/applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  wrkers: 4\n",
    )
    .unwrap();
    assert_eq!(
        e.config("p").unwrap_err().to_string(),
        "p/applied/squad.yaml:4: unknown key spec.wrkers"
    );
    fs::remove_dir_all(&dir).unwrap();
}

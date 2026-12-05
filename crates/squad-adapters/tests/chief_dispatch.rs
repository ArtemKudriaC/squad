use squad_adapters::yaml::node;
use squad_adapters::FileStore;
use squad_core::chief::{Chief, Pass, LOG, NOTHING, OWNER_LIST};
use squad_core::config::{parse_machine, ChiefRule};
use squad_core::feed::{Ask, FEED};
use squad_core::json::{dumps, parse, Value};
use squad_core::model::Source;
use squad_core::queue::Forge;
use squad_core::{Clock, Engine};
use squad_fakes::{FakeClock, FakeNotifier};
use std::fs;
use std::path::{Path, PathBuf};

const T0: f64 = 1_764_806_400.0;

struct NoForge;

impl Forge for NoForge {
    fn mr_state(&self, _repo: &str, _url: &str) -> Option<String> {
        None
    }
    fn shipped_mr(&self, _task_id: &str) -> Option<String> {
        None
    }
}

fn no_forge(_: &str) -> Box<dyn Forge> {
    Box::new(NoForge)
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-chiefd-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    for p in ["p/cards", "p/workers", "o"] {
        fs::create_dir_all(d.join(p)).unwrap();
    }
    d
}

fn engine(dir: &Path) -> Engine<FileStore, FakeClock> {
    Engine {
        store: FileStore::new(dir),
        clock: FakeClock::at(T0, 0.0),
        yaml: node,
    }
}

fn card(dir: &Path, key: &str, after: &str) {
    let text = format!("---\ntitle: {key}\nrepo: r\nafter: {after}\n---\nDo {key}.\n");
    fs::write(dir.join(format!("p/cards/{key}.md")), text).unwrap();
}

fn rule(id: &str, card: &str) -> ChiefRule {
    ChiefRule {
        id: id.into(),
        kind: "drop-after-cancelled".into(),
        project: "p".into(),
        card: card.into(),
        line: 1,
    }
}

fn ask(e: &Engine<FileStore, FakeClock>, p: &str, card: &str, q: &str, default: &str) {
    let a = Ask {
        project: p.into(),
        card: card.into(),
        question: q.into(),
        default: default.into(),
        ..Ask::default()
    };
    e.ask(&a).unwrap();
    e.clock.advance(1.0);
}

fn owner() -> Source {
    Source {
        adapter: "owner".into(),
        external_id: "owner".into(),
        link: None,
    }
}

fn pass(e: &Engine<FileStore, FakeClock>, rules: &[ChiefRule], n: &FakeNotifier) -> Pass {
    let c = Chief {
        rules,
        forge: &no_forge,
        notify: n,
        to: owner(),
    };
    e.chief_pass(&c).unwrap()
}

fn sent(n: &FakeNotifier) -> Vec<String> {
    n.sent.borrow().iter().map(|(_, t)| t.clone()).collect()
}

fn open_ids(e: &Engine<FileStore, FakeClock>) -> Vec<String> {
    let Value::Arr(groups) = e.needs_you().unwrap() else {
        panic!("needs_you is no list")
    };
    let mut out = Vec::new();
    for g in &groups {
        if let Some(Value::Arr(items)) = g.get("items") {
            for i in items {
                out.push(i.get("id").and_then(Value::as_str).unwrap().to_string());
            }
        }
    }
    out
}

const MACHINE: &str = "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n";

#[test]
fn machine_yaml_every_minutes_sets_the_read_interval_and_15_is_the_default() {
    let m = parse_machine(&format!("{MACHINE}  chief:\n    everyMinutes: 5\n")).unwrap();
    assert_eq!(m.chief_every, Some((5, 7)));
    assert_eq!(parse_machine(MACHINE).unwrap().chief_every, None);
    let bad = |v: &str| {
        parse_machine(&format!("{MACHINE}  chief:\n    everyMinutes: {v}\n"))
            .unwrap_err()
            .to_string()
    };
    assert_eq!(
        bad("0"),
        "machine.yaml:7: spec.chief.everyMinutes is 0, not a whole number from 1 to 1440"
    );
    assert_eq!(
        bad("1441"),
        "machine.yaml:7: spec.chief.everyMinutes is 1441, not a whole number from 1 to 1440"
    );
    assert_eq!(
        parse_machine(&format!("{MACHINE}  chief:\n    every: 5\n"))
            .unwrap_err()
            .to_string(),
        "machine.yaml:7: unknown key spec.chief.every"
    );

    for (every, gap) in [(5, 300.0), (squad_core::chief::EVERY_MIN, 900.0)] {
        let dir = tmp(&format!("every-{every}"));
        let e = engine(&dir);
        let n = FakeNotifier::default();
        let c = Chief {
            rules: &[],
            forge: &no_forge,
            notify: &n,
            to: owner(),
        };
        let mut at = Vec::new();
        e.chief_loop(&c, every, Some(3), &mut |r| {
            r.unwrap();
            at.push(e.clock.now());
        });
        assert_eq!(at, [T0, T0 + gap, T0 + 2.0 * gap], "every {every}");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_pass_applies_only_exactly_matching_rules_and_leaves_the_rest_for_the_owner() {
    let dir = tmp("exact");
    let e = engine(&dir);
    fs::write(dir.join("p/workers/a.json"), r#"{"status": "cancelled"}"#).unwrap();
    for k in ["b", "c", "d"] {
        card(&dir, k, "a");
    }
    ask(&e, "p", "b", "drop a from b?", "yes");
    ask(&e, "p", "c", "drop a from c?", "yes");
    ask(&e, "p", "d", "drop a from d?", "yes");
    ask(&e, "o", "x", "other project", "");
    let rules = [rule("rb", "b"), rule("rd", "d")];
    let n = FakeNotifier::default();
    let got = pass(&e, &rules, &n);
    assert_eq!(got.applied, ["c1", "c2"]);
    assert!(got.errors.is_empty(), "{:?}", got.errors);
    let log = fs::read_to_string(dir.join(LOG)).unwrap();
    let rules_used: Vec<String> = log
        .lines()
        .map(|l| {
            let v = parse(l).unwrap();
            let s = |k| v.get(k).and_then(Value::as_str).unwrap().to_string();
            format!("{} {} {}", s("rule"), s("item"), s("card"))
        })
        .collect();
    assert_eq!(rules_used, ["rb q1 p/b", "rd q3 p/d"]);
    let after = |k: &str| fs::read_to_string(dir.join(format!("p/cards/{k}.md"))).unwrap();
    assert!(!after("b").contains("after:"));
    assert!(after("c").contains("after: a"), "no rule names c");
    assert!(!after("d").contains("after:"));
    assert_eq!(open_ids(&e), ["q2", "q4"], "the fixed items left the feed");
    assert_eq!(
        sent(&n),
        ["q2 p c: drop a from c? | lead recommends: yes\nq4 o x: other project | lead recommends: no recommendation"]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_owner_list_is_one_message_sent_only_when_it_changed() {
    let dir = tmp("once");
    let e = engine(&dir);
    let n = FakeNotifier::default();
    assert!(!pass(&e, &[], &n).sent, "nothing open, nothing sent");
    ask(&e, "p", "k", "merge now?", "yes, CI is green");
    ask(&e, "p", "", "which day?", "");
    let first = pass(&e, &[], &n);
    assert!(first.sent);
    let one = "q1 p k: merge now? | lead recommends: yes, CI is green\nq2 p: which day? | lead recommends: no recommendation";
    assert_eq!(sent(&n), [one]);
    assert_eq!(fs::read_to_string(dir.join(OWNER_LIST)).unwrap(), one);
    e.clock.advance(900.0);
    assert!(!pass(&e, &[], &n).sent, "same list: not sent again");
    assert_eq!(sent(&n).len(), 1);

    ask(&e, "o", "z", "rename?", "no");
    assert!(pass(&e, &[], &n).sent);
    assert_eq!(sent(&n).len(), 2, "a changed list goes once");
    assert_eq!(sent(&n)[1].lines().count(), 3, "one line per item");

    e.answer("q1", "yes", "cli").unwrap();
    e.answer("q2", "monday", "cli").unwrap();
    e.answer("q3", "no", "cli").unwrap();
    assert!(pass(&e, &[], &n).sent);
    assert_eq!(sent(&n)[2], NOTHING, "an emptied list says so once");
    assert!(!pass(&e, &[], &n).sent);
    assert_eq!(sent(&n).len(), 3);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_chief_never_edits_a_lead_question_or_recommendation() {
    let dir = tmp("bytes");
    let e = engine(&dir);
    fs::write(dir.join("p/workers/a.json"), r#"{"status": "cancelled"}"#).unwrap();
    card(&dir, "b", "a");
    let q = "Ship \"it\" | now?  \u{e9} \u{2713} `x` {y}: z";
    let rec = "  yes | but 'wait' \u{2713} ";
    ask(&e, "p", "k", q, rec);
    ask(&e, "p", "b", "drop a?", "yes");
    let before = fs::read(dir.join(FEED)).unwrap();
    let n = FakeNotifier::default();
    let got = pass(&e, &[rule("rb", "b")], &n);
    assert_eq!(got.applied, ["c1"]);
    let after = fs::read(dir.join(FEED)).unwrap();
    assert_eq!(&after[..before.len()], &before[..], "the feed only grows");
    let first = parse(std::str::from_utf8(&after).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(first.get("question").and_then(Value::as_str), Some(q));
    assert_eq!(first.get("default").and_then(Value::as_str), Some(rec));
    assert_eq!(sent(&n), [format!("q1 p k: {q} | lead recommends: {rec}")]);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_close_that_fails_or_comes_after_the_owner_answer_stops_nothing_and_overwrites_nothing() {
    let dir = tmp("close");
    let e = engine(&dir);
    fs::write(dir.join("p/workers/a.json"), r#"{"status": "cancelled"}"#).unwrap();
    for k in ["b", "d"] {
        card(&dir, k, "a");
    }
    ask(&e, "p", "b", "drop a from b?", "yes");
    ask(&e, "p", "c", "left for the owner", "");
    let n = FakeNotifier::default();
    let answer_first = |p: &str| {
        if e.needs_you()
            .is_ok_and(|v| dumps(&v, None).contains("\"q1\""))
        {
            e.answer("q1", "I did it myself", "cli").unwrap();
        }
        no_forge(p)
    };
    let c = Chief {
        rules: &[rule("rb", "b")],
        forge: &answer_first,
        notify: &n,
        to: owner(),
    };
    let got = e.chief_pass(&c).unwrap();
    assert_eq!(got.applied, ["c1"]);
    let feed = fs::read_to_string(dir.join(FEED)).unwrap();
    let last = parse(feed.lines().last().unwrap()).unwrap();
    assert_eq!(last.get("status").and_then(Value::as_str), Some("answered"));
    assert!(
        !feed.contains("resolved"),
        "the owner's answer stays the last word"
    );

    ask(&e, "p", "d", "drop a from d?", "yes");
    let lock = dir.join(format!("{FEED}.lock"));
    fs::remove_file(&lock).unwrap();
    fs::create_dir_all(&lock).unwrap();
    let got = pass(&e, &[rule("rd", "d")], &n);
    assert_eq!(got.applied, ["c2"]);
    assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
    assert!(got.errors[0].starts_with("q3: c2 applied, item not closed: "));
    assert!(sent(&n)
        .iter()
        .any(|m| m.contains("q2 p c: left for the owner")));
    let _ = fs::remove_dir_all(&dir);
}

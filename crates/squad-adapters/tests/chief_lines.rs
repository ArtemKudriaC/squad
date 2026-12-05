use squad_adapters::yaml::node;
use squad_adapters::FileStore;
use squad_core::chief::{one_line, Chief};
use squad_core::feed::Ask;
use squad_core::model::Source;
use squad_core::queue::Forge;
use squad_core::Engine;
use squad_fakes::{FakeClock, FakeNotifier};
use std::fs;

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

#[test]
fn a_multi_line_question_stays_one_line_of_the_owner_list_and_reads_back_whole() {
    let dir = std::env::temp_dir().join(format!("squad-chief-lines-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("p")).unwrap();
    let e = Engine {
        store: FileStore::new(&dir),
        clock: FakeClock::at(1_764_806_400.0, 0.0),
        yaml: node,
    };
    let q = "line one\nline two\r\nC:\\path";
    let rec = "yes\nand more";
    for (card, question, default) in [("k", q, rec), ("j", "second", "")] {
        let a = Ask {
            project: "p".into(),
            card: card.into(),
            question: question.into(),
            default: default.into(),
            ..Ask::default()
        };
        e.ask(&a).unwrap();
        e.clock.advance(1.0);
    }
    let n = FakeNotifier::default();
    let c = Chief {
        rules: &[],
        forge: &no_forge,
        notify: &n,
        to: Source {
            adapter: "owner".into(),
            external_id: "owner".into(),
            link: None,
        },
    };
    assert!(e.chief_pass(&c).unwrap().sent);
    let list = n.sent.borrow()[0].1.clone();
    assert_eq!(list.lines().count(), 2, "{list}");
    assert_eq!(
        list.lines().next().unwrap(),
        "q1 p k: line one\\nline two\\r\\nC:\\\\path | lead recommends: yes\\nand more"
    );
    let back = |s: &str| {
        s.replace("\\\\", "\u{0}")
            .replace("\\n", "\n")
            .replace("\\r", "\r")
            .replace('\u{0}', "\\")
    };
    assert_eq!(back(&one_line(q)), q);
    assert_eq!(back(&one_line(rec)), rec);
    let _ = fs::remove_dir_all(&dir);
}

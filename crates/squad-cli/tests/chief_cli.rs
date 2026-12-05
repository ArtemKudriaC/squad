use squad_core::json::{parse, Value};
use squad_core::ports::{AgentEvent, AgentExit, AgentRunner, AgentSpec, Workspace};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-chief-cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/p")).unwrap();
    let machine = format!(
        "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n  chief:\n    notify: [sh, -c, cat >> {}/owner.txt]\n",
        d.display()
    );
    fs::write(d.join("machine.yaml"), machine).unwrap();
    d
}

fn cmd(root: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .env("SQUAD_ROOT", root)
        .env("SQUAD_MACHINE", root.join("machine.yaml"))
        .env("SQUAD_CHIEF_RULES", root.join("no-rules.yaml"));
    c
}

fn squad(root: &Path, args: &[&str]) -> Output {
    cmd(root, args).output().unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn owner(root: &Path) -> String {
    fs::read_to_string(root.join("owner.txt")).unwrap_or_default()
}

fn ts(root: &Path, id: &str) -> String {
    let feed = fs::read_to_string(root.join(".claude/squad/needs-you.jsonl")).unwrap();
    let line = feed
        .lines()
        .find(|l| l.contains(&format!("\"id\": \"{id}\"")))
        .unwrap();
    let v = parse(line).unwrap();
    v.get("ts").and_then(Value::as_str).unwrap().to_string()
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "waited for {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

struct LeadAsksThroughTheFeed<'a> {
    root: &'a Path,
}

impl AgentRunner for LeadAsksThroughTheFeed<'_> {
    fn run(
        &mut self,
        spec: &AgentSpec,
        _ws: &Workspace,
        _resume: Option<&str>,
        events: &mut dyn FnMut(AgentEvent),
    ) -> Result<AgentExit, String> {
        events(AgentEvent::Started {
            session: "lead-p".into(),
        });
        let o = squad(self.root, &["ask", "p", &spec.prompt, "--card", "k2"]);
        events(AgentEvent::Text(String::from_utf8_lossy(&o.stdout).into()));
        Ok(AgentExit {
            session: "lead-p".into(),
            exit: o.status.code().unwrap_or(-1),
        })
    }
}

fn chief_loop(root: &Path) -> Child {
    cmd(root, &["chief"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn chief_once_does_one_pass_and_sends_the_owner_list_only_when_it_changed() {
    let root = tmp("once");
    ok(&squad(
        &root,
        &[
            "ask",
            "p",
            "merge",
            "now?",
            "--card",
            "k",
            "--default",
            "yes",
        ],
    ));
    let out = squad(&root, &["chief", "--once"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(owner(&root), "q1 p k: merge now? | lead recommends: yes");
    ok(&squad(&root, &["chief", "--once"]));
    assert_eq!(
        owner(&root),
        "q1 p k: merge now? | lead recommends: yes",
        "an unchanged list is not sent again"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_second_chief_exits_with_one_line_and_a_stopped_chief_stops_nothing_else() {
    let root = tmp("lock");
    ok(&squad(&root, &["ask", "p", "first?", "--card", "k"]));
    let mut first = chief_loop(&root);
    wait_for("the first pass", || !owner(&root).is_empty());

    let second = squad(&root, &["chief", "--once"]);
    assert_eq!(second.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&second.stderr),
        "squad: chief: another chief runs on this machine\n"
    );
    assert!(second.stdout.is_empty());

    first.kill().unwrap();
    first.wait().unwrap();

    let mut lead = LeadAsksThroughTheFeed { root: &root };
    let ws = Workspace {
        id: "p".into(),
        env: Vec::new(),
    };
    let spec = AgentSpec {
        work_item_id: "k2".into(),
        prompt: "asked with the chief down".into(),
        model: None,
    };
    let start = Instant::now();
    let mut seen = Vec::new();
    let exit = lead.run(&spec, &ws, None, &mut |e| seen.push(e)).unwrap();
    assert_eq!(exit.exit, 0, "{seen:?}");
    assert!(
        start.elapsed() < Duration::from_secs(5),
        "the lead does not wait on the chief"
    );
    let list = ok(&squad(&root, &["needs-you"]));
    assert_eq!(
        list,
        format!(
            "p\n  q1 {} k: first?\n  q2 {} k2: asked with the chief down\n",
            ts(&root, "q1"),
            ts(&root, "q2")
        )
    );

    let again = squad(&root, &["chief", "--once"]);
    assert_eq!(
        again.status.code(),
        Some(0),
        "the lock went with the stopped chief"
    );
    assert!(owner(&root)
        .ends_with("q2 p k2: asked with the chief down | lead recommends: no recommendation"));
    let _ = fs::remove_dir_all(&root);
}

use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const PASSES: &str = r#"[sh, -c, "test -f done.txt"]"#;
const PR_URL: &str = "https://forge.example/fx/pull/7";

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    bin: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

fn sh(dir: &Path, cmd: &str) {
    let o = Command::new("/bin/sh")
        .args(["-c", cmd])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{cmd}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

fn script(dir: &Path, name: &str, body: &str) {
    let f = dir.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

fn real(tool: &str) -> PathBuf {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())
}

fn fixture_with_path_of(name: &str, test: &str, fakes: &[&str]) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-builtin-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin) = (dir.join("fx"), dir.join("bin"));
    for d in [&root, &bin, &dir.join("home"), &dir.join("log")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh"] {
        std::os::unix::fs::symlink(real(tool), bin.join(tool)).unwrap();
    }
    if fakes.contains(&"claude") {
        script(
            &bin,
            "claude",
            "echo \"$*\" > \"$FAKE_LOG/claude\"\npwd >> \"$FAKE_LOG/claude\"\necho done > done.txt",
        );
    }
    if fakes.contains(&"gh") {
        script(
            &bin,
            "gh",
            &format!(
                "echo \"$*\" >> \"$FAKE_LOG/gh\"\necho 'Creating pull request'\necho {PR_URL}"
            ),
        );
    }
    let state = root.join(".claude/squad/fx");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: fx\nspec:\n  pipeline: builtin\n  repos: [fx]\n  test:\n    command: {test}\n  worker:\n    jail: off\n"),
    )
    .unwrap();
    fs::write(
        state.join("cards/add-done.md"),
        "---\ntitle: Add done.txt at the repo root\nrepo: fx\n---\nAdd a file done.txt at the repo root.\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "fixture\n").unwrap();
    sh(&dir, "git init -q --bare origin.git");
    sh(
        &root,
        "git init -q -b main && git config user.email fx@example.test && git config user.name fx \
         && git add -A && git commit -qm init && git remote add origin \"$PWD/../origin.git\" && git push -q origin main",
    );
    Fx { dir, root, bin }
}

fn squad(fx: &Fx, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(&fx.root)
        .env_clear()
        .env("PATH", &fx.bin)
        .env("HOME", fx.dir.join("home"))
        .env("SQUAD_ROOT", &fx.root)
        .env("SQUAD_LOAD_MAX", "1000")
        .env("FAKE_LOG", fx.dir.join("log"))
        .output()
        .unwrap()
}

fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn record(fx: &Fx) -> Value {
    let wf = fx.root.join(".claude/squad/fx/workers/add-done.json");
    parse(&fs::read_to_string(wf).unwrap_or_default()).unwrap_or(Value::Null)
}

fn settle(fx: &Fx) -> Value {
    let t = Instant::now();
    while s(&record(fx), "status") == "running" && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(100));
    }
    record(fx)
}

fn stop_the_watcher(fx: &Fx) {
    if let Ok(pid) = fs::read_to_string(fx.root.join(".claude/squad/fx/watch.pid")) {
        let pid = pid.trim();
        let _ = Command::new("/bin/kill").arg(pid).status();
        let t = Instant::now();
        while Command::new("/bin/kill")
            .args(["-0", pid])
            .output()
            .is_ok_and(|o| o.status.success())
            && t.elapsed() < Duration::from_secs(10)
        {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

const DENY: &str = r#"echo "CALL $*" >> "$FAKE_LOG/calls"
case "$*" in
  *--resume*) echo done > done.txt; echo '{"type":"result","permission_denials":[]}' ;;
  *) echo '{"type":"result","permission_denials":[{"tool_name":"Bash","tool_use_id":"t1","tool_input":{"command":"npm run build"}}]}' ;;
esac"#;

#[test]
fn the_tick_holds_a_card_that_waits_for_an_answer_and_resumes_it_when_answered() {
    let fx = fixture_with_path_of("denied", PASSES, &["gh"]);
    script(&fx.bin, "claude", DENY);
    ok(&squad(&fx, &["apply", "fx"]));
    let out = ok(&squad(&fx, &["run", "fx", "add-done"]));
    assert!(out.starts_with("started add-done (fx)"), "{out}");
    let w = settle(&fx);
    stop_the_watcher(&fx);
    let w = match s(&w, "status").as_str() {
        "running" => settle(&fx),
        _ => w,
    };
    assert_eq!(s(&w, "status"), "queued", "{w:?}");
    assert_eq!(s(&w, "hold"), "ask", "{w:?}");

    let held = ok(&squad(&fx, &["tick", "fx"]));
    assert_eq!(
        held.trim(),
        "waiting add-done: ask: waiting for the owner's answer to q1",
        "{held}"
    );
    assert!(s(&record(&fx), "status") == "queued");
    let needs = ok(&squad(&fx, &["needs-you"]));
    assert!(needs.contains("q1"), "{needs}");
    assert!(
        needs.contains("options: Allow once | Always for this project | No (default: No)"),
        "{needs}"
    );
    assert!(
        needs.contains("Allow: Bash(npm run build:*) in fx"),
        "{needs}"
    );

    let engine = squad_core::Engine {
        store: squad_adapters::FileStore::new(fx.root.join(".claude/squad")),
        clock: squad_adapters::SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    engine
        .answer_as("q1", "Always for this project", "cli", false)
        .unwrap();
    let started = ok(&squad(&fx, &["tick", "fx"]));
    assert_eq!(started.trim(), "started add-done", "{started}");
    let w = settle(&fx);
    stop_the_watcher(&fx);
    let w = match s(&w, "status").as_str() {
        "running" => settle(&fx),
        _ => w,
    };
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let calls = fs::read_to_string(fx.dir.join("log/calls")).unwrap();
    assert_eq!(calls.matches("CALL -p").count(), 2, "{calls}");
    assert!(calls.contains("--resume"), "{calls}");
    let allow = fs::read_to_string(fx.root.join(".claude/squad/fx/worker-allow.json")).unwrap();
    assert!(allow.contains("Bash(npm run build:*)"), "{allow}");
}

#![allow(dead_code)]
use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

pub const PR_URL: &str = "https://forge.example/fx/pull/7";
pub const NO_ISSUES: &str = r#"cat > "$FAKE_LOG/review.in"; echo '{"structured_output":{"status":"NO_ISSUES","issues":[]}}'"#;

pub const PASSES: &str = r#"[sh, -c, "test -f done.txt"]"#;

pub struct Fx {
    pub dir: PathBuf,
    pub root: PathBuf,
    pub bin: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

pub fn sh(dir: &Path, cmd: &str) {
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

pub fn script(dir: &Path, name: &str, body: &str) {
    let f = dir.join(name);
    fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn real(tool: &str) -> PathBuf {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    PathBuf::from(String::from_utf8_lossy(&o.stdout).trim())
}

pub struct Setup<'a> {
    pub name: &'a str,
    pub first: &'a str,
    pub resumed: &'a str,
    pub review: &'a str,
    pub test: &'a str,
    pub options: &'a str,
    pub ship: &'a str,
    pub repo_file: Option<&'a str>,
    pub card_extra: &'a str,
}

pub fn fixture(c: &Setup) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-strict-{}-{}", std::process::id(), c.name));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin) = (dir.join("fx"), dir.join("bin"));
    for d in [&root, &bin, &dir.join("home"), &dir.join("log")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh", "bash", "caffeinate", "mkdir", "cat"] {
        let found = real(tool);
        if found.is_absolute() {
            std::os::unix::fs::symlink(found, bin.join(tool)).unwrap();
        }
    }
    script(
        &bin,
        "claude",
        &format!(
            "echo \"CALL $*\" >> \"$FAKE_LOG/calls\"\ncase \"$*\" in\n*--tools*) {};;\n*--resume*) {};;\n*) {};;\nesac",
            c.review, c.resumed, c.first
        ),
    );
    script(
        &bin,
        "gh",
        &format!("echo \"$*\" >> \"$FAKE_LOG/gh\"\necho 'Creating pull request'\necho {PR_URL}"),
    );
    let state = root.join(".claude/squad/fx");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: fx\nspec:\n  pipeline: builtin\n  repos: [fx]\n  test:\n    command: {}\n{}{}  worker:\n    jail: off\n", c.test, c.options, c.ship),
    )
    .unwrap();
    if let Some(text) = c.repo_file {
        fs::create_dir_all(state.join("repos")).unwrap();
        fs::write(state.join("repos/fx.yaml"), text).unwrap();
    }
    fs::write(
        state.join("cards/add-done.md"),
        format!("---\ntitle: Add done.txt at the repo root\nrepo: fx\n{}---\nAdd a file done.txt at the repo root.\n", c.card_extra),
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

pub fn base<'a>(name: &'a str) -> Setup<'a> {
    Setup {
        name,
        first: "echo done > done.txt",
        resumed: "echo ok > fixed.txt",
        review: NO_ISSUES,
        test: PASSES,
        options: "    fixRounds: 2\n",
        ship: "",
        repo_file: None,
        card_extra: "",
    }
}

pub fn squad(fx: &Fx, args: &[&str]) -> Output {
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

pub fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

pub fn run_card(fx: &Fx) -> Value {
    ok(&squad(fx, &["apply", "fx"]));
    let out = ok(&squad(fx, &["run", "fx", "add-done"]));
    assert!(out.starts_with("started add-done (fx)"), "{out}");
    let wf = fx.root.join(".claude/squad/fx/workers/add-done.json");
    let read = || parse(&fs::read_to_string(&wf).unwrap_or_default()).unwrap_or(Value::Null);
    let settle = || {
        let t = Instant::now();
        while s(&read(), "status") == "running" && t.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(100));
        }
    };
    settle();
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
        settle();
    }
    read()
}

pub fn run_json(fx: &Fx, w: &Value, file: &str) -> Value {
    let f = fx.root.join("runs").join(s(w, "task_id")).join(file);
    parse(&fs::read_to_string(&f).unwrap_or_else(|e| panic!("{}: {e}", f.display()))).unwrap()
}

pub fn log(fx: &Fx, name: &str) -> String {
    fs::read_to_string(fx.dir.join("log").join(name)).unwrap_or_default()
}

pub fn criterion(v: &Value, name: &str) -> Option<Value> {
    let Some(Value::Arr(all)) = v.get("criteria") else {
        panic!("no criteria: {v:?}")
    };
    all.iter().find(|c| s(c, "name") == name).cloned()
}

pub fn calls(fx: &Fx) -> usize {
    log(fx, "calls").matches("CALL ").count()
}

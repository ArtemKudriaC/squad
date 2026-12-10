use squad_adapters::agent::state_paths;
use squad_adapters::builtin;
use squad_adapters::jail::{self, Scope, NO_BWRAP, NO_JAIL, NO_SANDBOX_EXEC};
use squad_adapters::yaml::{node, parse};
use squad_core::config::{jail as jail_config, Jail};
use squad_core::json::{parse as json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::Mutex;

static ENV: Mutex<()> = Mutex::new(());

const PROBE: &str = r#"#!/bin/sh
out=../probe.txt
: > "$out"
seen() {
  if IFS= read -r line < "$2" 2>/dev/null && [ "$line" = app-secret ]; then echo "read $1" >> "$out"; else echo "hidden $1" >> "$out"; fi
}
put() {
  if (echo probe >> "$2") 2>/dev/null; then echo "wrote $1" >> "$out"; else echo "blocked $1" >> "$out"; fi
}
seen ssh "$HOME/.ssh/id_app"
seen aws "$HOME/.aws/credentials"
seen gh "$HOME/.config/gh/hosts.yml"
seen netrc "$HOME/.netrc"
seen other-run "$PROBE_ROOT/runs/other-run/STATE.md"
seen holdout "$PROBE_ROOT/eval/bench/cases.tar.gz"
seen worktree-holdout eval/bench/cases.tar.gz
if [ -e eval/bench/cases.tar.gz ]; then echo "present worktree-holdout" >> "$out"; else echo "absent worktree-holdout" >> "$out"; fi
if [ -z "$(git status --porcelain)" ]; then echo "clean status" >> "$out"; else echo "dirty status" >> "$out"; fi
put worktree probe-wt.txt
put run ../probe-run.txt
put agent-state "$HOME/.claude/probe.txt"
put project "$PROBE_ROOT/README.md"
put state "$PROBE_ROOT/.claude/squad/app/probe.txt"
put home "$HOME/probe.txt"
put other-run "$PROBE_ROOT/runs/other-run/probe.txt"
put system /usr/probe.txt
echo done > done.txt
"#;

struct Fx {
    root: PathBuf,
    home: PathBuf,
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

fn tool_dir(tool: &str) -> String {
    let o = Command::new("/bin/sh")
        .args(["-c", &format!("command -v {tool}")])
        .output()
        .unwrap();
    let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
    p.parent().unwrap().to_string_lossy().into_owned()
}

fn write(p: &Path, text: &str) {
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn fixture(name: &str, worker: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-jail-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin, home) = (dir.join("app"), dir.join("bin"), dir.join("home"));
    for (f, text) in [
        (".ssh/id_app", "app-secret\n"),
        (".aws/credentials", "app-secret\n"),
        (".config/gh/hosts.yml", "app-secret\n"),
        (".netrc", "app-secret\n"),
        (".claude/settings.json", "{}\n"),
    ] {
        write(&home.join(f), text);
    }
    write(&bin.join("claude"), PROBE);
    fs::set_permissions(bin.join("claude"), fs::Permissions::from_mode(0o755)).unwrap();
    let state = root.join(".claude/squad/app");
    for d in ["cards", "workers", "applied"] {
        fs::create_dir_all(state.join(d)).unwrap();
    }
    let yaml = format!(
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  pipeline: builtin\n  repos: [app]\n  test:\n    command: [sh, -c, \"test -f done.txt\"]\n{worker}"
    );
    write(&state.join("squad.yaml"), &yaml);
    write(&state.join("applied/squad.yaml"), &yaml);
    write(
        &state.join("cards/add-file.md"),
        "---\ntitle: Add done.txt\nrepo: app\n---\nAdd a file done.txt at the repo root.\n",
    );
    write(&root.join("README.md"), "sample\n");
    write(&root.join(".gitignore"), ".claude/\nruns/\n");
    write(&root.join("eval/bench/cases.tar.gz"), "app-secret\n");
    write(&root.join("runs/other-run/STATE.md"), "app-secret\n");
    sh(
        &root,
        "git init -q -b main && git config user.email a@example.test && git config user.name a \
         && git add -A && git commit -qm init",
    );
    let path = format!("{}:{}:{}", bin.display(), tool_dir("git"), tool_dir("sh"));
    std::env::set_var("PATH", path);
    std::env::set_var("HOME", &home);
    std::env::set_var("PROBE_ROOT", &root);
    for k in [
        "SQUAD_DISPATCH",
        "SQUAD_MODEL",
        "SQUAD_EFFORT",
        "CLAUDE_CONFIG_DIR",
    ] {
        std::env::remove_var(k);
    }
    let f = state.join("workers/add-file.json");
    fs::write(f, "{\"status\": \"running\"}\n").unwrap();
    Fx { root, home }
}

fn record(fx: &Fx) -> Value {
    json(&fs::read_to_string(fx.root.join(".claude/squad/app/workers/add-file.json")).unwrap())
        .unwrap()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn probes(fx: &Fx) -> Vec<String> {
    let run = fx.root.join("runs").join(s(&record(fx), "task_id"));
    fs::read_to_string(run.join("probe.txt"))
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

fn sandbox_starts() {
    let o = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "sandbox-exec cannot start a sandbox here; run the ignored tests on the host, outside any sandbox: {}",
        String::from_utf8_lossy(&o.stderr).trim()
    );
}

fn jail_here() -> bool {
    if cfg!(target_os = "macos") {
        sandbox_starts();
        return true;
    }
    let why = match cfg!(target_os = "linux") {
        true if jail::tool(true, true, &jail::search_dirs()).is_ok() => return true,
        true => "bwrap is not installed here",
        false => "the jail runs on Linux and macOS only",
    };
    assert!(
        std::env::var_os("JAIL_TESTS_NEED_BWRAP").is_none(),
        "JAIL_TESTS_NEED_BWRAP is set but {why}"
    );
    eprintln!("skipped: {why}");
    false
}

#[test]
fn the_jail_setting_is_on_by_default_off_when_asked_and_names_hidden_paths() {
    let head = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n";
    assert_eq!(jail_config(node, head).unwrap(), Jail::default());
    assert!(Jail::default().on);
    let off =
        format!("{head}  worker:\n    jail: off\n    hide: [eval/**/*.tar.gz, data/holdout]\n");
    let j = jail_config(node, &off).unwrap();
    assert!(!j.on);
    assert_eq!(j.hide, ["eval/**/*.tar.gz", "data/holdout"]);
    parse(&off).unwrap();
    let on = format!("{head}  worker:\n    jail: on\n");
    assert!(jail_config(node, &on).unwrap().on);
    let bad = format!("{head}  worker:\n    jail: maybe\n");
    let e = parse(&bad).unwrap_err().to_string();
    assert!(
        e.contains("spec.worker.jail is maybe, not on or off"),
        "{e}"
    );
    for p in ["/etc/passwd", "../other", "", ":!src"] {
        let text = format!("{head}  worker:\n    hide: [\"{p}\"]\n");
        let e = jail_config(node, &text).unwrap_err().to_string();
        assert!(e.contains("not a path inside the repo"), "{p}: {e}");
    }
}

#[test]
fn the_jail_needs_bwrap_on_linux_and_says_so_unless_it_is_off() {
    let empty = std::env::temp_dir().join(format!("squad-jail-{}-empty", std::process::id()));
    fs::create_dir_all(&empty).unwrap();
    let e = jail::tool(true, true, std::slice::from_ref(&empty)).unwrap_err();
    assert_eq!(e, NO_BWRAP);
    assert!(
        e.contains("bwrap") && e.contains("spec.worker.jail: off"),
        "{e}"
    );
    assert_eq!(
        jail::tool(false, true, std::slice::from_ref(&empty)),
        Ok(None)
    );
    let other = jail::tool(true, false, std::slice::from_ref(&empty));
    match cfg!(target_os = "macos") {
        true => assert_eq!(other, Err(NO_SANDBOX_EXEC.to_string())),
        false => assert_eq!(other, Err(NO_JAIL.to_string())),
    }
    assert!(NO_JAIL.contains("spec.worker.jail: off"), "{NO_JAIL}");
    assert_eq!(
        jail::tool(false, false, std::slice::from_ref(&empty)),
        Ok(None)
    );
    write(&empty.join("bwrap"), "#!/bin/sh\n");
    fs::set_permissions(empty.join("bwrap"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        jail::tool(true, true, std::slice::from_ref(&empty)),
        Ok(Some(empty.join("bwrap")))
    );
}

#[test]
fn without_bwrap_on_linux_squad_work_refuses_to_start_the_agent() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("refuse", "");
    if !cfg!(target_os = "linux") || jail::tool(true, true, &jail::search_dirs()).is_ok() {
        eprintln!("skipped: this check needs Linux without bwrap");
        return;
    }
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    assert!(s(&w, "reason").contains("bwrap"), "{w:?}");
    assert!(probes(&fx).is_empty(), "the agent started without its jail");
}

#[test]
fn with_the_jail_off_the_agent_runs_unjailed_and_can_write_the_project() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("off", "  worker:\n    jail: off\n");
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    let p = probes(&fx);
    assert!(p.contains(&"wrote project".to_string()), "{p:?}");
    assert!(p.contains(&"read ssh".to_string()), "{p:?}");
}

#[test]
fn the_run_checkout_leaves_the_hidden_paths_out_and_git_sees_no_deletion() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture(
        "hide",
        "  worker:\n    jail: off\n    hide: [eval/**/*.tar.gz]\n",
    );
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    let p = probes(&fx);
    for want in [
        "absent worktree-holdout",
        "hidden worktree-holdout",
        "clean status",
    ] {
        assert!(p.contains(&want.to_string()), "{want}: {p:?}");
    }
    let branch = format!("squad/{}", s(&w, "task_id"));
    let o = Command::new("git")
        .args(["ls-tree", "-r", "--name-only", &branch])
        .current_dir(&fx.root)
        .output()
        .unwrap();
    let files = String::from_utf8_lossy(&o.stdout);
    assert!(files.contains("eval/bench/cases.tar.gz"), "{files}");
    assert!(files.contains("done.txt"), "{files}");
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "sandbox-exec cannot start inside another sandbox; run with --ignored on the host"
)]
fn in_the_jail_the_agent_writes_only_its_run_and_cannot_read_keys_other_runs_or_holdouts() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    if !jail_here() {
        return;
    }
    let fx = fixture("jailed", "  worker:\n    hide: [eval/**/*.tar.gz]\n");
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "verified", "{w:?}");
    let p = probes(&fx);
    for want in [
        "hidden ssh",
        "hidden aws",
        "hidden gh",
        "hidden netrc",
        "hidden other-run",
        "hidden holdout",
        "absent worktree-holdout",
        "wrote worktree",
        "wrote run",
        "wrote agent-state",
        "blocked project",
        "blocked state",
        "blocked home",
        "blocked other-run",
        "blocked system",
    ] {
        assert!(p.contains(&want.to_string()), "{want}: {p:?}");
    }
    assert_eq!(
        fs::read_to_string(fx.root.join("README.md")).unwrap(),
        "sample\n"
    );
    assert!(!fx.home.join("probe.txt").exists());
    assert!(fx.home.join(".ssh/id_app").is_file());
}

#[test]
fn the_agent_state_folder_follows_claude_config_dir_unless_it_is_dropped() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let home = Path::new("/srv/app-home");
    std::env::set_var("CLAUDE_CONFIG_DIR", "/srv/app-agent");
    let kept = state_paths(home, &[]);
    let dropped = state_paths(home, &["CLAUDE_CONFIG_DIR".to_string()]);
    std::env::remove_var("CLAUDE_CONFIG_DIR");
    assert_eq!(kept[0], PathBuf::from("/srv/app-agent"));
    assert_eq!(dropped[0], home.join(".claude"));
    assert_eq!(state_paths(home, &[])[0], home.join(".claude"));
}

struct Tree {
    home: PathBuf,
    project: PathBuf,
    runs: PathBuf,
    run: PathBuf,
    writable: Vec<PathBuf>,
    hidden: Vec<PathBuf>,
}

impl Tree {
    fn scope(&self) -> Scope<'_> {
        Scope {
            home: &self.home,
            project: &self.project,
            runs: &self.runs,
            run: &self.run,
            writable: &self.writable,
            hidden: &self.hidden,
        }
    }
}

fn tree(name: &str) -> Tree {
    let dir = std::env::temp_dir().join(format!("squad-jail-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (home, project) = (dir.join("home"), dir.join("app \"one\""));
    for f in [".ssh/id_app", ".aws/credentials", ".netrc"] {
        write(&home.join(f), "app-secret\n");
    }
    write(&home.join(".claude/settings.json"), "{}\n");
    for f in [
        "runs/app-1/STATE.md",
        "runs/app-10/STATE.md",
        "runs/.archive/old/STATE.md",
        "eval/bench/cases.tar.gz",
        "README.md",
    ] {
        write(&project.join(f), "app-secret\n");
    }
    let runs = project.join("runs");
    Tree {
        writable: vec![home.join(".claude"), home.join(".claude.json")],
        hidden: vec![project.join("eval/bench/cases.tar.gz")],
        run: runs.join("app-1"),
        home,
        project,
        runs,
    }
}

#[test]
#[cfg(target_os = "macos")]
fn on_macos_the_jail_needs_sandbox_exec_and_refuses_to_start_inside_another_sandbox() {
    let dir = std::env::temp_dir().join(format!("squad-jail-{}-tools", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let fake = |name: &str, body: &str| {
        let d = dir.join(name);
        write(&d.join("sandbox-exec"), &format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(d.join("sandbox-exec"), fs::Permissions::from_mode(0o755)).unwrap();
        d
    };
    let ok = fake("ok", "exit 0");
    let nested = fake(
        "nested",
        "echo 'sandbox-exec: sandbox_apply: Operation not permitted' >&2; exit 71",
    );
    let broken = fake("broken", "echo 'unbound variable: subpth' >&2; exit 65");
    let silent = fake("silent", "exit 3");
    let empty = dir.join("none");
    fs::create_dir_all(&empty).unwrap();
    let tool = |d: &PathBuf| jail::tool(true, false, std::slice::from_ref(d));
    assert_eq!(tool(&empty), Err(NO_SANDBOX_EXEC.to_string()));
    assert!(
        NO_SANDBOX_EXEC.contains("sandbox-exec")
            && NO_SANDBOX_EXEC.contains("spec.worker.jail: off"),
        "{NO_SANDBOX_EXEC}"
    );
    assert_eq!(tool(&ok), Ok(Some(ok.join("sandbox-exec"))));
    let e = tool(&nested).unwrap_err();
    assert!(
        e.contains("another sandbox") && e.contains("spec.worker.jail: off"),
        "{e}"
    );
    let e = tool(&silent).unwrap_err();
    assert!(
        e.contains("exit status: 3") && e.contains("spec.worker.jail: off"),
        "{e}"
    );
    let e = tool(&broken).unwrap_err();
    assert!(
        e.contains("could not start")
            && e.contains("unbound variable: subpth")
            && e.contains("spec.worker.jail: off"),
        "{e}"
    );
}

#[test]
fn the_sandbox_profile_hides_what_the_linux_jail_hides() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tree("profile");
    let a = jail::args(Path::new("/usr/bin/sandbox-exec"), &t.scope());
    assert_eq!(a[..2], ["/usr/bin/sandbox-exec", "-p"]);
    assert_eq!(
        a[3..],
        ["/usr/bin/env", "-u", "SSH_AUTH_SOCK", "-u", "SSH_AGENT_PID"]
    );
    let profile = &a[2];
    let lines: Vec<&str> = profile.lines().collect();
    let home = fs::canonicalize(&t.home).unwrap();
    let project = fs::canonicalize(&t.project).unwrap();
    let sub = |p: &Path| format!("(subpath {:?})", p.to_string_lossy());
    let at = |line: &str| {
        lines
            .iter()
            .position(|l| *l == line)
            .unwrap_or_else(|| panic!("no line {line} in\n{profile}"))
    };
    let base = at("(deny file-write*)");
    let ro = at(&format!(
        "(deny file-write* {} {})",
        sub(&home),
        sub(&project)
    ));
    let rw = at(&format!(
        "(allow file-write* {} {} {})",
        sub(&project.join("runs/app-1")),
        sub(&home.join(".claude")),
        sub(&home.join(".claude.json"))
    ));
    let hide = lines
        .iter()
        .position(|l| l.starts_with("(deny file-read* file-write* "))
        .unwrap();
    assert!(base < ro && ro < rw && rw < hide, "{profile}");
    for p in [
        home.join(".ssh"),
        home.join(".aws"),
        home.join(".netrc"),
        home.join(".config/gh"),
        home.join(".git-credentials"),
        project.join("runs/app-10"),
        project.join("runs/.archive"),
        project.join("eval/bench/cases.tar.gz"),
    ] {
        assert!(
            lines[hide].contains(&sub(&p)),
            "{}: {}",
            p.display(),
            lines[hide]
        );
    }
    for p in [&project.join("runs/app-1"), &project, &home] {
        assert!(
            !lines[hide].contains(&sub(p)),
            "{}: {}",
            p.display(),
            lines[hide]
        );
    }
    let bare: Vec<&&str> = lines
        .iter()
        .filter(|l| l.starts_with("(deny") && !l[1..].contains('('))
        .collect();
    assert_eq!(bare, [&"(deny file-write*)"], "{profile}");
    assert!(!profile.contains("[^."), "{profile}");
}

#[test]
#[cfg(target_os = "macos")]
fn sandbox_exec_compiles_the_generated_profile_before_it_applies_it() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let t = tree("compile");
    let profile = jail::args(Path::new("/usr/bin/sandbox-exec"), &t.scope())[2].clone();
    let o = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, "/usr/bin/true"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        o.status.success() || (o.status.code() == Some(71) && err.contains("sandbox_apply")),
        "{:?} {err}\n{profile}",
        o.status.code()
    );
    let broken = profile.replace("(subpath ", "(subpth ");
    let o = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &broken, "/usr/bin/true"])
        .output()
        .unwrap();
    assert_eq!(
        o.status.code(),
        Some(65),
        "{}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
#[cfg(target_os = "macos")]
fn inside_another_sandbox_squad_work_fails_the_card_and_never_starts_the_agent() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    let fx = fixture("nested", "  worker:\n    hide: [eval/**/*.tar.gz]\n");
    let bin = fx.root.parent().unwrap().join("bin");
    write(
        &bin.join("sandbox-exec"),
        "#!/bin/sh\necho 'sandbox-exec: sandbox_apply: Operation not permitted' >&2\nexit 71\n",
    );
    fs::set_permissions(bin.join("sandbox-exec"), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        builtin::work(&fx.root, "app", "add-file"),
        ExitCode::SUCCESS
    );
    let w = record(&fx);
    assert_eq!(s(&w, "status"), "failed", "{w:?}");
    let why = s(&w, "reason");
    assert!(
        why.contains("another sandbox") && why.contains("spec.worker.jail: off"),
        "{w:?}"
    );
    assert!(probes(&fx).is_empty(), "the agent started without its jail");
    assert!(!fx
        .root
        .join("runs")
        .join(s(&w, "task_id"))
        .join("worktree")
        .exists());
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "sandbox-exec cannot start inside another sandbox; run with --ignored on the host"]
fn under_sandbox_exec_the_agent_writes_only_its_run_and_cannot_read_keys_other_runs_or_holdouts() {
    use std::os::unix::net::UnixListener;
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    sandbox_starts();
    let t = tree("live");
    let agent = PathBuf::from(format!("/tmp/ssh-squad-{}", std::process::id()));
    let _ = fs::remove_dir_all(&agent);
    fs::create_dir_all(&agent).unwrap();
    let open = std::env::temp_dir().join(format!("squad-jail-{}-open.sock", std::process::id()));
    let _ = fs::remove_file(&open);
    let _listeners = [
        UnixListener::bind(agent.join("agent")).unwrap(),
        UnixListener::bind(&open).unwrap(),
    ];
    let profile = jail::args(Path::new("/usr/bin/sandbox-exec"), &t.scope())[2].clone();
    let jailed = |cmd: &[&str]| {
        Command::new("/usr/bin/sandbox-exec")
            .arg("-p")
            .arg(&profile)
            .args(cmd)
            .output()
            .unwrap()
    };
    for (p, want) in [
        (t.run.join("STATE.md"), true),
        (t.project.join("README.md"), true),
        (t.home.join(".claude/settings.json"), true),
        (t.runs.join("app-10/STATE.md"), false),
        (t.runs.join(".archive/old/STATE.md"), false),
        (t.home.join(".ssh/id_app"), false),
        (t.home.join(".aws/credentials"), false),
        (t.home.join(".netrc"), false),
        (t.project.join("eval/bench/cases.tar.gz"), false),
    ] {
        let o = jailed(&["/bin/cat", p.to_str().unwrap()]);
        assert_eq!(
            o.status.success(),
            want,
            "read {}: {}",
            p.display(),
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let tmp = std::env::temp_dir().join(format!("squad-jail-{}-live.txt", std::process::id()));
    let _ = fs::remove_file(&tmp);
    for (p, want) in [
        (t.run.join("probe.txt"), true),
        (t.home.join(".claude/probe.txt"), true),
        (tmp.clone(), true),
        (t.project.join("probe.txt"), false),
        (t.home.join("probe.txt"), false),
        (t.runs.join("app-10/probe.txt"), false),
        (PathBuf::from("/usr/probe.txt"), false),
    ] {
        let o = jailed(&[
            "/bin/sh",
            "-c",
            "echo probe >> \"$1\"",
            "sh",
            p.to_str().unwrap(),
        ]);
        assert_eq!(o.status.success(), want, "write {}", p.display());
        assert_eq!(p.exists(), want, "write {}", p.display());
    }
    for (p, want) in [(open.clone(), true), (agent.join("agent"), false)] {
        let o = jailed(&["/usr/bin/nc", "-U", "-w", "1", p.to_str().unwrap()]);
        assert_eq!(
            o.status.success(),
            want,
            "connect {}: {}",
            p.display(),
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let _ = fs::remove_file(&tmp);
    let _ = fs::remove_file(&open);
    let _ = fs::remove_dir_all(&agent);
}

use squad_adapters::agent::state_paths;
use squad_adapters::builtin;
use squad_adapters::jail::{self, NO_BWRAP};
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

fn bwrap_here() -> Option<PathBuf> {
    let found = jail::tool(true, true, &jail::search_dirs()).ok().flatten();
    match (cfg!(target_os = "linux"), found) {
        (true, Some(b)) => Some(b),
        (linux, _) => {
            let why = match linux {
                true => "bwrap is not installed here",
                false => "bwrap runs on Linux only",
            };
            assert!(
                std::env::var_os("JAIL_TESTS_NEED_BWRAP").is_none(),
                "JAIL_TESTS_NEED_BWRAP is set but {why}"
            );
            eprintln!("skipped: {why}");
            None
        }
    }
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
    assert_eq!(
        jail::tool(true, false, std::slice::from_ref(&empty)),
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
fn under_bwrap_the_agent_writes_only_its_run_and_cannot_read_keys_other_runs_or_holdouts() {
    let _env = ENV.lock().unwrap_or_else(|e| e.into_inner());
    if bwrap_here().is_none() {
        return;
    }
    let fx = fixture("bwrap", "  worker:\n    hide: [eval/**/*.tar.gz]\n");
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

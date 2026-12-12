use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

const PR_URL: &str = "https://forge.example/team/fx/pull/7";
const ORIGIN: &str = "https://forge.example/team/fx.git";
const RULES: &str = "merge:\n  owners: [team]\n  max_risk: low\n  ci_timeout_s: 1\n";
const PASSES: &str = r#"[sh, -c, "test -f done.txt"]"#;
const SMALL: &str = "echo done > done.txt";
const BIG: &str = "i=0; while [ $i -lt 300 ]; do echo $i; i=$((i+1)); done > done.txt";
const ON: &str = "  ship:\n    merge: rules\n";

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    bin: PathBuf,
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

fn fixture(name: &str, edit: &str, test: Option<&str>, merge: Option<&str>, extra: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-bmerge-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin) = (dir.join("fx"), dir.join("bin"));
    for d in [&root, &bin, &dir.join("home"), &dir.join("log")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh"] {
        std::os::unix::fs::symlink(real(tool), bin.join(tool)).unwrap();
    }
    script(&bin, "claude", edit);
    let runs =
        r#"{"check_runs": [{"name": "test", "status": "completed", "conclusion": "success"}]}"#;
    script(
        &bin,
        "gh",
        &format!(
            "echo \"$*\" >> \"$FAKE_LOG/gh\"\ncase \"$1 $2\" in\n  \"pr create\") echo {PR_URL};;\n  \"api --hostname\") case \"$*\" in *check-runs*) echo '{runs}';; *) echo '{{\"statuses\": []}}';; esac;;\nesac"
        ),
    );
    let state = root.join(".claude/squad/fx");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::create_dir_all(state.join("repos")).unwrap();
    let test = test.map_or(String::new(), |t| format!("  test:\n    command: {t}\n"));
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: fx\nspec:\n  pipeline: builtin\n  repos: [fx]\n{test}  worker:\n    jail: off\n{extra}"),
    )
    .unwrap();
    if let Some(m) = merge {
        fs::write(state.join("repos/fx.yaml"), m).unwrap();
    }
    fs::write(
        state.join("cards/add-done.md"),
        "---\ntitle: Add done.txt at the repo root\nrepo: fx\n---\nAdd a file done.txt at the repo root.\n",
    )
    .unwrap();
    fs::write(root.join("README.md"), "fixture\n").unwrap();
    sh(&dir, "git init -q --bare -b main origin.git");
    sh(
        &root,
        &format!(
            "git init -q -b main && git config user.email fx@example.test && git config user.name fx \
             && git config squad.forge github && git add -A && git commit -qm init \
             && git remote add origin {ORIGIN} && git config url.\"$PWD/../origin.git\".insteadOf {ORIGIN} \
             && git push -q origin main && git remote set-head origin main"
        ),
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

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn run_card(fx: &Fx) -> Value {
    for args in [&["apply", "fx"][..], &["run", "fx", "add-done"][..]] {
        let o = squad(fx, args);
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    }
    let wf = fx.root.join(".claude/squad/fx/workers/add-done.json");
    let read = || parse(&fs::read_to_string(&wf).unwrap_or_default()).unwrap_or(Value::Null);
    let t = Instant::now();
    while s(&read(), "status") == "running" && t.elapsed() < Duration::from_secs(60) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if let Ok(pid) = fs::read_to_string(fx.root.join(".claude/squad/fx/watch.pid")) {
        let _ = Command::new("/bin/kill").arg(pid.trim()).status();
    }
    read()
}

fn shipped(fx: &Fx, w: &Value) -> Value {
    let f = fx
        .root
        .join("runs")
        .join(s(w, "task_id"))
        .join("SHIPPED.json");
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn gh(fx: &Fx) -> String {
    fs::read_to_string(fx.dir.join("log/gh")).unwrap_or_default()
}

fn merges(fx: &Fx) -> usize {
    gh(fx).lines().filter(|l| l.starts_with("pr merge")).count()
}

#[test]
fn a_small_green_change_with_a_merge_block_is_merged_by_squad() {
    let on = "  ship:\n    body: sections\n    merge: rules\n";
    let fx = fixture("small", SMALL, Some(PASSES), Some(RULES), on);
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "mr_url"), PR_URL);
    assert_eq!(s(&w, "risk"), "low");
    assert_eq!(s(&w, "risk_why"), "low: 1 changed lines in 1 files");
    let reason = s(&w, "reason");
    assert!(
        reason.starts_with(&format!("merged {PR_URL} by squad rules")),
        "{reason}"
    );
    let sh = shipped(&fx, &w);
    assert_eq!(s(&sh, "merge_state"), "merged");
    assert_eq!(s(&sh, "risk"), "low");
    let commit = s(&sh, "commit");
    let want = format!("pr merge {PR_URL} --rebase --delete-branch --match-head-commit {commit}");
    assert!(gh(&fx).contains(&want), "{}", gh(&fx));
    let log = gh(&fx);
    assert!(
        log.contains("- Risk: low: 1 changed lines in 1 files"),
        "{log}"
    );
}

#[test]
fn a_change_over_two_hundred_lines_is_medium_and_waits_for_the_owner() {
    let fx = fixture("big", BIG, Some(PASSES), Some(RULES), ON);
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "risk"), "medium");
    assert_eq!(s(&w, "risk_why"), "medium: 300 changed lines, above 200");
    let reason = s(&w, "reason");
    assert!(
        reason.contains("risk medium is above merge.max_risk low"),
        "{reason}"
    );
    assert_eq!(s(&shipped(&fx, &w), "merge_state"), "held");
    assert_eq!(merges(&fx), 0);
}

#[test]
fn a_held_path_waits_for_the_owner() {
    let rules = format!("{RULES}  hold: [done.txt]\n");
    let fx = fixture("held", SMALL, Some(PASSES), Some(&rules), ON);
    let w = run_card(&fx);
    let reason = s(&w, "reason");
    assert!(
        reason.contains("done.txt is a held path (done.txt)"),
        "{reason}"
    );
    assert_eq!(merges(&fx), 0);
}

#[test]
fn with_no_merge_block_nothing_merges() {
    let fx = fixture("nomerge", SMALL, Some(PASSES), None, ON);
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    let reason = s(&w, "reason");
    assert!(
        reason.contains("has no merge: block, so squad merges nothing"),
        "{reason}"
    );
    assert_eq!(merges(&fx), 0);
}

#[test]
fn with_no_test_command_the_risk_is_high_and_nothing_merges() {
    let fx = fixture("untested", SMALL, None, Some(RULES), ON);
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "risk"), "high");
    assert_eq!(s(&w, "risk_why"), "high: criterion test is not-verified");
    assert_eq!(merges(&fx), 0);
}

#[test]
fn with_the_option_absent_squad_asks_the_forge_nothing_and_records_no_risk() {
    let fx = fixture("off", SMALL, Some(PASSES), Some(RULES), "");
    let w = run_card(&fx);
    assert_eq!(s(&w, "status"), "waits_owner", "{w:?}");
    assert_eq!(s(&w, "reason"), format!("opened {PR_URL}"));
    assert!(w.get("risk").is_none() && w.get("risk_why").is_none());
    let sh = shipped(&fx, &w);
    for k in ["risk", "risk_why", "target", "merge_state", "merge_why"] {
        assert!(sh.get(k).is_none(), "{k} in {sh:?}");
    }
    let log = gh(&fx);
    assert!(!log.contains("pr merge") && !log.contains("api "), "{log}");
}

#[test]
fn a_bad_option_value_is_refused_with_its_line() {
    let bad = "  ship:\n    merge: always\n";
    let fx = fixture("bad", SMALL, Some(PASSES), None, bad);
    let o = squad(&fx, &["validate", "fx"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        err.contains(":13: spec.ship.merge is always, not off or rules"),
        "{err}"
    );
}

#[test]
fn the_merge_example_in_the_config_doc_validates() {
    let doc = include_str!("../../../docs/config.md");
    let block = doc
        .split("```yaml builtin-merge\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .expect("docs/config.md has a ```yaml builtin-merge block");
    let fx = fixture("doc", SMALL, Some(PASSES), None, "");
    fs::write(
        fx.root.join(".claude/squad/fx/squad.yaml"),
        block.replace("name: blog", "name: fx"),
    )
    .unwrap();
    let o = squad(&fx, &["validate", "fx"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
}

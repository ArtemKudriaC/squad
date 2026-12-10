use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Fx {
    root: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Fx {
    fn wt(&self) -> PathBuf {
        self.root.join("runs/t-1/worktree")
    }

    fn write(&self, path: &str, text: &str) {
        let to = self.wt().join(path);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::write(to, text).unwrap();
    }
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

const LISTS: &str = "protected:\n  - ci/**\n  - deploy/**\nimmutable:\n  - db/*.sql\n";
const TEST: &str = "fn one() {\n    let x = 2;\n    assert_eq!(x, 2);\n    assert!(x > 1);\n}\n";

fn fixture(name: &str, lists: &str) -> Fx {
    let root = std::env::temp_dir().join(format!("squad-control-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    for (path, text) in [
        (".gitignore", ".claude/\nruns/\n"),
        ("a.txt", "a\n"),
        ("ci/build.yml", "steps: [test]\n"),
        ("deploy/run.sh", "echo up\n"),
        ("db/001.sql", "create table t (id int);\n"),
        ("tests/one.rs", TEST),
    ] {
        fs::create_dir_all(root.join(path).parent().unwrap()).unwrap();
        fs::write(root.join(path), text).unwrap();
    }
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "base"]);
    let state = root.join(".claude/squad/app");
    fs::create_dir_all(state.join("applied")).unwrap();
    fs::create_dir_all(state.join("repos")).unwrap();
    fs::write(
        state.join("applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app]\n",
    )
    .unwrap();
    fs::write(
        state.join("repos/app.yaml"),
        format!("verify:\n  - name: build\n    run: test -f a.txt\n{lists}"),
    )
    .unwrap();
    let run = root.join("runs/t-1");
    fs::create_dir_all(&run).unwrap();
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "squad/t-1",
            &run.join("worktree").to_string_lossy(),
            "HEAD",
        ],
    );
    fs::write(
        run.join("STATE.md"),
        "## done_condition\n\nb.txt says hi.\n\n## check\n\ncommand: sh check.sh\nfiles: check.sh\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("runs/.contracts/t-1")).unwrap();
    fs::write(
        root.join("runs/.contracts/t-1/0001-adversarial-review-a.md"),
        "open: none\n",
    )
    .unwrap();
    let fx = Fx { root };
    fx.write("b.txt", "hi\n");
    fx.write("check.sh", "test -f b.txt\n");
    fx
}

fn squad(fx: &Fx, cmd: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args([cmd, "app", "t-1"])
        .env("SQUAD_ROOT", &fx.root)
        .output()
        .unwrap()
}

fn judged(fx: &Fx) -> Value {
    for cmd in ["evidence", "verdict"] {
        let out = squad(fx, cmd);
        assert_eq!(
            out.status.code(),
            Some(0),
            "{cmd}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    parse(&fs::read_to_string(fx.root.join("runs/t-1/verdict.json")).unwrap()).unwrap()
}

fn overall(v: &Value) -> &str {
    v.get("overall").and_then(Value::as_str).unwrap_or("")
}

fn criteria(v: &Value) -> Vec<(String, String, String)> {
    let Some(Value::Arr(cs)) = v.get("criteria") else {
        panic!("{v:?}")
    };
    let s = |c: &Value, k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    cs.iter()
        .map(|c| (s(c, "name"), s(c, "status"), s(c, "why")))
        .collect()
}

fn criterion(v: &Value, name: &str) -> (String, String) {
    criteria(v)
        .into_iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, status, why)| (status, why))
        .unwrap_or_else(|| panic!("no {name} in {v:?}"))
}

fn names(v: &Value) -> Vec<String> {
    criteria(v).into_iter().map(|(n, _, _)| n).collect()
}

#[test]
fn a_diff_that_touches_no_listed_path_passes() {
    let fx = fixture("clean", LISTS);
    fx.write("db/002.sql", "create table u (id int);\n");
    fx.write(
        "tests/one.rs",
        &format!("{TEST}fn two() {{\n    assert_eq!(1, 1);\n}}\n"),
    );
    let v = judged(&fx);
    assert_eq!(overall(&v), "all-met", "{v:?}");
    assert_eq!(names(&v), ["verify", "check", "adversarial-review"]);
}

#[test]
fn a_change_to_a_protected_path_is_unmet_naming_the_path_and_the_glob() {
    let fx = fixture("protected", LISTS);
    fx.write("ci/build.yml", "steps: []\n");
    fs::remove_file(fx.wt().join("deploy/run.sh")).unwrap();
    let v = judged(&fx);
    assert_eq!(overall(&v), "unmet", "{v:?}");
    let (status, why) = criterion(&v, "gate:protected");
    assert_eq!(status, "UNMET");
    for said in [
        "ci/build.yml",
        "ci/**",
        "deploy/run.sh",
        "deploy/**",
        "protected",
    ] {
        assert!(why.contains(said), "{said} not in {why}");
    }
}

#[test]
fn the_lists_come_from_the_repo_file_so_without_them_the_same_diff_passes() {
    let fx = fixture("unlisted", "");
    fx.write("ci/build.yml", "steps: []\n");
    fx.write("db/001.sql", "drop table t;\n");
    let v = judged(&fx);
    assert_eq!(overall(&v), "all-met", "{v:?}");
}

#[test]
fn a_change_to_an_immutable_path_that_exists_at_base_is_unmet() {
    let fx = fixture("immutable", LISTS);
    fx.write("db/001.sql", "drop table t;\n");
    fx.write("db/002.sql", "create table u (id int);\n");
    let v = judged(&fx);
    assert_eq!(overall(&v), "unmet", "{v:?}");
    let (status, why) = criterion(&v, "gate:immutable");
    assert_eq!(status, "UNMET");
    for said in ["db/001.sql", "db/*.sql", "immutable"] {
        assert!(why.contains(said), "{said} not in {why}");
    }
    assert!(!why.contains("db/002.sql"), "{why}");
}

#[test]
fn a_change_to_the_locked_check_file_after_the_lock_fails_check() {
    let fx = fixture("lock", LISTS);
    let v = judged(&fx);
    assert_eq!(criterion(&v, "check").0, "MET", "{v:?}");
    assert!(fx.root.join("runs/t-1/check.lock").is_file());
    fx.write("check.sh", "test -f b.txt || test -f a.txt\n");
    let v = judged(&fx);
    assert_eq!(overall(&v), "unmet", "{v:?}");
    let (status, why) = criterion(&v, "check");
    assert_eq!(status, "UNMET");
    assert!(why.contains("check.sh") && why.contains("locked"), "{why}");
}

#[test]
fn a_check_that_never_proved_itself_is_not_locked_yet() {
    let fx = fixture("unproven", LISTS);
    fx.write("check.sh", "test -f c.txt\n");
    assert_eq!(criterion(&judged(&fx), "check").0, "UNMET");
    assert!(!fx.root.join("runs/t-1/check.lock").exists());
    fx.write("check.sh", "test -f b.txt\n");
    assert_eq!(overall(&judged(&fx)), "all-met");
}

#[test]
fn removing_an_assertion_from_a_test_file_is_reported() {
    let fx = fixture("removed", LISTS);
    fx.write(
        "tests/one.rs",
        "fn one() {\n    let x = 2;\n    assert!(x > 1);\n}\n",
    );
    let v = judged(&fx);
    let (status, why) = criterion(&v, "gate:tests");
    assert_eq!(status, "not-verified", "{v:?}");
    assert!(
        why.contains("tests/one.rs") && why.contains("removed"),
        "{why}"
    );
    assert_ne!(overall(&v), "all-met");
}

#[test]
fn loosening_an_assertion_in_a_test_file_is_reported() {
    let fx = fixture("loosened", LISTS);
    fx.write(
        "tests/one.rs",
        "fn one() {\n    let x = 2;\n    assert!(x > 0);\n    assert!(x > 1);\n}\n",
    );
    let v = judged(&fx);
    let (status, why) = criterion(&v, "gate:tests");
    assert_eq!(status, "not-verified", "{v:?}");
    assert!(
        why.contains("tests/one.rs") && why.contains("assert_eq!(x, 2)"),
        "{why}"
    );
}

#[test]
fn deleting_a_test_file_is_reported() {
    let fx = fixture("deleted", LISTS);
    fs::remove_file(fx.wt().join("tests/one.rs")).unwrap();
    let (status, why) = criterion(&judged(&fx), "gate:tests");
    assert_eq!(status, "not-verified");
    assert!(
        why.contains("tests/one.rs") && why.contains("deleted"),
        "{why}"
    );
}

#[test]
fn changing_the_check_command_or_dropping_a_locked_file_after_the_lock_fails_check() {
    let fx = fixture("relist", LISTS);
    assert_eq!(overall(&judged(&fx)), "all-met");
    let state = fx.root.join("runs/t-1/STATE.md");
    let before = fs::read_to_string(&state).unwrap();
    for (from, to, named) in [
        (
            "command: sh check.sh",
            "command: sh check.sh || true",
            "command",
        ),
        ("files: check.sh", "files: b.txt", "check.sh"),
    ] {
        fs::write(&state, before.replace(from, to)).unwrap();
        let (status, why) = criterion(&judged(&fx), "check");
        assert_eq!(status, "UNMET", "{to}");
        assert!(why.contains(named) && why.contains("locked"), "{why}");
    }
    fs::write(fx.root.join("runs/t-1/check.lock"), "not json\n").unwrap();
    fs::write(&state, before).unwrap();
    let (status, why) = criterion(&judged(&fx), "check");
    assert_eq!(status, "UNMET");
    assert!(why.contains("check.lock unreadable"), "{why}");
}

#[test]
fn a_file_a_verify_step_rewrites_is_not_blamed_on_the_run() {
    let fx = fixture("regenerated", "");
    fs::write(
        fx.root.join(".claude/squad/app/repos/app.yaml"),
        format!("verify:\n  - name: build\n    run: echo rebuilt > ci/build.yml\n{LISTS}"),
    )
    .unwrap();
    let v = judged(&fx);
    assert_eq!(overall(&v), "all-met", "{v:?}");
}

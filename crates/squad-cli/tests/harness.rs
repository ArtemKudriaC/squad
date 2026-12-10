use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const POINTS: [&str; 5] = ["inputs", "verdict", "mr", "exit", "scope"];

const STUB_KEEPS_THE_CONTRACT_UNLESS_STUB_BREAK_NAMES_A_POINT: &str = r#"squad=$1 root=$2 card=$3 key=$4
[ "$STUB_BREAK" = inputs ] && key=$SQUAD_KEY
test -f "$card" || exit 1
task="$key-$SQUAD_DISPATCH"
run="$root/runs/$task"
mkdir -p "$run"
overall=met
[ "$STUB_BREAK" = verdict ] && overall=passed
printf '{"schema": "squad.verdict/v1", "task_id": "%s", "overall": "%s", "criteria": [{"name": "test", "status": "MET"}]}\n' "$task" "$overall" > "$run/verdict.json"
end='"status": "verified", "reason": "no forge in a throwaway root"'
[ "$STUB_BREAK" = mr ] && end='"status": "waits_owner", "mr_url": "https://forge.example/app/pull/1", "reason": "opened"'
if [ "$STUB_SHIPS" = 1 ]; then
  printf '{"schema": "squad.shipped/v1", "task_id": "%s", "branch": "feat/hello", "commit": "7c5a081993c316380a91b680e4d33bd1746c030d", "mr_url": "https://forge.example/app/pull/1", "ts": "2026-12-10T12:00:00Z"}\n' "$task" > "$run/SHIPPED.json"
  end='"status": "waits_owner", "mr_url": "https://forge.example/app/pull/1", "reason": "opened"'
fi
"$squad" record "$SQUAD_PROJECT" "$key" --dispatch "$SQUAD_DISPATCH" --attempt "$SQUAD_ATTEMPT" \
  --json "{\"task_id\": \"$task\", \"pid\": null, $end}" > /dev/null || exit 1
[ "$STUB_BREAK" = scope ] && echo stray > "$root/stray.txt"
[ "$STUB_BREAK" = outside ] && echo stray > "${0%/*}/../outside.txt"
[ "$STUB_BREAK" = exit ] && exit 3
exit 0"#;

const FAKE_AGENT_DOES_WHAT_THE_CARD_ASKS: &str = "printf 'hello\\n' > HELLO.md";
const FAKE_JAIL_STARTS_THE_AGENT_AS_IS: &str = "if [ \"$1\" = -p ]; then shift 2; else while [ \"$1\" != -- ]; do shift; done; shift; fi\nexec \"$@\"";

const STUB_WORKER: &str =
    "  worker:\n    command: [stubs/harness, \"{squad}\", \"{root}\", \"{card}\", \"{key}\"]\n";

struct Fx {
    dir: PathBuf,
    root: PathBuf,
    bin: PathBuf,
}

impl Drop for Fx {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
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

fn fixture(name: &str, spec: &str) -> Fx {
    let dir = std::env::temp_dir().join(format!("squad-harness-t-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (root, bin) = (dir.join("proj"), dir.join("bin"));
    let state = root.join(".claude/squad/proj");
    for d in [&state, &bin, &root.join("stubs"), &dir.join("home")] {
        fs::create_dir_all(d).unwrap();
    }
    for tool in ["git", "sh", "mkdir", "sleep"] {
        std::os::unix::fs::symlink(real(tool), bin.join(tool)).unwrap();
    }
    script(&bin, "claude", FAKE_AGENT_DOES_WHAT_THE_CARD_ASKS);
    for jail in ["bwrap", "sandbox-exec"] {
        script(&bin, jail, FAKE_JAIL_STARTS_THE_AGENT_AS_IS);
    }
    script(
        &root.join("stubs"),
        "harness",
        STUB_KEEPS_THE_CONTRACT_UNLESS_STUB_BREAK_NAMES_A_POINT,
    );
    fs::write(
        state.join("squad.yaml"),
        format!("apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: proj\nspec:\n{spec}"),
    )
    .unwrap();
    let git = Command::new(real("git"))
        .args(["init", "-q"])
        .current_dir(&root)
        .output()
        .unwrap();
    assert!(git.status.success());
    let fx = Fx { dir, root, bin };
    let o = squad(&fx, &["apply", "proj"], &[]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    fx
}

fn squad(fx: &Fx, args: &[&str], env: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(&fx.root)
        .env_clear()
        .env("PATH", &fx.bin)
        .env("HOME", fx.dir.join("home"))
        .env("TMPDIR", &fx.dir)
        .env("SQUAD_ROOT", &fx.root)
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

fn check(fx: &Fx, env: &[(&str, &str)]) -> (i32, String) {
    let o = squad(fx, &["harness", "check", "proj", "--timeout", "60"], env);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    (o.status.code().unwrap_or(-1), text)
}

fn line<'a>(out: &'a str, point: &str) -> &'a str {
    out.lines()
        .find(|l| {
            l.starts_with(&format!("PASS {point}:")) || l.starts_with(&format!("FAIL {point}:"))
        })
        .unwrap_or_else(|| panic!("no line for point {point}:\n{out}"))
}

fn all_pass(out: &str) {
    for p in POINTS {
        assert!(line(out, p).starts_with("PASS"), "{p}:\n{out}");
    }
    assert!(out.contains("all 5 points pass"), "{out}");
}

#[test]
fn a_harness_that_keeps_the_contract_passes_every_point() {
    let fx = fixture("keeps", &format!("  repos: [proj]\n{STUB_WORKER}"));
    let (code, out) = check(&fx, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("squad.harness/v1-draft"), "{out}");
    assert!(
        out.contains("worker: stubs/harness {squad} {root} {card} {key}"),
        "{out}"
    );
    all_pass(&out);
    assert!(line(&out, "mr").contains("no merge request"), "{out}");
    let left: Vec<_> = fs::read_dir(&fx.dir)
        .unwrap()
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("squad-harness-")
        })
        .collect();
    assert!(
        left.is_empty(),
        "a passing check leaves its throwaway root behind"
    );
    assert!(
        !fx.root.join("runs").exists() && !fx.root.join(".claude/squad/proj/workers").exists(),
        "the check wrote into the real project"
    );
}

#[test]
fn a_harness_that_opens_a_merge_request_passes_mr() {
    let fx = fixture("ships", &format!("  repos: [proj]\n{STUB_WORKER}"));
    let (code, out) = check(&fx, &[("STUB_SHIPS", "1")]);
    assert_eq!(code, 0, "{out}");
    all_pass(&out);
    assert!(
        line(&out, "mr").contains("https://forge.example/app/pull/1, the same in SHIPPED.json"),
        "{out}"
    );
}

#[test]
fn each_broken_point_fails_by_name() {
    let fx = fixture("breaks", &format!("  repos: [proj]\n{STUB_WORKER}"));
    for point in POINTS {
        let (code, out) = check(&fx, &[("STUB_BREAK", point)]);
        assert_eq!(code, 1, "{point}:\n{out}");
        assert!(line(&out, point).starts_with("FAIL"), "{point}:\n{out}");
        assert!(out.contains("of 5 points fail"), "{point}:\n{out}");
        if point != "inputs" {
            for other in POINTS.iter().filter(|p| **p != point) {
                assert!(
                    line(&out, other).starts_with("PASS"),
                    "breaking {point} also failed {other}:\n{out}"
                );
            }
        }
        assert!(
            out.contains("kept "),
            "a failing check keeps its root for a look:\n{out}"
        );
    }
}

#[test]
fn a_broken_point_names_what_went_wrong() {
    let fx = fixture("why", &format!("  repos: [proj]\n{STUB_WORKER}"));
    let why = |point: &str| check(&fx, &[("STUB_BREAK", point)]).1;
    let out = why("verdict");
    assert!(line(&out, "verdict").contains("squad.verdict/v1"), "{out}");
    let out = why("mr");
    assert!(line(&out, "mr").contains("SHIPPED.json"), "{out}");
    let out = why("exit");
    assert!(line(&out, "exit").contains("exit 3"), "{out}");
    let out = why("scope");
    assert!(line(&out, "scope").contains("stray.txt"), "{out}");
    let out = why("inputs");
    assert!(line(&out, "inputs").contains("running"), "{out}");
}

#[test]
fn with_no_worker_command_it_checks_the_built_in_worker() {
    let fx = fixture("none", "  repos: [proj]\n");
    let (code, out) = check(&fx, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("worker: the built-in squad work"), "{out}");
    all_pass(&out);
    assert!(
        line(&out, "verdict").contains("met-with-unverified"),
        "{out}"
    );
}

#[test]
fn the_built_in_pipeline_passes_the_same_check() {
    let fx = fixture("builtin", "  pipeline: builtin\n  repos: [proj]\n");
    let (code, out) = check(&fx, &[]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("worker: the built-in squad work"), "{out}");
    all_pass(&out);
}

#[test]
fn a_worker_that_never_ends_fails_exit_after_the_timeout() {
    let fx = fixture(
        "hang",
        "  repos: [proj]\n  worker:\n    command: [sh, -c, \"while :; do :; done\"]\n",
    );
    let o = squad(&fx, &["harness", "check", "proj", "--timeout", "1"], &[]);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(o.status.code(), Some(1), "{out}");
    assert!(
        line(&out, "exit").contains("did not end within 1s"),
        "{out}"
    );
}

#[test]
fn bad_arguments_print_the_usage_and_exit_2() {
    let fx = fixture("usage", "  repos: [proj]\n");
    for args in [
        vec!["harness"],
        vec!["harness", "check"],
        vec!["harness", "check", "proj", "--timeout", "soon"],
        vec!["harness", "test", "proj"],
    ] {
        let o = squad(&fx, &args, &[]);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
        assert!(
            String::from_utf8_lossy(&o.stderr).contains("usage: squad harness check <project>"),
            "{args:?}"
        );
    }
    let o = squad(&fx, &["harness", "check", "nope"], &[]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("nope: no such project"));
}

#[test]
fn a_write_into_the_real_project_fails_scope() {
    let fx = fixture("outside", &format!("  repos: [proj]\n{STUB_WORKER}"));
    let (code, out) = check(&fx, &[("STUB_BREAK", "outside")]);
    assert_eq!(code, 1, "{out}");
    assert!(
        line(&out, "scope").starts_with("FAIL")
            && line(&out, "scope").contains("the project's own outside.txt"),
        "{out}"
    );
}

#[test]
fn a_timed_out_worker_leaves_no_process_behind() {
    let fx = fixture(
        "orphan",
        "  repos: [proj]\n  worker:\n    command: [sh, -c, \"trap '' TERM; (trap '' TERM; sleep 4317) & while :; do sleep 1; done\"]\n",
    );
    let o = squad(&fx, &["harness", "check", "proj", "--timeout", "1"], &[]);
    assert_eq!(o.status.code(), Some(1));
    let ps = Command::new("/bin/ps")
        .args(["-axo", "command"])
        .output()
        .unwrap();
    assert!(
        !String::from_utf8_lossy(&ps.stdout).contains("sleep 4317"),
        "the worker's child outlived the check"
    );
}

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const PYTHON_ADD_EVERY: &str = "{\n \"id\": \"s-1796299200-HEX4\",\n \"spec\": \"every 1d 09:30 standup @lead-app\",\n \"text\": \"standup @lead-app\",\n \"actor\": \"owner\",\n \"every\": 86400,\n \"next\": \"2026-12-04T09:30:00Z\",\n \"thread\": null,\n \"remind\": false\n}\n";
const PYTHON_ADD_IN: &str = "{\n \"id\": \"s-1796299200-HEX4\",\n \"spec\": \"in 2h check ci\",\n \"text\": \"check ci\",\n \"actor\": \"owner\",\n \"every\": null,\n \"next\": \"2026-12-03T14:00:00Z\",\n \"thread\": null,\n \"remind\": false\n}\n";
const PYTHON_ADD_AT: &str = "{\n \"id\": \"s-1796299200-HEX4\",\n \"spec\": \"at 2026-12-24T10:00 gifts\",\n \"text\": \"gifts\",\n \"actor\": \"lead-app\",\n \"every\": null,\n \"next\": \"2026-12-24T10:00:00Z\",\n \"thread\": \"t1\",\n \"remind\": false\n}\n";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-gapw-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn script(root: &Path, rel: &str, body: &str) {
    put(root, rel, body);
    fs::set_permissions(root.join(rel), fs::Permissions::from_mode(0o755)).unwrap();
}

fn aged(f: &Path, secs_ago: u64) {
    let t = SystemTime::now() - Duration::from_secs(secs_ago);
    fs::File::options()
        .write(true)
        .open(f)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

const ORPHANED_RUN: &str = r#"(/usr/bin/env -i "$@" <"$T/in" >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Out {
    let t = root.join("run");
    let _ = fs::remove_dir_all(&t);
    fs::create_dir_all(&t).unwrap();
    fs::write(t.join("in"), "").unwrap();
    let r = root.to_string_lossy();
    let mut vars = vec![
        "PATH=/usr/bin:/bin:/usr/sbin".to_string(),
        format!("HOME={r}/home"),
        "TZ=UTC".to_string(),
        format!("SQUAD_ROOT={r}"),
        format!("SQUAD_CLAUDE={r}/stub/claude"),
    ];
    vars.extend(env.iter().map(|(k, v)| format!("{k}={v}")));
    let st = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED_RUN)
        .arg("sh")
        .args(vars)
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .env_clear()
        .env("T", &t)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(root)
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
    let end = Instant::now() + Duration::from_secs(60);
    while !t.join("rc").is_file() {
        assert!(Instant::now() < end, "squad {args:?} did not end");
        std::thread::sleep(Duration::from_millis(10));
    }
    let read = |f: &str| fs::read_to_string(t.join(f)).unwrap_or_default();
    Out {
        code: read("rc").trim().parse().unwrap_or(-1),
        stdout: read("out"),
        stderr: read("err"),
    }
}

fn masked(s: &str) -> String {
    match s.find("\"id\": \"s-1796299200-") {
        Some(i) => {
            let at = i + "\"id\": \"s-1796299200-".len();
            format!("{}HEX4{}", &s[..at], &s[at + 4..])
        }
        None => s.to_string(),
    }
}

/// Args, env, and the Python output one `schedule add` must match.
type AddCase = (
    &'static [&'static str],
    &'static [(&'static str, &'static str)],
    &'static str,
);

#[test]
fn schedule_add_prints_what_bin_squad_printed_but_its_random_id() {
    let cases: [AddCase; 3] = [
        (
            &["add", "every", "1d", "09:30", "standup", "@lead-app"],
            &[],
            PYTHON_ADD_EVERY,
        ),
        (&["add", "in", "2h", "check", "ci"], &[], PYTHON_ADD_IN),
        (
            &["add", "at", "2026-12-24T10:00", "gifts", "--thread", "t1"],
            &[
                (
                    "CLAUDE_CODE_SESSION_ID",
                    "5e55e55e-0000-4000-8000-00000000000a",
                ),
                ("SQUAD_PROJECT", "app"),
            ],
            PYTHON_ADD_AT,
        ),
    ];
    for (i, (args, env, python)) in cases.into_iter().enumerate() {
        let root = tmp(&format!("add-{i}"));
        put(
            &root,
            ".claude/squad/app/SQUAD.md",
            "# squad: app\n\nrepos: app\n",
        );
        put(&root, ".claude/squad/app/watch.pid", "1\n");
        put(&root, ".claude/squad/app/threads/t1.events.jsonl", "{}\n");
        let mut env = env.to_vec();
        env.push(("SQUAD_NOW", "2026-12-03T12:00:00Z"));
        let o = squad(&root, &[&["schedule", "app"], args].concat(), &env);
        assert_eq!(o.code, 0, "{}", o.stderr);
        assert_eq!(masked(&o.stdout), python);
        let kept = fs::read_to_string(root.join(".claude/squad/app/schedules.json")).unwrap();
        assert!(
            kept.contains("\"items\": [\n  {\n   \"id\": \"s-1796299200-"),
            "{kept}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}

#[test]
fn a_watch_with_no_pass_command_does_the_rework_the_schedule_and_the_wake() {
    let root = tmp("watch");
    let d = ".claude/squad/p";
    script(
        &root,
        "stub/claude",
        &format!(
            "#!/bin/sh\ncase \"$1\" in agents) echo '[{{\"id\": \"lead-1\", \"pid\": {}}}]' ;; esac\nexit 0\n",
            std::process::id()
        ),
    );
    put(
        &root,
        &format!("{d}/SQUAD.md"),
        "# squad: p\n\nrepos: app\n",
    );
    put(&root, &format!("{d}/lead.id"), "lead-1\n");
    put(
        &root,
        &format!("{d}/applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/runner]\n",
    );
    script(
        &root,
        "bin/runner",
        "#!/bin/sh\ncat > /dev/null\necho '{\"argv\": [\"/bin/sh\", \"-c\", \"true\"], \"env\": {\"set\": {}, \"unset\": []}}'\n",
    );
    put(
        &root,
        &format!("{d}/cards/k.md"),
        "---\nrepo: app\n---\nx\n",
    );
    put(
        &root,
        &format!("{d}/workers/k.json"),
        "{\"key\": \"k\", \"repo\": \"app\", \"status\": \"waits_owner\", \"session\": \"s-1\", \"task_id\": \"t-k\", \"dispatch\": \"d0\", \"attempt\": 1}",
    );
    aged(&root.join(d).join("workers/k.json"), 120);
    put(&root, &format!("{d}/news/k.rework.md"), "add the column\n");
    put(
        &root,
        &format!("{d}/schedules.json"),
        r#"{"items": [{"id": "s1", "text": "standup now", "actor": "owner", "every": null, "next": "2000-01-01T00:00:00Z", "thread": null, "remind": false}]}"#,
    );
    put(&root, &format!("{d}/lead.asleep"), "lead-1\n");
    aged(&root.join(d).join("lead.asleep"), 60);

    let o = squad(&root, &["watch", "p"], &[]);

    let out = &o.stdout;
    assert_eq!(o.code, 0, "{out}{}", o.stderr);
    let lines: Vec<&str> = out.lines().collect();
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("k: a rework round from its card (resumed session s-1")),
        "{out}"
    );
    assert!(lines.contains(&"schedule s1: sent"), "{out}");
    assert!(lines.contains(&"p: the lead lead-1 is awake"), "{out}");
    assert!(!root.join(d).join("lead.asleep").exists());
    let _ = fs::remove_dir_all(&root);
}

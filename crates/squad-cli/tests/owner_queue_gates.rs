use squad_core::json::{parse, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const TOKEN: &str = "@ROOT@";
const ORPHANED: &str = r#"(/usr/bin/env -i "$@" <"$T/in" >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;

fn recorded() -> Value {
    let f = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/py/owner.json");
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn world(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-owner-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let rec = recorded();
    let Some(Value::Obj(before)) = rec.get("before") else {
        panic!("owner.json has a before map")
    };
    for (rel, v) in before {
        let f = d.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(&f, v.as_str().unwrap()).unwrap();
        if rel.starts_with("stub/") {
            fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    fs::create_dir_all(d.join("t")).unwrap();
    d
}

struct Out {
    exit: i32,
    stdout: String,
    stderr: String,
}

fn env_of(root: &Path, extra: &[(&str, &str)]) -> Vec<String> {
    let r = root.display();
    let mut vars = vec![
        format!("HOME={r}/home"),
        format!("PATH={r}/stub:/usr/bin:/bin"),
        format!("SQUAD_ROOT={r}/ai-core"),
        "SQUAD_NOW=2026-12-03T12:00:00Z".to_string(),
        "SQUAD_PID=4242".to_string(),
        "TZ=UTC".to_string(),
        format!("SQUAD_FORGE_COMMAND={r}/stub/forge"),
    ];
    vars.extend(extra.iter().map(|(k, v)| format!("{k}={v}")));
    vars
}

fn squad(root: &Path, argv: &[&str], extra: &[(&str, &str)]) -> Out {
    let t = root.join("t");
    for f in ["rc", "out", "err"] {
        let _ = fs::remove_file(t.join(f));
    }
    fs::write(t.join("in"), "").unwrap();
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED)
        .arg("sh")
        .args(env_of(root, extra))
        .arg(env!("CARGO_BIN_EXE_squad"))
        .args(argv)
        .env_clear()
        .env("T", &t)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(root.join("ai-core"))
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(started.success());
    let end = Instant::now() + Duration::from_secs(60);
    while !t.join("rc").is_file() {
        assert!(Instant::now() < end, "squad {argv:?} did not end in 60 s");
        std::thread::sleep(Duration::from_millis(10));
    }
    let tok = |f: &str| {
        let s = fs::read_to_string(t.join(f)).unwrap_or_default();
        let real = fs::canonicalize(root).unwrap();
        s.replace(&real.display().to_string(), TOKEN)
            .replace(&root.display().to_string(), TOKEN)
    };
    Out {
        exit: tok("rc").trim().parse().unwrap(),
        stdout: tok("out"),
        stderr: tok("err"),
    }
}

fn set_ui(root: &Path, ui: &str) {
    let shipped = root.join("ai-core/runs/2026-12-01-app-3/SHIPPED.json");
    let text = fs::read_to_string(&shipped).unwrap();
    let text = format!("{}, \"ui\": {ui}}}", text.trim_end().trim_end_matches('}'));
    fs::write(&shipped, text).unwrap();
}

#[test]
fn approve_of_a_ui_change_without_its_ui_test_is_refused() {
    let root = world("ui-test");
    set_ui(&root, "{\"needs_owner\": \"no UI test\"}");
    let out = squad(&root, &["decide", "app:mr-12", "approve"], &[]);
    assert_eq!(out.exit, 1);
    assert_eq!(
        out.stderr,
        "squad: app:mr-12 is a UI change with no UI test (needs-owner: no UI test): rework it with a test and \
         screenshots, or take it out of draft in the forge yourself\n"
    );
    assert!(!root.join("stub/forge.log").exists());
}

#[test]
fn approve_is_refused_when_the_description_lost_a_screenshot() {
    let root = world("shots");
    let url = "https://x/a.png";
    set_ui(&root, &format!("{{\"links\": {{\"docs/screenshots/a.png\": \"{url}\", \"docs/b.png\": \"https://x/b.png\"}}}}"));
    let forge = root.join("stub/forge");
    let text = fs::read_to_string(&forge).unwrap().replace(
        "  *) echo",
        "  *mr-description*) echo '{\"description\": \"no images here\"}' ;;\n  *) echo",
    );
    fs::write(&forge, text).unwrap();
    let out = squad(&root, &["decide", "app:mr-12", "approve"], &[]);
    assert_eq!(out.exit, 1);
    assert_eq!(
        out.stderr,
        format!(
            "squad: app:mr-12 is a UI change whose description no longer embeds 1 of its 1 screenshots (first: \
             {url}): put the ## Screenshots section back, or rework it\n"
        )
    );
    let kept = fs::read_to_string(&forge)
        .unwrap()
        .replace("no images here", &format!("![a]({url})"));
    fs::write(&forge, kept).unwrap();
    let ok = squad(&root, &["decide", "app:mr-12", "approve"], &[]);
    assert_eq!(ok.exit, 0, "{}", ok.stderr);
}

#[test]
fn approve_of_a_lead_md_proposal_commits_its_diff_alone() {
    let root = world("lead-md");
    let ai = root.join("ai-core");
    let git = |args: &[&str]| {
        let o = Command::new("git")
            .arg("-C")
            .arg(&ai)
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    fs::write(ai.join(".claude/squad/app/LEAD.md"), "old\n").unwrap();
    git(&["add", ".claude/squad/app/LEAD.md"]);
    git(&["commit", "-q", "-m", "lead"]);
    let diff = "--- a/.claude/squad/app/LEAD.md\n+++ b/.claude/squad/app/LEAD.md\n@@ -1 +1 @@\n-old\n+new\n";
    let p =
        format!("# New lead rules\n\ntarget: .claude/squad/app/LEAD.md\n\n```diff\n{diff}```\n");
    fs::write(
        ai.join(".claude/squad/app/proposals/2026-12-02-lead-md-new.md"),
        p,
    )
    .unwrap();
    let out = squad(
        &root,
        &["decide", "app:proposal-2026-12-02-lead-md-new", "approve"],
        &[],
    );
    assert_eq!(out.exit, 0, "{}", out.stderr);
    let head = git(&["rev-parse", "--short", "HEAD"]);
    assert!(
        out.stdout.contains(&format!(
            "\"message\": \".claude/squad/app/LEAD.md committed as {}\"",
            head.trim()
        )),
        "{}",
        out.stdout
    );
    assert_eq!(
        fs::read_to_string(ai.join(".claude/squad/app/LEAD.md")).unwrap(),
        "new\n"
    );
    let subject = git(&["log", "-1", "--format=%s"]);
    assert_eq!(
        subject.trim(),
        "squad: app LEAD.md, New lead rules (the owner approved app:proposal-2026-12-02-lead-md-new)"
    );
}

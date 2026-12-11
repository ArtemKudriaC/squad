use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const ORPHANED: &str = r#"(/usr/bin/env -i "$@" </dev/null >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;

struct Ran {
    code: String,
    out: String,
    err: String,
}

fn world(name: &str) -> PathBuf {
    let d = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("squad-chats-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("t")).unwrap();
    put(&d, "app/SQUAD.md", "# squad: app\n\nrepos: app\n");
    put(&d, "api/SQUAD.md", "# squad: api\n\nrepos: api\n");
    d
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(".claude/squad").join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

fn state(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(".claude/squad").join(rel)).unwrap_or_default()
}

fn squad(root: &Path, args: &[&str], env: &[(&str, &str)]) -> Ran {
    let t = root.join("t");
    let _ = fs::remove_file(t.join("rc"));
    let mut vars = vec![
        format!("SQUAD_ROOT={}", root.display()),
        format!("HOME={}", root.display()),
        "PATH=/usr/bin:/bin".to_string(),
        "TZ=UTC".to_string(),
    ];
    vars.extend(env.iter().map(|(k, v)| format!("{k}={v}")));
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED)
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
    assert!(started.success());
    let end = Instant::now() + Duration::from_secs(60);
    while !t.join("rc").is_file() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let read = |f: &str| fs::read_to_string(t.join(f)).unwrap_or_default();
    Ran {
        code: read("rc").trim().to_string(),
        out: read("out"),
        err: read("err"),
    }
}

fn json(r: &Ran) -> Value {
    parse(r.out.trim()).unwrap_or_else(|e| panic!("{e}: {} {}", r.out, r.err))
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn strs(v: &Value, k: &str) -> Vec<String> {
    match v.get(k) {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect(),
        _ => panic!("no {k} list in {v:?}"),
    }
}

fn inbox(root: &Path, p: &str) -> usize {
    fs::read_dir(root.join(".claude/squad").join(p).join("inbox"))
        .map(|d| d.count())
        .unwrap_or(0)
}

#[test]
fn a_channel_takes_a_responder_at_creation_and_a_command_changes_it() {
    let root = world("set");
    let r = squad(
        &root,
        &["channel", "team", "--responder", "app", "Talk", "shop"],
        &[],
    );
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(
        state(&root, "team/SQUAD.md"),
        "# squad: team\n\nchannel: free\nresponder: app\n\nTalk shop\n"
    );
    let v = json(&squad(&root, &["channel", "team", "--json"], &[]));
    assert_eq!(s(&v, "responder"), "app");
    assert_eq!(strs(&v, "members"), ["owner", "lead-app"]);
    let r = squad(&root, &["channel", "team", "--responder", "api"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(s(&json(&r), "responder"), "api");
    assert_eq!(
        state(&root, "team/SQUAD.md"),
        "# squad: team\n\nchannel: free\nresponder: api\n\nTalk shop\n"
    );
    let r = squad(&root, &["channel", "team", "--responder", "none"], &[]);
    assert_eq!(json(&r).get("responder"), Some(&Value::Null));
    assert_eq!(
        state(&root, "team/SQUAD.md"),
        "# squad: team\n\nchannel: free\n\nTalk shop\n"
    );
    for args in [
        vec!["channel", "team", "--responder", "ghost"],
        vec!["channel", "team", "--responder", "team"],
        vec!["channel", "other", "--responder", "ghost", "x"],
        vec!["channel", "app", "--json"],
    ] {
        let r = squad(&root, &args, &[]);
        assert_eq!(r.code, "1", "{args:?}");
        assert_eq!(r.err.lines().count(), 1, "{}", r.err);
    }
    assert!(!root.join(".claude/squad/other").exists());
}

#[test]
fn a_message_with_no_mention_goes_to_the_responder_and_a_mention_wins() {
    let root = world("route");
    squad(
        &root,
        &["channel", "team", "--responder", "app", "Talk"],
        &[],
    );
    let r = squad(&root, &["post", "team", "-", "status please"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    let v = json(&r);
    assert_eq!(strs(&v, "leads"), ["lead-app"]);
    assert_eq!((inbox(&root, "app"), inbox(&root, "api")), (1, 0));
    let t = s(&v, "thread");
    let r = squad(&root, &["post", "team", &t, "now @api and @app look"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(strs(&json(&r), "leads"), ["lead-api", "lead-app"]);
    assert_eq!((inbox(&root, "app"), inbox(&root, "api")), (2, 1));
    let r = squad(&root, &["post", "team", &t, "only @api"], &[]);
    assert_eq!(strs(&json(&r), "leads"), ["lead-api"]);
    assert_eq!((inbox(&root, "app"), inbox(&root, "api")), (2, 2));
    let v = json(&squad(&root, &["channel", "team"], &[]));
    assert_eq!(strs(&v, "members"), ["owner", "lead-app", "lead-api"]);
}

#[test]
fn an_unknown_mention_is_refused_before_anything_is_written() {
    let root = world("unknown");
    squad(
        &root,
        &["channel", "team", "--responder", "app", "Talk"],
        &[],
    );
    let r = squad(&root, &["post", "team", "-", "hi @nobody"], &[]);
    assert_eq!(r.code, "1");
    assert!(r.err.contains("no member @nobody"), "{}", r.err);
    assert!(!root.join(".claude/squad/team/threads").exists());
    assert_eq!(inbox(&root, "app"), 0);
}

#[test]
fn a_channel_without_a_responder_keeps_refusing_the_owner() {
    let root = world("none");
    squad(&root, &["channel", "team", "Talk"], &[]);
    let r = squad(&root, &["post", "team", "-", "hi"], &[]);
    assert_eq!(r.code, "1");
    assert!(
        r.err.contains("a free channel's thread session"),
        "{}",
        r.err
    );
    let r = squad(&root, &["post", "team", "-", "hi @app"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(strs(&json(&r), "leads"), ["lead-app"]);
}

fn refused_unwritten(root: &Path, said: &str) -> String {
    let r = squad(root, &["post", "team", "-", said], &[]);
    assert_eq!(r.code, "1", "{said}: {}", r.out);
    assert_eq!(r.err.lines().count(), 1, "{}", r.err);
    assert!(!root.join(".claude/squad/team/threads").exists(), "{said}");
    r.err
}

#[test]
fn a_mention_ends_at_a_word_boundary() {
    let root = world("boundary");
    squad(
        &root,
        &["channel", "team", "--responder", "app", "Talk"],
        &[],
    );
    for said in [
        "@app_server up",
        "@aPP up",
        "@api/v2 up",
        "@appx up",
        "@app2 up",
    ] {
        assert!(
            refused_unwritten(&root, said).contains("no member @"),
            "{said}"
        );
    }
    for said in [
        "@api, up",
        "@api. up",
        "@api: up",
        "(@api) up",
        "@api? up",
        "@api!",
    ] {
        let r = squad(&root, &["post", "team", "-", said], &[]);
        assert_eq!(r.code, "0", "{said}: {}", r.err);
        assert_eq!(strs(&json(&r), "leads"), ["lead-api"], "{said}");
    }
}

#[test]
fn a_project_name_in_code_is_not_a_mention() {
    let root = world("code");
    squad(
        &root,
        &["channel", "team", "--responder", "app", "Talk"],
        &[],
    );
    for said in ["run `@api` here", "```\n@api\n```\nlook"] {
        let r = squad(&root, &["post", "team", "-", said], &[]);
        assert_eq!(r.code, "0", "{said}: {}", r.err);
        assert_eq!(strs(&json(&r), "leads"), ["lead-app"], "{said}");
    }
    assert_eq!(inbox(&root, "api"), 0);
}

#[test]
fn a_message_that_reaches_no_lead_goes_to_the_responder_or_is_refused() {
    let root = world("noleads");
    squad(
        &root,
        &["channel", "team", "--responder", "app", "Talk"],
        &[],
    );
    squad(&root, &["channel", "team2", "Other"], &[]);
    assert!(refused_unwritten(&root, "see @team2").contains("no member @team2"));
    let r = squad(&root, &["post", "team", "-", "@reviewer and @ci look"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(strs(&json(&r), "leads"), ["lead-app"]);
    squad(&root, &["channel", "team", "--responder", "none"], &[]);
    let r = squad(&root, &["post", "team", "-", "@reviewer look"], &[]);
    assert_eq!(r.code, "1");
    assert_eq!(
        strs(&json(&squad(&root, &["channel", "team"], &[])), "members"),
        ["owner", "reviewer", "ci"]
    );
}

#[test]
fn the_project_alias_works_only_in_a_channel() {
    let root = world("alias");
    let r = squad(&root, &["post", "app", "-", "ping @api"], &[]);
    assert_eq!(r.code, "1");
    assert!(r.err.contains("no member @api"), "{}", r.err);
    assert_eq!(inbox(&root, "api"), 0);
    let r = squad(&root, &["post", "app", "-", "ping @lead-api"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(inbox(&root, "api"), 1);
}

#[test]
fn the_responder_option_takes_an_equals_sign_and_an_option_is_no_instruction() {
    let root = world("eq");
    let r = squad(&root, &["channel", "team", "--responder=api", "Talk"], &[]);
    assert_eq!(r.code, "0", "{}", r.err);
    assert_eq!(
        state(&root, "team/SQUAD.md"),
        "# squad: team\n\nchannel: free\nresponder: api\n\nTalk\n"
    );
    let r = squad(&root, &["channel", "team", "--responder=app"], &[]);
    assert_eq!(s(&json(&r), "responder"), "app");
    let r = squad(&root, &["channel", "other", "--bogus", "Talk"], &[]);
    assert_eq!(r.code, "1");
    assert!(!root.join(".claude/squad/other").exists());
}

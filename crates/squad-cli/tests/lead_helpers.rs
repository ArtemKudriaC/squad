use squad_adapters::lead;
use squad_core::json::{dumps, parse, Value};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

const CAP: usize = 24 * 1024;
const RECORDED_ON: &str = "2026-12-04T12:00:00Z";

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/lead-helpers")
}

fn raw_fixture(name: &str) -> Value {
    let f = fixtures_dir().join(format!("{name}.json"));
    parse(&fs::read_to_string(f).unwrap()).unwrap()
}

fn fake_tokens(case: &Value) -> Vec<(String, String)> {
    obj(case.get("fake").unwrap_or(&Value::Null))
        .iter()
        .map(|(ph, parts)| {
            let Value::Arr(parts) = parts else {
                panic!("{ph}: the parts are a list")
            };
            let token: String = parts.iter().map(|p| p.as_str().unwrap()).collect();
            (ph.clone(), token)
        })
        .collect()
}

fn with_tokens(v: &Value, tokens: &[(String, String)]) -> Value {
    match v {
        Value::Str(t) => Value::Str(
            tokens
                .iter()
                .fold(t.clone(), |t, (ph, token)| t.replace(ph, token)),
        ),
        Value::Arr(a) => Value::Arr(a.iter().map(|x| with_tokens(x, tokens)).collect()),
        Value::Obj(m) => Value::Obj(
            m.iter()
                .map(|(k, x)| (k.clone(), with_tokens(x, tokens)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn fixture(name: &str) -> Value {
    let case = raw_fixture(name);
    with_tokens(&case, &fake_tokens(&case))
}

fn obj(v: &Value) -> &[(String, Value)] {
    match v {
        Value::Obj(m) => m,
        _ => &[],
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-lead-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn write_all(root: &Path, files: &Value) {
    for (rel, text) in obj(files) {
        let f = root.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        fs::write(f, text.as_str().unwrap()).unwrap();
    }
}

fn git(root: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn materialize(case: &Value, name: &str) -> PathBuf {
    let root = tmp(name);
    write_all(&root, case.get("git").unwrap());
    write_all(&root, case.get("files").unwrap());
    git(&root, &["init", "-q"]);
    let committed: Vec<&str> = obj(case.get("git").unwrap())
        .iter()
        .map(|(k, _)| k.as_str())
        .collect();
    if !committed.is_empty() {
        git(&root, &[&["add"][..], &committed].concat());
        git(&root, &["commit", "-qm", "seed"]);
    }
    root
}

fn squad(root: &Path, argv: &[&str], stdin: &str) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(argv)
        .current_dir(root)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", root)
        .env("HOME", root.join("home"))
        .env("CLAUDE_CONFIG_DIR", root.join("home/.claude"))
        .env("CLAUDE_CODE_SESSION_ID", "s-1")
        .env("SQUAD_NOW", RECORDED_ON)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("TZ", "UTC")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    feed(c.spawn().unwrap(), stdin)
}

fn feed(mut child: Child, stdin: &str) -> Output {
    let w = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    if let Err(e) = w {
        assert_eq!(
            e.kind(),
            ErrorKind::BrokenPipe,
            "stdin write failed; only a closed pipe (the child read all it needed) is fine: {e}"
        );
    }
    child.wait_with_output().unwrap()
}

#[test]
fn feed_accepts_a_command_that_exits_before_it_reads_stdin() {
    let child = Command::new("true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let more_than_any_pipe_buffer = "x".repeat(1 << 20);
    assert!(feed(child, &more_than_any_pipe_buffer).status.success());
}

fn argv(case: &Value) -> Vec<&str> {
    match case.get("argv") {
        Some(Value::Arr(a)) => a.iter().map(|x| x.as_str().unwrap()).collect(),
        _ => panic!("no argv"),
    }
}

fn files_under(root: &Path, d: &Path, out: &mut Vec<(String, String)>) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.map(|e| e.unwrap().path()) {
        let rel = e.strip_prefix(root).unwrap().to_string_lossy().into_owned();
        if rel == ".git" || rel == "home" {
            continue;
        }
        if e.is_dir() {
            files_under(root, &e, out);
        } else {
            out.push((rel, fs::read_to_string(&e).unwrap_or_default()));
        }
    }
}

fn wrote(root: &Path, case: &Value) -> Vec<(String, String)> {
    let mut before: Vec<(String, String)> = obj(case.get("git").unwrap())
        .iter()
        .chain(obj(case.get("files").unwrap()))
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    before.sort();
    let mut now = Vec::new();
    files_under(root, root, &mut now);
    now.retain(|x| !before.contains(x));
    now.sort();
    now
}

fn replay(name: &str, tag: &str) -> (Value, Output, Vec<(String, String)>) {
    let case = fixture(name);
    let root = materialize(&case, &format!("{tag}-{name}"));
    let out = squad(&root, &argv(&case), s(&case, "stdin"));
    let made = wrote(&root, &case);
    let _ = fs::remove_dir_all(&root);
    (case, out, made)
}

fn kind(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(_) => "bool".into(),
        Value::Num(_) => "number".into(),
        Value::Str(_) => "string".into(),
        Value::Arr(a) => format!("[{}]", a.first().map(kind).unwrap_or_default()),
        Value::Obj(m) => {
            let fields: Vec<String> = m.iter().map(|(k, v)| format!("{k}:{}", kind(v))).collect();
            format!("{{{}}}", fields.join(","))
        }
    }
}

fn same_shape(want: &Value, got: &Value) {
    let (Value::Arr(w), Value::Arr(g)) = (want, got) else {
        panic!("not lists: {want:?} {got:?}");
    };
    assert!(!g.is_empty(), "the binary printed an empty list");
    let shapes = |a: &[Value]| -> Vec<String> {
        let mut k: Vec<String> = a
            .iter()
            .map(|x| {
                kind(&Value::Obj(
                    obj(x)
                        .iter()
                        .map(|(k, v)| {
                            (
                                k.clone(),
                                if matches!(v, Value::Null) {
                                    Value::str("")
                                } else {
                                    v.clone()
                                },
                            )
                        })
                        .collect(),
                ))
            })
            .collect();
        k.dedup();
        k
    };
    assert_eq!(
        shapes(g),
        shapes(w),
        "keys and types differ from the recording"
    );
}

fn wanted_writes(case: &Value) -> Vec<(String, String)> {
    let mut w: Vec<(String, String)> = obj(case.get("wrote").unwrap())
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    w.sort();
    w
}

#[test]
fn context_prints_the_recorded_bytes() {
    for name in ["context", "context-capped", "context-text"] {
        let (case, out, made) = replay(name, "bytes");
        assert_eq!(out.status.code(), Some(0), "{name}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            s(&case, "stdout"),
            "{name}: stdout"
        );
        assert_eq!(
            made,
            wanted_writes(&case),
            "{name}: memory.md as the recording rewrote it"
        );
    }
}

#[test]
fn context_json_matches_the_recorded_keys_and_types_and_holds_the_24_kb_cap() {
    for name in ["context", "context-capped"] {
        let (case, out, _) = replay(name, "shape");
        let got = parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
        same_shape(&parse(s(&case, "stdout")).unwrap(), &got);
        let Value::Arr(parts) = got else { panic!() };
        let total: usize = parts
            .iter()
            .map(|p| s(p, "text").chars().count())
            .sum::<usize>()
            + 2 * (parts.len() - 1);
        assert!(total <= CAP, "{name}: {total} characters");
        if name == "context-capped" {
            assert_eq!(total, CAP, "the cut fills the cap, as squad-guard's does");
        }
    }
}

#[test]
fn context_refuses_a_project_that_is_not_a_slug() {
    let root = tmp("ctx-bad");
    let out = squad(&root, &["context", "../x", "--json"], "");
    let _ = fs::remove_dir_all(&root);
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
}

#[test]
fn propose_writes_and_refuses_as_recorded() {
    for name in ["propose", "propose-new-file", "propose-bad-slug"] {
        let (case, out, made) = replay(name, "propose");
        let want_exit = case.get("exit").and_then(Value::as_f64).unwrap() as i32;
        assert_eq!(out.status.code(), Some(want_exit), "{name}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            s(&case, "stdout"),
            "{name}: stdout"
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            s(&case, "stderr"),
            "{name}: stderr"
        );
        assert_eq!(made, wanted_writes(&case), "{name}: the proposal file");
    }
}

#[test]
fn propose_refuses_every_slug_that_is_not_lowercase_kebab() {
    let case = fixture("propose");
    for bad in ["Bad", "a_b", "-x", "x", "../x", "lead-md-A", "a b"] {
        let root = materialize(&case, "bad-slug");
        let out = squad(&root, &["propose", "app", bad, "t"], "text\n");
        let made = wrote(&root, &case);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(out.status.code(), Some(1), "{bad}");
        assert_eq!(
            String::from_utf8_lossy(&out.stderr),
            "squad: the slug is kebab-case, like `risk-of-docs-only`\n",
            "{bad}"
        );
        assert!(made.is_empty(), "{bad} wrote {made:?}");
    }
}

#[test]
fn propose_with_a_plain_slug_writes_the_template_and_says_what_to_fill() {
    let case = fixture("propose");
    let root = materialize(&case, "plain");
    let out = squad(
        &root,
        &["propose", "app", "risk-of-docs", "Docs", "risk"],
        "",
    );
    let again = squad(&root, &["propose", "app", "risk-of-docs", "Docs"], "");
    let made = wrote(&root, &case);
    let _ = fs::remove_dir_all(&root);
    let rel = ".claude/squad/app/proposals/2026-12-04-risk-of-docs.md";
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{rel}\n"));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        format!("squad: fill target:, Что, Почему and the diff in {rel}; the owner sees it only once the diff is filled\n")
    );
    assert_eq!(made.len(), 1);
    assert!(made[0]
        .1
        .starts_with("# Docs risk\n\ntarget: (the file the change would edit)\nauthor: s-1\n"));
    assert_eq!(again.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&again.stderr),
        format!("squad: {rel} exists; pick another slug\n")
    );
}

#[test]
fn propose_refuses_an_md_text_that_changes_nothing_is_empty_or_holds_a_fence() {
    let case = fixture("propose");
    let lead = s(case.get("git").unwrap(), ".claude/squad/app/LEAD.md").to_string();
    for (stdin, want) in [
        (lead.as_str(), "squad: .claude/squad/app/LEAD.md at HEAD already says that\n"),
        (" \n", "squad: a lead-md proposal takes the whole new LEAD.md text on stdin\n"),
        ("a\n```\n", "squad: the LEAD.md text holds a ``` fence, where the proposal's diff block would end\n"),
    ] {
        let root = materialize(&case, "md-refused");
        let out = squad(&root, &["propose", "app", "lead-md-x", "t"], stdin);
        let made = wrote(&root, &case);
        let _ = fs::remove_dir_all(&root);
        assert_eq!(out.status.code(), Some(1), "{want}");
        assert_eq!(String::from_utf8_lossy(&out.stderr), want);
        assert!(made.is_empty());
    }
}

fn put(root: &Path, rel: &str, text: &str) {
    let f = root.join(rel);
    fs::create_dir_all(f.parent().unwrap()).unwrap();
    fs::write(f, text).unwrap();
}

#[test]
fn commands_lists_the_project_and_user_skill_and_command_folders_in_the_recorded_shape() {
    let root = tmp("commands");
    put(
        &root,
        ".claude/skills/lead/SKILL.md",
        "---\nname: lead\ndescription: \"Lead a squad\"\nargument-hint: <project>\n---\nbody\n",
    );
    put(&root, ".claude/skills/no-skill-file/notes.md", "x\n");
    put(
        &root,
        ".claude/commands/ship/now.md",
        "# Ship it now\n\nsteps\n",
    );
    put(
        &root,
        "home/.claude/commands/mine.md",
        "---\ndescription: >\n  My own\n---\nbody\n",
    );
    put(
        &root,
        "home/.claude/skills/lead/SKILL.md",
        "---\nname: lead\ndescription: the user's copy\n---\n",
    );
    let out = squad(&root, &["commands", "--json"], "");
    let empty = tmp("commands-empty");
    let none = squad(&empty, &["commands", "--json"], "");
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&empty);
    assert_eq!(out.status.code(), Some(0));
    let got = parse(&String::from_utf8_lossy(&out.stdout)).unwrap();
    same_shape(&parse(s(&fixture("commands"), "stdout")).unwrap(), &got);
    let Value::Arr(all) = &got else {
        panic!("not a list")
    };
    let skills: Vec<Value> = all
        .iter()
        .filter(|c| {
            obj(c)
                .iter()
                .any(|(k, v)| k == "source" && *v != Value::str("squad"))
        })
        .cloned()
        .collect();
    assert_eq!(
        format!("{}\n", dumps(&Value::Arr(skills), None)),
        "[{\"name\": \"lead\", \"description\": \"Lead a squad\", \"argument_hint\": \"<project>\", \"source\": \"project\"}, \
{\"name\": \"ship:now\", \"description\": \"Ship it now\", \"argument_hint\": \"\", \"source\": \"project\"}, \
{\"name\": \"mine\", \"description\": \"My own\", \"argument_hint\": \"\", \"source\": \"user\"}]\n"
    );
    let squad_own = |v: &Value| -> Vec<String> {
        let Value::Arr(a) = v else {
            panic!("not a list")
        };
        a.iter()
            .filter(|c| {
                obj(c)
                    .iter()
                    .any(|(k, v)| k == "source" && *v == Value::str("squad"))
            })
            .map(|c| match obj(c).iter().find(|(k, _)| k == "name") {
                Some((_, Value::Str(n))) => n.clone(),
                _ => panic!("no name"),
            })
            .collect()
    };
    let own = squad_own(&parse(&String::from_utf8_lossy(&none.stdout)).unwrap());
    assert_eq!(
        own,
        squad_own(&got),
        "squad's own list does not depend on skills"
    );
    assert!(own.contains(&"status".to_string()), "{own:?}");
    let main = include_str!("../src/main.rs");
    let api = include_str!("../src/api.rs");
    for name in &own {
        let quoted = format!("\"{}\"", name.split(' ').next().unwrap_or(name));
        assert!(
            main.contains(&quoted) || api.contains(&quoted),
            "squad commands lists {name}, which the binary does not dispatch"
        );
    }
}

#[test]
fn propose_refuses_a_diff_whose_old_lines_hold_a_fence() {
    let mut case = fixture("propose");
    if let Some(Value::Obj(g)) = case.get("git").cloned().as_mut() {
        for (k, v) in g.iter_mut() {
            if k.ends_with("LEAD.md") {
                *v = Value::str("# lead\n\n```\ncode\n```\nold\n");
            }
        }
        case.set("git", Value::Obj(g.clone()));
    }
    let root = materialize(&case, "old-fence");
    let out = squad(
        &root,
        &["propose", "app", "lead-md-x", "t"],
        "# lead\n\nnew\n",
    );
    let made = wrote(&root, &case);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "squad: .claude/squad/app/LEAD.md at HEAD holds a ``` fence near the change, where the proposal's diff block would end\n"
    );
    assert!(made.is_empty());
}

#[test]
fn propose_refuses_a_repo_that_is_not_a_project_name_and_keeps_a_title_verbatim() {
    let case = fixture("propose");
    let root = materialize(&case, "repo-title");
    let bad = squad(&root, &["propose", "../x", "risk-a", "t"], "");
    let ok = squad(
        &root,
        &["propose", "app", "risk-a", "Fix {author} and {title}"],
        "",
    );
    let made = wrote(&root, &case);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(bad.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&bad.stderr),
        "squad: the repo is a project name, like `cockpit`\n"
    );
    assert_eq!(ok.status.code(), Some(0));
    assert_eq!(made.len(), 1);
    assert!(made[0].1.starts_with(
        "# Fix {author} and {title}\n\ntarget: (the file the change would edit)\nauthor: s-1\n"
    ));
}

#[test]
fn context_without_squad_now_drops_an_expired_line_by_todays_date() {
    let root = tmp("ctx-today");
    put(
        &root,
        ".claude/squad/app/memory.md",
        "# memory: app\n\nold until 2000-01-01\nnew until 2999-01-01\n",
    );
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["context", "app"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("SQUAD_ROOT", &root)
        .output()
        .unwrap();
    let left = fs::read_to_string(root.join(".claude/squad/app/memory.md")).unwrap();
    let _ = fs::remove_dir_all(&root);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(left, "# memory: app\n\nnew until 2999-01-01\n");
}

#[cfg(unix)]
#[test]
fn commands_survives_a_symlink_loop_in_a_command_folder() {
    let root = tmp("commands-loop");
    put(&root, ".claude/commands/a.md", "A\n");
    std::os::unix::fs::symlink("..", root.join(".claude/commands/self")).unwrap();
    let out = squad(&root, &["commands", "--json"], "");
    let _ = fs::remove_dir_all(&root);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).starts_with(
        "[{\"name\": \"a\", \"description\": \"A\", \"argument_hint\": \"\", \"source\": \"project\"}, {\"name\": \"status\""
    ));
}

#[test]
fn context_removes_each_secret_and_expired_line_as_recorded() {
    let (case, out, made) = replay("context-secrets", "secrets");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), s(&case, "stdout"));
    let want = wanted_writes(&case);
    assert_eq!(want.len(), 1);
    assert_eq!(made, want, "memory.md as the recording rewrote it");
}

fn no_secret_shape(text: &str) -> bool {
    lead::clean_memory(text, "0000-00-00") == text
}

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Str(t) => out.push(t.clone()),
        Value::Arr(a) => a.iter().for_each(|x| strings(x, out)),
        Value::Obj(m) => m.iter().for_each(|(k, x)| {
            out.push(k.clone());
            strings(x, out)
        }),
        _ => {}
    }
}

#[test]
fn no_fixture_holds_a_secret_shape_but_each_fake_token_is_one() {
    let mut texts = vec![(
        "lead_helpers.rs".to_string(),
        include_str!("lead_helpers.rs").to_string(),
    )];
    let mut tokens = Vec::new();
    for e in fs::read_dir(fixtures_dir()).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        texts.push((name.clone(), fs::read_to_string(&p).unwrap()));
        let case = raw_fixture(&name);
        let mut values = Vec::new();
        strings(&case, &mut values);
        texts.extend(values.into_iter().map(|v| (name.clone(), v)));
        tokens.extend(fake_tokens(&case));
    }
    for (file, text) in &texts {
        assert!(
            no_secret_shape(text),
            "{file} holds a secret shape: put the token in its fake table"
        );
    }
    assert_eq!(tokens.len(), 19, "the fake tokens of the redaction cases");
    for (ph, token) in &tokens {
        assert!(!no_secret_shape(token), "{ph} joins to no secret shape");
    }
}

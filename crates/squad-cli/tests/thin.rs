use std::fs;
use std::process::Command;

const API_SRC: &str = include_str!("../src/api.rs");
const MAIN_SRC: &str = include_str!("../src/main.rs");
const LIST: &str = include_str!("../../../tests/subcommands.txt");

const PORTED: [&str; 33] = [
    "queue",
    "decide",
    "lease",
    "run",
    "end",
    "tell",
    "inbox",
    "watch",
    "status",
    "start",
    "stop",
    "model",
    "rename",
    "archive",
    "channel",
    "post",
    "read",
    "react",
    "resolve",
    "settle",
    "lead",
    "wait",
    "report",
    "unread",
    "unarchive",
    "revive",
    "snooze",
    "schedule",
    "context",
    "propose",
    "commands",
    "intake",
    "tracker",
];

const ADAPTER_NAMES: [&str; 14] = [
    "squad_adapters",
    "FileStore",
    "SystemClock",
    "SystemLoad",
    "SystemOps",
    "CommandLaunch",
    "AdapterForge",
    "Ctl",
    "board::",
    "doctor::",
    "services::",
    "setup_q::",
    "std::fs",
    "Store",
];

// ponytail: these main.rs functions still wire adapters by hand; ceiling: each moves behind an Api method.
const WIRED_BY_HAND: [&str; 20] = [
    "lease",
    "tick",
    "status",
    "config",
    "host",
    "steps",
    "show",
    "plan",
    "apply",
    "setup",
    "doctor",
    "board_cmd",
    "routed",
    "state_engine",
    "caller",
    "project_cmd",
    "verdict_cmd",
    "run_info",
    "update",
    "snapshot",
];

#[test]
fn the_api_dispatch_names_no_store_and_no_adapter() {
    for name in ADAPTER_NAMES.iter().chain(&[".store", "Engine {"]) {
        assert!(
            !API_SRC.contains(name),
            "src/api.rs names {name}: it may only parse argv, call one Api method and print"
        );
    }
}

#[test]
fn each_unsupported_subcommand_calls_its_own_api_method() {
    for name in LIST.lines().filter(|n| !PORTED.contains(n)) {
        let call = format!("e.{name}(");
        assert_eq!(
            API_SRC.matches(&call).count(),
            1,
            "src/api.rs must call {call} exactly once"
        );
    }
}

#[test]
fn only_the_listed_main_functions_touch_an_adapter() {
    let src = MAIN_SRC.replace("\npub fn ", "\nfn ");
    for chunk in src.split("\nfn ").skip(1) {
        let name = chunk.split('(').next().unwrap();
        let body = chunk.split("\n}\n").next().unwrap();
        if let Some(hit) = ADAPTER_NAMES.iter().find(|a| body.contains(*a)) {
            assert!(
                WIRED_BY_HAND.contains(&name),
                "main.rs fn {name} names {hit}: parse args, call one Engine Api method, print"
            );
        }
    }
}

#[test]
fn an_unsupported_subcommand_says_so_and_exits_2() {
    let root = std::env::temp_dir().join(format!("squad-thin-{}", std::process::id()));
    fs::create_dir_all(root.join(".claude/squad/p")).unwrap();
    let cases: Vec<Vec<&str>> = LIST
        .lines()
        .filter(|n| !PORTED.contains(n))
        .map(|n| vec![n, "p"])
        .collect();
    for args in cases {
        let out = Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(&args)
            .env("SQUAD_ROOT", &root)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert_eq!(
            err,
            format!("squad: {}: not supported by this binary\n", args[0]),
            "{args:?}"
        );
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_flag_without_its_value_fails_with_its_usage() {
    let root = std::env::temp_dir().join(format!("squad-thin-flag-{}", std::process::id()));
    fs::create_dir_all(root.join(".claude/squad/p")).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["decide", "c1", "reject", "--request-id"])
        .env("SQUAD_ROOT", &root)
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&root);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "squad: --request-id needs a value\n"
    );
}

fn squad_verdict(root: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .arg("verdict")
        .args(args)
        .env("SQUAD_ROOT", root)
        .output()
        .unwrap()
}

#[test]
fn squad_verdict_writes_the_verdict_and_its_evidence_block() {
    let root = std::env::temp_dir().join(format!("squad-thin-verdict-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (run, answers) = (root.join("runs/t-1"), root.join("runs/.contracts/t-1"));
    for d in [
        root.join(".claude/squad/p"),
        run.clone(),
        answers.clone(),
        root.join("other"),
    ] {
        fs::create_dir_all(d).unwrap();
    }
    fs::write(
        run.join("evidence.json"),
        r#"{"repo": "app", "steps": [{"label": "test", "exit": 0, "status": "ok"}],
            "check": {"tree_exit": 0, "head_exit": 1}, "diff_stat": " a.rs | 2 +-", "porcelain": " M a.rs"}"#,
    )
    .unwrap();
    fs::write(run.join("EVIDENCE.md"), "# Evidence\n").unwrap();
    fs::write(
        answers.join("0001-adversarial-review-a.md"),
        "open:\n- High a.rs:1 x\n",
    )
    .unwrap();
    fs::write(answers.join("0002-adversarial-review-a.md"), "open: none\n").unwrap();
    fs::write(
        root.join("other/0001-adversarial-review-a.md"),
        "open:\n- High y\n",
    )
    .unwrap();

    let out = squad_verdict(&root, &["p", "t-1"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "all-met\n");
    let v =
        squad_core::json::parse(&fs::read_to_string(run.join("verdict.json")).unwrap()).unwrap();
    squad_core::schema::verdict(&v).unwrap();
    assert_eq!(
        v.get("schema").and_then(|s| s.as_str()),
        Some("squad.verdict/v1")
    );
    squad_verdict(&root, &["p", "t-1", "--also", "web"]);
    let md = fs::read_to_string(run.join("EVIDENCE.md")).unwrap();
    assert_eq!(md.matches("## Verdict (squad verdict)").count(), 1, "{md}");
    assert!(md.contains("| `adversarial-review` | MET |"), "{md}");
    let v =
        squad_core::json::parse(&fs::read_to_string(run.join("verdict.json")).unwrap()).unwrap();
    assert!(v.get("repos").is_some());

    let other = root.join("other").to_string_lossy().into_owned();
    let out = squad_verdict(&root, &["p", "t-1", "--captures", &other]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "unmet\n");

    let out = squad_verdict(&root, &["p", "t-2"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("evidence.json"));
    for bad in [
        &["p"][..],
        &["p", "t-1", "--also", "a/b"],
        &["p", "../t-1"],
        &["p", "t-1", "--captures"],
    ] {
        assert_eq!(squad_verdict(&root, bad).status.code(), Some(2), "{bad:?}");
    }
    let _ = fs::remove_dir_all(&root);
}

fn tree(dir: &std::path::Path) -> Vec<String> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        out.push(path.display().to_string());
        if path.is_dir() {
            out.extend(tree(&path));
        }
    }
    out.sort();
    out
}

#[test]
fn work_print_prompt_prints_the_prompt_and_runs_nothing() {
    let root = std::env::temp_dir().join(format!("squad-thin-prompt-{}", std::process::id()));
    let state = root.join(".claude/squad/app");
    fs::create_dir_all(state.join("cards")).unwrap();
    fs::create_dir_all(state.join("prompts")).unwrap();
    fs::create_dir_all(state.join("applied")).unwrap();
    fs::write(
        state.join("applied/squad.yaml"),
        "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: app\nspec:\n  repos: [app]\n",
    )
    .unwrap();
    let meta =
        "title: Ping\nrepo: app\ntests: T\nbehaviour: B\nuntouched: db/**\ntouches: src/ping.rs\n\
                stop_if: S\nwiki: none: q\nevidence: default\nnot_verified: none\n";
    fs::write(
        state.join("cards/c1.md"),
        format!("---\n{meta}---\nAdd ping.\n"),
    )
    .unwrap();
    fs::write(
        state.join("prompts/worker.md"),
        "{body} | {tests} | {behaviour} | {touches} | {stop_if}\n",
    )
    .unwrap();
    fs::write(
        state.join("cards/c2.md"),
        "---\ntitle: x\nrepo: app\n---\nbody\n",
    )
    .unwrap();
    let before = tree(&root);
    let squad = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(args)
            .env("SQUAD_ROOT", &root)
            .output()
            .unwrap()
    };
    let ok = squad(&["work", "app", "c1", "--print-prompt"]);
    let refused = squad(&["work", "app", "c2", "--print-prompt"]);
    let bad_flag = squad(&["work", "app", "c1", "--prompt"]);
    let after = tree(&root);
    let _ = fs::remove_dir_all(&root);
    assert_eq!(
        ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&ok.stdout),
        "Add ping. | T | B | src/ping.rs | S\n"
    );
    assert_eq!(refused.status.code(), Some(1));
    assert!(refused.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&refused.stderr),
        "squad work: app/c2: c2.md needs its definition of done first: tests, behaviour, untouched, touches, stop_if, wiki, evidence, not_verified\n"
    );
    assert_eq!(bad_flag.status.code(), Some(2));
    assert_eq!(
        String::from_utf8_lossy(&bad_flag.stderr),
        "usage: squad work <project> <key> [--print-prompt]\n"
    );
    assert_eq!(
        before, after,
        "--print-prompt wrote no run, worker record or worktree"
    );
}

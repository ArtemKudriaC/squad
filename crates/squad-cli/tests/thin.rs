use std::fs;
use std::process::Command;

const API_SRC: &str = include_str!("../src/api.rs");
const MAIN_SRC: &str = include_str!("../src/main.rs");
const LIST: &str = include_str!("../../../tests/subcommands.txt");

const PORTED: [&str; 32] = [
    "queue",
    "decide",
    "lease",
    "run",
    "end",
    "tell",
    "inbox",
    "watch",
    "status",
    "config",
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
const WIRED_BY_HAND: [&str; 15] = [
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
    "project_cmd",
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
fn each_python_subcommand_not_ported_calls_its_own_api_method() {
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
fn a_python_subcommand_rust_lacks_says_so_and_exits_2() {
    let root = std::env::temp_dir().join(format!("squad-thin-{}", std::process::id()));
    fs::create_dir_all(root.join(".claude/squad/p")).unwrap();
    let mut cases: Vec<Vec<&str>> = LIST
        .lines()
        .filter(|n| !PORTED.contains(n))
        .map(|n| vec![n, "p"])
        .collect();
    cases.push(vec!["config"]);
    cases.push(vec!["config", "--max-workers", "4"]);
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
            format!(
                "squad: {}: not in the Rust squad yet; the Python squad runs it\n",
                args[0]
            ),
            "{args:?}"
        );
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_flag_without_its_value_fails_as_python_does() {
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

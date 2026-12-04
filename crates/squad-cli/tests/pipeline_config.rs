use squad_core::json::{parse, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-pipeline-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join(".claude/squad/ai-core")).unwrap();
    d
}

fn squad_config(root: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["config", "ai-core", "--json"])
        .env("SQUAD_ROOT", root)
        .env("HOME", root)
        .env("SQUAD_LOAD_MAX", "16")
        .env_remove("SQUAD_MACHINE")
        .output()
        .unwrap()
}

fn fixture(name: &str) -> String {
    let f = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pipeline")
        .join(name);
    fs::read_to_string(f).unwrap()
}

fn recorded(root: &Path, name: &str) -> String {
    fixture(name).replace("@ROOT@", &root.display().to_string())
}

#[test]
fn no_pipeline_key_prints_the_same_config_json_as_before() {
    let root = tmp("ai-core");
    fs::write(
        root.join(".claude/squad/ai-core/squad.yaml"),
        fixture("ai-core-squad.yaml"),
    )
    .unwrap();
    let o = squad_config(&root);
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        recorded(&root, "config-ai-core.json")
    );

    let none = tmp("none");
    fs::remove_dir_all(none.join(".claude/squad/ai-core")).unwrap();
    fs::create_dir_all(none.join(".claude/squad/p")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(["config", "p", "--json"])
        .env("SQUAD_ROOT", &none)
        .env("HOME", &none)
        .env("SQUAD_LOAD_MAX", "16")
        .env_remove("SQUAD_MACHINE")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&o.stdout),
        recorded(&none, "config-no-file.json")
    );
}

#[test]
fn a_pipeline_block_shows_each_command_with_its_source() {
    let root = tmp("block");
    let file = root.join(".claude/squad/ai-core/squad.yaml");
    fs::write(
        &file,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  worker:\n    command: [bin/w, \"{card}\"]\n  pipeline:\n    runs: work/runs\n    forge: [forge-ask]\n    hooks:\n      stop: [say-stop]\n",
    )
    .unwrap();
    let o = squad_config(&root);
    assert_eq!(String::from_utf8_lossy(&o.stderr), "");
    let v = parse(&String::from_utf8_lossy(&o.stdout)).unwrap();
    let at = |line: u32| Value::str(&format!("{}:{line}", file.display()));
    let row = |k: &str| {
        let r = v.get(k).unwrap_or_else(|| panic!("no row {k}"));
        (
            r.get("value").cloned().unwrap(),
            r.get("source").cloned().unwrap(),
            r.get("at").cloned().unwrap(),
        )
    };
    let list = |a: &[&str]| Value::Arr(a.iter().map(|s| Value::str(s)).collect());
    let (project, default) = (Value::str("project"), Value::str("default"));
    assert_eq!(
        row("pipeline.runs"),
        (Value::str("work/runs"), project.clone(), at(7))
    );
    assert_eq!(
        row("pipeline.forge"),
        (list(&["forge-ask"]), project.clone(), at(8))
    );
    assert_eq!(
        row("pipeline.hooks.stop"),
        (list(&["say-stop"]), project.clone(), at(10))
    );
    assert_eq!(
        row("pipeline.worker"),
        (list(&["bin/w", "{card}"]), project, at(5))
    );
    assert_eq!(
        row("pipeline.verdict"),
        (
            list(&["bin/verdict-json", "{task_id}"]),
            default.clone(),
            Value::str("")
        )
    );
    assert_eq!(
        row("pipeline.hooks.lease"),
        (
            list(&["squad", "lease", "{project}", "{key}"]),
            default,
            Value::str("")
        )
    );
}

#[test]
fn an_unknown_pipeline_key_stops_config_with_its_line() {
    let root = tmp("bad");
    let file = root.join(".claude/squad/ai-core/squad.yaml");
    fs::write(
        &file,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  pipeline:\n    verdicts: [x]\n",
    )
    .unwrap();
    let o = squad_config(&root);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        format!("{}:5: unknown key spec.pipeline.verdicts\n", file.display())
    );
}

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BANNED: [&str; 7] = [
    "claude", "git", "bwrap", "github", "gitlab", "glab", "slack",
];

// ponytail: Python-equal output text and ai-core's default pipeline name these; ceiling: they leave at cutover.
const BIN_KEPT: [&str; 7] = [
    "bin/squad",
    "bin/drain",
    "bin/new-run",
    "bin/evidence",
    "bin/verdict-json",
    "bin/ship-run",
    "bin/corrections",
];

fn crate_files() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out)
            } else {
                out.push(p)
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("Cargo.toml")];
    walk(&root.join("src"), &mut files);
    files
}

fn hits(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut found: Vec<String> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| BANNED.contains(w))
        .map(String::from)
        .collect();
    if lower.contains(".claude") {
        found.push(".claude".into());
    }
    for (i, _) in lower.match_indices("bin/") {
        let name: String = lower[i..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_'))
            .collect();
        if !BIN_KEPT.contains(&name.as_str()) {
            found.push(name);
        }
    }
    for (i, _) in lower.match_indices("\"/") {
        if lower[i + 2..].starts_with(|c: char| c.is_ascii_alphabetic()) {
            let path: String = lower[i + 1..].chars().take_while(|c| *c != '"').collect();
            found.push(path);
        }
    }
    found
}

#[test]
fn core_source_names_no_adapter_tool_or_absolute_path() {
    for f in crate_files() {
        let found = hits(&fs::read_to_string(&f).unwrap());
        assert!(
            found.is_empty(),
            "{} names {found:?}: move it to squad-adapters behind a port (docs/engine.md, Ports)",
            f.display()
        );
    }
}

#[test]
fn the_scan_catches_each_banned_name() {
    assert_eq!(hits("glab mr list"), ["glab"]);
    assert_eq!(hits("cd .claude/squad"), ["claude", ".claude"]);
    assert_eq!(
        hits("run bin/evidence-x then bin/ship-run"),
        ["bin/evidence-x"]
    );
    assert_eq!(hits(r#"let p = "/opt/homebrew";"#), ["/opt/homebrew"]);
    assert!(hits(r#"const MR_PATH: &str = "/-/merge_requests/";"#).is_empty());
    assert!(hits("bin/squad status and bin/drain did not start").is_empty());
}

fn cargo() -> Command {
    Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
}

#[test]
fn core_dependency_tree_is_core_alone() {
    let out = cargo()
        .args([
            "tree",
            "-p",
            "squad-core",
            "-e",
            "normal,build",
            "--prefix",
            "none",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let tree = String::from_utf8(out.stdout).unwrap();
    let crates: Vec<&str> = tree.lines().filter_map(|l| l.split(' ').next()).collect();
    assert_eq!(
        crates,
        ["squad-core"],
        "squad-core depends on more than itself:\n{tree}"
    );
}

#[test]
fn core_builds_alone_with_no_adapter_crate_present() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR"));
    let tmp = std::env::temp_dir().join(format!("squad-core-alone-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("src")).unwrap();
    for e in fs::read_dir(src.join("src")).unwrap() {
        let p = e.unwrap().path();
        fs::copy(&p, tmp.join("src").join(p.file_name().unwrap())).unwrap();
    }
    let manifest = fs::read_to_string(src.join("Cargo.toml"))
        .unwrap()
        .lines()
        .filter(|l| !l.contains(".workspace = true"))
        .map(|l| format!("{l}\n"))
        .collect::<String>()
        .replace(
            "[package]\n",
            "[package]\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        );
    fs::write(tmp.join("Cargo.toml"), format!("{manifest}\n[workspace]\n")).unwrap();
    let out = cargo()
        .args(["check", "--offline", "--quiet"])
        .current_dir(&tmp)
        .env("CARGO_TARGET_DIR", tmp.join("target"))
        .output()
        .unwrap();
    let _ = fs::remove_dir_all(&tmp);
    assert!(
        out.status.success(),
        "squad-core does not build alone:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

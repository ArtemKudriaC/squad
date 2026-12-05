use std::fs;
use std::path::Path;

const BANNED: [&str; 6] = ["claude", "git", "bwrap", "github", "gitlab", "slack"];

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else {
            out.push(p);
        }
    }
}

fn hits(text: &str) -> Vec<String> {
    let lower = text.to_lowercase();
    let mut found: Vec<String> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| BANNED.contains(w))
        .map(String::from)
        .collect();
    for path in [concat!("ai", "-core"), ".claude", "/users/"] {
        if lower.contains(path) {
            found.push(path.into());
        }
    }
    found
}

#[test]
fn the_core_crate_names_no_adapter() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = vec![root.join("Cargo.toml")];
    sources(&root.join("src"), &mut files);
    for f in files {
        let found = hits(&fs::read_to_string(&f).unwrap());
        assert!(
            found.is_empty(),
            "{} names {:?}: move it to squad-adapters",
            f.display(),
            found
        );
    }
}

#[test]
fn the_check_catches_each_banned_name() {
    assert_eq!(hits("let x = Git::open();"), vec!["git"]);
    assert_eq!(hits("run Claude here"), vec!["claude"]);
    assert_eq!(
        hits(concat!("path ../ai", "-core/bin")),
        vec![concat!("ai", "-core")]
    );
    assert_eq!(hits("digits github_token"), vec!["github"]);
    assert!(hits("digit legit gitter").is_empty());
}

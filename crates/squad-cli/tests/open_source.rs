use std::path::{Path, PathBuf};
use std::process::Command;

const INTEGRATION_DOC: &str = concat!("docs/integrations/ai", "-core.md");

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(root().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

fn tracked_and_new_text_files() -> Vec<(String, String)> {
    let o = Command::new("git")
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(o.status.success(), "git ls-files failed");
    String::from_utf8(o.stdout)
        .unwrap()
        .split('\0')
        .filter(|p| !p.is_empty())
        .filter_map(|p| {
            let text = std::fs::read_to_string(root().join(p)).ok()?;
            Some((p.to_string(), text))
        })
        .collect()
}

fn lines_with_an_absolute_home_path(text: &str) -> Vec<usize> {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let path_char = |c: u8| word(c) || b".@-~$".contains(&c);
    let b = text.as_bytes();
    let mut out = vec![];
    for needle in ["/Users/", "/home/"] {
        for (i, _) in text.match_indices(needle) {
            let before = i.checked_sub(1).map(|j| b[j]);
            let after = b.get(i + needle.len()).copied();
            if before.is_none_or(|c| !path_char(c)) && after.is_some_and(word) {
                out.push(text[..i].matches('\n').count() + 1);
            }
        }
    }
    out
}

#[test]
fn the_license_and_project_docs_exist() {
    for f in [
        "LICENSE-MIT",
        "LICENSE-APACHE",
        "README.md",
        "CONTRIBUTING.md",
        "SECURITY.md",
        "CHANGELOG.md",
        INTEGRATION_DOC,
    ] {
        assert!(!read(f).trim().is_empty(), "{f} is empty");
    }
    assert!(read("LICENSE-MIT").contains("Permission is hereby granted, free of charge"));
    assert!(read("LICENSE-APACHE").contains("Version 2.0, January 2004"));
    let readme = read("README.md");
    assert!(
        readme.contains("## Quick start"),
        "README has no quick start"
    );
    assert!(
        readme.contains("pipeline: builtin"),
        "the quick start does not use the built-in pipeline"
    );
    assert!(
        readme.contains("MIT OR Apache-2.0"),
        "README does not name the license"
    );
}

#[test]
fn no_tracked_file_names_a_home_path() {
    let mut hits = vec![];
    for (path, text) in tracked_and_new_text_files() {
        for line in lines_with_an_absolute_home_path(&text) {
            hits.push(format!("{path}:{line}"));
        }
    }
    assert!(hits.is_empty(), "a home path in:\n{}", hits.join("\n"));
}

#[test]
fn the_home_path_scan_finds_a_real_path_and_passes_relative_paths_and_bare_prefixes() {
    assert_eq!(
        lines_with_an_absolute_home_path(&format!("cd /{}/someone/x", "Users")),
        vec![1]
    );
    assert_eq!(
        lines_with_an_absolute_home_path(&format!("a\n\"/{}/bob/.cargo\"", "home")),
        vec![2]
    );
    assert!(lines_with_an_absolute_home_path(
        r#"["/Users/", "/tmp/"] ../home/a.txt @ROOT@/home/.claude ~/home/x"#
    )
    .is_empty());
}

fn denylisted_words_in_tracked_files(list: &str) -> Vec<String> {
    let words: Vec<String> = list
        .lines()
        .map(str::trim)
        .filter(|w| !w.is_empty() && !w.starts_with('#'))
        .map(str::to_lowercase)
        .collect();
    let mut hits = vec![];
    for (path, text) in tracked_and_new_text_files() {
        let low = path.to_lowercase();
        for w in words.iter().filter(|w| low.contains(w.as_str())) {
            hits.push(format!("{path}: {w} (file name)"));
        }
        for (n, line) in text.lines().enumerate() {
            let low = line.to_lowercase();
            for w in words.iter().filter(|w| low.contains(w.as_str())) {
                hits.push(format!("{path}:{}: {w}", n + 1));
            }
        }
    }
    hits
}

#[test]
fn no_tracked_file_names_a_word_from_the_denylist_in_squad_denylist() {
    let Some(file) = std::env::var_os("SQUAD_DENYLIST").filter(|v| !v.is_empty()) else {
        return;
    };
    let list = std::fs::read_to_string(&file)
        .unwrap_or_else(|e| panic!("SQUAD_DENYLIST={}: {e}", Path::new(&file).display()));
    let hits = denylisted_words_in_tracked_files(&list);
    assert!(
        hits.is_empty(),
        "a denylisted word in:\n{}",
        hits.join("\n")
    );
}

#[test]
fn the_denylist_matches_any_case_in_text_and_file_names_and_skips_comments() {
    let hits = denylisted_words_in_tracked_files("# comment\n\nCARGO.LOCK\n");
    assert!(
        hits.iter()
            .any(|h| h == "Cargo.lock: cargo.lock (file name)"),
        "{hits:?}"
    );
    assert!(
        hits.iter()
            .any(|h| h.starts_with("crates/squad-cli/tests/open_source.rs:")),
        "{hits:?}"
    );
    assert!(denylisted_words_in_tracked_files("# readme\n").is_empty());
}

const LOCKED_CONTRACT_FIXTURES: &str = "tests/contract/";

#[test]
fn only_the_integration_doc_names_the_integration() {
    let needles = [["ai", "-core"].concat(), ["ai", "_core"].concat()];
    let allowed = [INTEGRATION_DOC];
    let mut hits = vec![];
    for (path, text) in tracked_and_new_text_files() {
        let recorded = path.starts_with(LOCKED_CONTRACT_FIXTURES) && path.ends_with(".json");
        if allowed.contains(&path.as_str()) || recorded {
            continue;
        }
        if needles
            .iter()
            .any(|n| path.to_lowercase().contains(n.as_str()))
        {
            hits.push(format!("{path} (file name)"));
        }
        for (n, line) in text.lines().enumerate() {
            let low = line.to_lowercase();
            if needles.iter().any(|w| low.contains(w.as_str())) {
                hits.push(format!("{path}:{}", n + 1));
            }
        }
    }
    assert_eq!(
        hits.len(),
        0,
        "mentions outside the integration doc:\n{}",
        hits.join("\n")
    );
}

fn toml_value(text: &str, section: &str, key: &str) -> Option<String> {
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == format!("[{section}]");
        } else if let Some((k, v)) = line.split_once('=').filter(|_| inside) {
            if k.trim() == key {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

#[test]
fn the_manifests_carry_the_package_metadata_and_stay_unpublished() {
    let ws = read("Cargo.toml");
    let get = |k| toml_value(&ws, "workspace.package", k).unwrap_or_else(|| panic!("no {k}"));
    assert_eq!(get("license"), "\"MIT OR Apache-2.0\"");
    assert_eq!(get("readme"), "\"README.md\"");
    assert_eq!(get("publish"), "false");
    assert!(get("repository").starts_with("\"https://"));
    assert!(get("description").len() > 20);
    for c in ["squad-core", "squad-fakes", "squad-adapters", "squad-cli"] {
        let m = read(&format!("crates/{c}/Cargo.toml"));
        for k in ["description", "license", "repository", "readme", "publish"] {
            assert_eq!(
                toml_value(&m, "package", &format!("{k}.workspace")).as_deref(),
                Some("true"),
                "{c} does not take {k} from the workspace"
            );
        }
    }
}

#[test]
fn the_readme_lists_the_license_of_every_dependency_in_the_lock_file() {
    let readme = read("README.md");
    let lock = read("Cargo.lock");
    let mut missing = vec![];
    for pkg in lock.split("[[package]]").skip(1) {
        let field = |k: &str| {
            pkg.lines()
                .find_map(|l| l.strip_prefix(&format!("{k} = ")))
                .map(|v| v.trim_matches('"').to_string())
        };
        if field("source").is_none() {
            continue;
        }
        let (name, version) = (field("name").unwrap(), field("version").unwrap());
        let row = format!("| {name} | {version} | ");
        let licensed = readme
            .lines()
            .find(|l| l.starts_with(&row))
            .is_some_and(|l| l[row.len()..].trim_end_matches('|').trim().len() > 2);
        if !licensed {
            missing.push(format!("{name} {version}"));
        }
    }
    assert!(
        missing.is_empty(),
        "README lists no license for:\n{}",
        missing.join("\n")
    );
}

#[test]
fn ci_runs_on_macos_and_linux_with_the_hygiene_and_acceptance_steps() {
    let ci = read(".github/workflows/ci.yml");
    for want in [
        "ubuntu-latest",
        "macos-latest",
        "cargo test -p squad-cli --test open_source",
        "export SQUAD_DENYLIST=\"$RUNNER_TEMP/denylist\"",
        "secrets.SQUAD_DENYLIST_WORDS",
        "cargo test -p squad-cli --test builtin_pipeline",
    ] {
        assert!(ci.contains(want), "ci.yml lacks {want}");
    }
}

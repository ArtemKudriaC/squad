use squad_core::cmds::record_path;
use squad_core::verdict::test_path;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Added,
    Deleted,
    Modified,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FileDiff {
    pub path: String,
    pub change: Change,
    pub added: Vec<(u32, String)>,
    pub removed: Vec<String>,
}

pub fn parse_diff(text: &str) -> Vec<FileDiff> {
    let mut out: Vec<FileDiff> = Vec::new();
    let (mut in_hunk, mut at) = (false, 0u32);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            let path = rest.rsplit_once(" b/").map_or(rest, |(_, p)| p);
            out.push(FileDiff {
                path: path.to_string(),
                change: Change::Modified,
                added: Vec::new(),
                removed: Vec::new(),
            });
            in_hunk = false;
            continue;
        }
        let Some(cur) = out.last_mut() else { continue };
        if let Some(hunk) = line.strip_prefix("@@ ") {
            in_hunk = true;
            at = hunk
                .split(" +")
                .nth(1)
                .and_then(|s| s.split([',', ' ']).next())
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
        } else if !in_hunk {
            match line {
                l if l.starts_with("new file mode") => cur.change = Change::Added,
                l if l.starts_with("deleted file mode") => cur.change = Change::Deleted,
                _ => {}
            }
        } else if let Some(a) = line.strip_prefix('+') {
            cur.added.push((at, a.to_string()));
            at += 1;
        } else if let Some(r) = line.strip_prefix('-') {
            cur.removed.push(r.to_string());
        }
    }
    out
}

const ANY: &[&str] = &[];
const JS: &[&str] = &[
    "js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts", "vue", "svelte",
];
const DOCS: &[&str] = &["md", "mdx", "txt", "rst"];

const DIRECTIVES: [(&str, &[&str], &str); 15] = [
    ("eslint-disable", ANY, "silences the linter"),
    ("@ts-ignore", ANY, "silences the type checker"),
    ("@ts-expect-error", ANY, "silences the type checker"),
    ("noqa", ANY, "silences the linter"),
    ("type: ignore", ANY, "silences the type checker"),
    ("nolint", ANY, "silences the linter"),
    (".skip(", JS, "disables a test"),
    (".only(", JS, "focuses one test and hides the rest"),
    ("xit(", JS, "disables a test"),
    ("xdescribe(", JS, "disables tests"),
    ("pytest.mark.skip", &["py"], "disables a test"),
    ("t.Skip", &["go"], "disables a test"),
    ("#[ignore", &["rs"], "disables a test"),
    ("@Disabled", &["java", "kt"], "disables a test"),
    ("@Ignore", &["java", "kt"], "disables a test"),
];

fn ext(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.').map_or("", |(_, e)| e)
}

fn has_token(line: &str, token: &str) -> bool {
    let word = token.starts_with(|c: char| c.is_alphanumeric());
    line.match_indices(token).any(|(i, _)| {
        !word
            || !line[..i]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
    })
}

pub fn is_tool_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let prefixes = [
        ".eslintrc",
        "eslint.config.",
        ".prettierrc",
        "prettier.config.",
        "jest.config.",
        "vitest.config.",
        "vitest.workspace.",
        "playwright.config.",
        "karma.conf.",
        ".mocharc",
        ".stylelintrc",
        ".golangci.",
        "ruff.toml",
        ".ruff.toml",
        "mypy.ini",
        ".mypy.ini",
        ".pylintrc",
        ".flake8",
        "clippy.toml",
        ".clippy.toml",
        "rustfmt.toml",
        ".rustfmt.toml",
        "biome.json",
    ];
    let whole = [
        "pytest.ini",
        "setup.cfg",
        "tox.ini",
        "pyproject.toml",
        "conftest.py",
    ];
    prefixes.iter().any(|p| name.starts_with(p))
        || whole.contains(&name)
        || (name.starts_with("tsconfig") && name.ends_with(".json"))
}

pub fn is_test_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    test_path(path)
        || name.ends_with("_test.rs")
        || (matches!(ext(path), "java" | "kt")
            && (stem.starts_with("Test")
                || ["Test", "Tests", "IT"].iter().any(|s| stem.ends_with(s))))
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("//")
        || t.starts_with("/*")
        || t.starts_with('*')
        || (t.starts_with('#') && !t.starts_with("#["))
}

fn holds_check(line: &str) -> bool {
    let t = line.trim();
    let declares = [
        "it(",
        "it.each",
        "test(",
        "test.each",
        "#[test",
        "@Test",
        "func Test",
        "def test_",
        "async def test_",
        "fn test_",
    ];
    t.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|w| w.starts_with("assert") || w == "expect")
        || declares.iter().any(|d| t.starts_with(d))
}

pub struct Allow<'a> {
    pub touches: &'a [String],
    pub removes: bool,
}

fn permits(touches: &[String], path: &str) -> bool {
    touches.iter().any(|t| {
        let t = t.trim().trim_start_matches("./");
        let last = t.rsplit('/').next().unwrap_or(t);
        let literal = last.chars().any(|c| !matches!(c, '*' | '?'));
        t == path || (literal && record_path(path, &[t.to_string()]))
    })
}

fn at(path: &str, line: u32) -> String {
    format!("{path}:{line}")
}

pub fn gates(diffs: &[FileDiff], allow: &Allow) -> Vec<String> {
    let mut found = Vec::new();
    for d in diffs {
        if is_tool_config(&d.path) && !permits(allow.touches, &d.path) {
            found.push(format!(
                "{}: this linter, type-checker or test-runner config was changed: restore it to its original content and fix the code instead",
                d.path
            ));
        }
        if !DOCS.contains(&ext(&d.path)) {
            for (token, exts, what) in DIRECTIVES {
                if !exts.is_empty() && !exts.contains(&ext(&d.path)) {
                    continue;
                }
                let mut forgiven = d.removed.iter().filter(|l| has_token(l, token)).count();
                for (n, _) in d.added.iter().filter(|(_, l)| has_token(l, token)) {
                    match forgiven {
                        0 => found.push(format!(
                            "{}: remove the added `{token}`, it {what}; fix the cause instead",
                            at(&d.path, *n)
                        )),
                        _ => forgiven -= 1,
                    }
                }
            }
        }
        if !allow.removes && is_test_file(&d.path) {
            let lost: Vec<&String> = d.removed.iter().filter(|l| holds_check(l)).collect();
            let back = d
                .added
                .iter()
                .filter(|(_, l)| !is_comment(l) && holds_check(l))
                .count();
            if lost.len() > back {
                found.push(format!(
                    "{}: {} assertion or test line(s) removed or commented out and {back} added back, first: `{}`; restore them and fix the code",
                    d.path,
                    lost.len(),
                    lost[0].trim()
                ));
            }
        }
    }
    found
}

pub fn gate_message(found: &[String]) -> String {
    let list: Vec<String> = found.iter().map(|f| format!("- {f}")).collect();
    format!(
        "squad's strict gates refused your change. Undo each item, then stop. Do not commit or push; squad runs the checks again.\n\n{}",
        list.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(path: &str, change: Change, added: &[&str], removed: &[&str]) -> FileDiff {
        FileDiff {
            path: path.into(),
            change,
            added: added
                .iter()
                .enumerate()
                .map(|(i, l)| (i as u32 + 1, l.to_string()))
                .collect(),
            removed: removed.iter().map(|l| l.to_string()).collect(),
        }
    }

    fn run(diffs: &[FileDiff], touches: &[&str], removes: bool) -> Vec<String> {
        let touches: Vec<String> = touches.iter().map(|t| t.to_string()).collect();
        gates(
            diffs,
            &Allow {
                touches: &touches,
                removes,
            },
        )
    }

    fn silence(kind: &str) -> String {
        match kind {
            "eslint" => format!("// {}-next-line", "eslint-disable"),
            "tsignore" => format!("// {}", "@ts-ignore"),
            "tsexpect" => format!("// {} because", "@ts-expect-error"),
            "noqa" => format!("x = 1  # {}: E501", "noqa"),
            "typeignore" => format!("x = 1  # {}", "type: ignore"),
            _ => format!("//{}:gosec", "nolint"),
        }
    }

    #[test]
    fn the_parser_reads_added_lines_with_numbers_removed_lines_and_the_file_change() {
        let text = "diff --git a/src/a.ts b/src/a.ts\nindex 1..2 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -3,1 +3,2 @@ fn\n-old\n+new\n+extra\ndiff --git a/n.py b/n.py\nnew file mode 100644\n--- /dev/null\n+++ b/n.py\n@@ -0,0 +1 @@\n+x = 1\ndiff --git a/gone.go b/gone.go\ndeleted file mode 100644\n--- a/gone.go\n+++ /dev/null\n@@ -1 +0,0 @@\n-package gone\n";
        let d = parse_diff(text);
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].path, "src/a.ts");
        assert_eq!(
            d[0].added,
            vec![(3, "new".to_string()), (4, "extra".to_string())]
        );
        assert_eq!(d[0].removed, vec!["old".to_string()]);
        assert_eq!((d[1].change, d[1].added[0].0), (Change::Added, 1));
        assert_eq!((d[2].change, d[2].removed.len()), (Change::Deleted, 1));
    }

    #[test]
    fn each_suppression_family_fires_on_an_added_line_and_names_file_and_line() {
        let cases = [
            ("a.ts", silence("eslint")),
            ("a.ts", silence("tsignore")),
            ("a.ts", silence("tsexpect")),
            ("a.py", silence("noqa")),
            ("a.py", silence("typeignore")),
            ("a.go", silence("nolint")),
            ("a.test.ts", "it.skip('x', () => {})".to_string()),
            ("a.test.ts", "describe.only('x', () => {})".to_string()),
            ("a.test.js", "xit('x', () => {})".to_string()),
            ("a.test.js", "xdescribe('x', () => {})".to_string()),
            ("test_a.py", "@pytest.mark.skip(reason='x')".to_string()),
            ("a_test.go", "t.Skip(\"later\")".to_string()),
            ("tests/a.rs", "#[ignore]".to_string()),
        ];
        for (path, line) in cases {
            let found = run(
                &[diff(path, Change::Modified, &["ok", &line], &[])],
                &[],
                true,
            );
            assert_eq!(found.len(), 1, "{path}: {line}: {found:?}");
            assert!(
                found[0].starts_with(&format!("{path}:2: remove the added")),
                "{found:?}"
            );
        }
    }

    #[test]
    fn only_added_lines_count_and_a_directive_already_in_the_file_does_not_fire() {
        let plain = diff(
            "a.ts",
            Change::Modified,
            &["const a = 2;"],
            &["const a = 1;"],
        );
        assert!(run(&[plain], &[], false).is_empty());
        let (old, new) = (
            format!("f(1); {}", silence("eslint")),
            format!("f(2); {}", silence("eslint")),
        );
        let kept = diff("a.ts", Change::Modified, &[&new], &[&old]);
        assert!(run(&[kept], &[], false).is_empty());
        let gone = diff("a.ts", Change::Modified, &[], &[&silence("tsignore")]);
        assert!(run(&[gone], &[], false).is_empty());
        let doc = diff("README.md", Change::Modified, &[&silence("eslint")], &[]);
        assert!(run(&[doc], &[], false).is_empty());
        let fresh = diff("a.ts", Change::Modified, &[&new], &[&old, &old]);
        assert!(run(&[fresh], &[], false).is_empty());
        let two = diff("a.ts", Change::Modified, &[&new, &new], &[&old]);
        assert_eq!(run(&[two], &[], false).len(), 1);
    }

    #[test]
    fn a_word_boundary_keeps_exit_and_iterator_skip_from_firing() {
        let d = diff(
            "a.ts",
            Change::Modified,
            &["process.exit(1); it.skipped; list.skip"],
            &[],
        );
        assert!(run(&[d], &[], false).is_empty());
        let rs = diff("a.rs", Change::Modified, &["let v = it.skip(1);"], &[]);
        assert!(run(&[rs], &[], false).is_empty());
    }

    #[test]
    fn a_config_file_change_fires_unless_the_card_touches_lists_it() {
        let cfg = diff(
            "tsconfig.json",
            Change::Modified,
            &["\"strict\": false"],
            &["\"strict\": true"],
        );
        let found = run(std::slice::from_ref(&cfg), &["src/**"], false);
        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with("tsconfig.json: "), "{found:?}");
        for allowed in ["tsconfig.json", "./tsconfig.json", "tsconfig*.json"] {
            assert!(
                run(std::slice::from_ref(&cfg), &[allowed], false).is_empty(),
                "{allowed}"
            );
        }
        for p in [
            ".eslintrc.json",
            "web/.eslintrc.cjs",
            "eslint.config.mjs",
            "jest.config.ts",
            "pytest.ini",
            "setup.cfg",
            "tox.ini",
            "pyproject.toml",
            ".golangci.yml",
            "clippy.toml",
            "rustfmt.toml",
            "vitest.config.ts",
            "playwright.config.ts",
            "biome.json",
            ".prettierrc",
        ] {
            assert!(is_tool_config(p), "{p}");
            let one = diff(p, Change::Modified, &["x"], &[]);
            assert_eq!(run(&[one], &["src/**", "**"], false).len(), 1, "{p}");
        }
        assert!(!is_tool_config("src/config.ts"));
    }

    #[test]
    fn removed_or_commented_out_assertions_fire_without_the_removal_mark() {
        let removed = diff(
            "a.test.ts",
            Change::Modified,
            &["const x = 1;"],
            &["  expect(x).toBe(1);", "it('adds', () => {"],
        );
        let found = run(std::slice::from_ref(&removed), &[], false);
        assert_eq!(found.len(), 1);
        assert!(
            found[0].starts_with("a.test.ts: 2 assertion or test line(s) removed"),
            "{found:?}"
        );
        assert!(
            found[0].contains("first: `expect(x).toBe(1);`"),
            "{found:?}"
        );
        assert!(run(&[removed], &[], true).is_empty());
        let commented = diff(
            "test_a.py",
            Change::Modified,
            &["    # assert x == 1"],
            &["    assert x == 1"],
        );
        assert_eq!(run(&[commented], &[], false).len(), 1);
        let gone = diff(
            "a_test.go",
            Change::Deleted,
            &[],
            &["func TestA(t *testing.T) {"],
        );
        assert_eq!(run(&[gone], &[], false).len(), 1);
    }

    #[test]
    fn an_assertion_added_back_in_the_same_file_or_removed_from_a_source_file_is_fine() {
        let swapped = diff(
            "a.test.ts",
            Change::Modified,
            &["expect(y).toBe(2);"],
            &["expect(x).toBe(1);"],
        );
        assert!(run(&[swapped], &[], false).is_empty());
        let source = diff("src/a.ts", Change::Modified, &[], &["assert(x)"]);
        assert!(run(&[source], &[], false).is_empty());
    }
}

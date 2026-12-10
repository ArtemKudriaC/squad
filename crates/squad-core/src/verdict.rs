use crate::json::{py_str, Value};
use std::collections::BTreeSet;

pub const CLASSES: [&str; 5] = ["external", "permission", "hardware", "paid", "owner-taste"];
pub const HEAD: &str = "## Verdict (squad verdict)";
pub const SCRIPT_HEAD: &str = "## Verdict (bin/verdict-json)";
pub const JUDGE: &str = "squad verdict";

const DOCS_AND_META: [&str; 6] = [
    "doc/",
    "docs/",
    "LICENSE",
    "CODEOWNERS",
    ".gitignore",
    ".editorconfig",
];

pub struct Capture<'a> {
    pub name: &'a str,
    pub text: &'a str,
}

pub struct Inputs<'a> {
    pub task_id: &'a str,
    pub evidence: &'a Value,
    pub state: &'a str,
    pub review: Option<Capture<'a>>,
    pub critic: Option<Capture<'a>>,
    pub ci_paths: &'a [&'a str],
    pub also: &'a [String],
}

pub fn latest<'a>(names: &'a [String], kind: &str) -> Option<&'a String> {
    let mid = format!("-{kind}-");
    names
        .iter()
        .filter(|n| {
            !n.starts_with('.')
                && n.strip_suffix(".md")
                    .is_some_and(|stem| stem.contains(&mid))
        })
        .max()
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn line_starts(text: &str) -> impl Iterator<Item = &str> {
    std::iter::once(text).chain(text.match_indices('\n').map(|(i, _)| &text[i + 1..]))
}

fn after_ci<'a>(s: &'a str, lit: &str) -> Option<&'a str> {
    let mut it = s.chars();
    for l in lit.chars() {
        let c = it.next()?;
        if !c.to_lowercase().eq(l.to_lowercase()) {
            return None;
        }
    }
    Some(it.as_str())
}

fn word_ci(s: &str, lit: &str) -> bool {
    after_ci(s, lit).is_some_and(|r| !r.starts_with(word_char))
}

fn optional<'a>(s: &'a str, set: &[char]) -> impl Iterator<Item = &'a str> {
    [s.strip_prefix(set), Some(s)].into_iter().flatten()
}

fn token(s: &str) -> Option<(&str, usize)> {
    let t = s.trim_start_matches([' ', '\t']);
    let lead = s.len() - t.len();
    for skip in [1, 0] {
        if skip == 1 && !t.starts_with('`') {
            continue;
        }
        let rest = &t[skip..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = &rest[..end];
        if word.is_empty() {
            continue;
        }
        let group = match word.strip_suffix('`') {
            Some(g) if !g.is_empty() => g,
            _ => word,
        };
        return Some((group, lead + skip + end));
    }
    None
}

fn klass(word: &str) -> Option<&str> {
    let (head, detail) = match word.split_once(':') {
        Some((h, d)) => (h, Some(d)),
        None => (word, None),
    };
    let detail_ok = detail
        .is_none_or(|d| !d.is_empty() && d.chars().all(|c| word_char(c) || c == '.' || c == '-'));
    (CLASSES.contains(&head) && detail_ok).then_some(word)
}

fn no_check(text: &str) -> Option<(&str, &str)> {
    for (i, _) in text.char_indices() {
        if text[..i].chars().next_back().is_some_and(word_char) {
            continue;
        }
        let Some(rest) = after_ci(&text[i..], "no-check:") else {
            continue;
        };
        if let Some((group, end)) = token(rest) {
            let stop = text.len() - rest.len() + end;
            return Some((text[i..stop].trim(), group));
        }
    }
    None
}

fn needs_owner_class(state: &str) -> Option<&str> {
    let line = line_starts(state).find_map(|l| {
        optional(l.trim_start(), &['-', '*']).find_map(|s| {
            let rest = after_ci(s.trim_start().trim_start_matches('*'), "needs-owner:")?;
            let stars = rest.len() - rest.trim_start_matches('*').len();
            (0..=stars)
                .rev()
                .find_map(|k| token(&rest[k..]).map(|(g, _)| g))
        })
    });
    if let Some(word) = line {
        return klass(word);
    }
    let section = line_starts(state).find_map(|l| {
        let rest = l.strip_prefix("## needs-owner")?;
        let rest = rest.trim_start_matches([' ', '\t']).strip_prefix('\n')?;
        optional(rest.trim_start(), &['-', '*']).find_map(|s| {
            optional(s.trim_start(), &['`']).find_map(|s| {
                let end = s
                    .find(|c: char| c.is_whitespace() || c == '`')
                    .unwrap_or(s.len());
                (end > 0).then(|| &s[..end])
            })
        })
    });
    section.and_then(klass)
}

fn path_file(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

fn path_dirs(p: &str) -> impl Iterator<Item = &str> {
    let dirs = &p[..p.len() - path_file(p).len()];
    dirs.strip_suffix('/')
        .into_iter()
        .flat_map(|d| d.split('/'))
}

pub fn test_path(p: &str) -> bool {
    let f = path_file(p);
    path_dirs(p).any(|d| {
        matches!(d, "test" | "tests" | "__tests__" | "spec" | "e2e") || d.ends_with("Tests")
    }) || [".test.", ".spec."]
        .iter()
        .any(|m| f.match_indices(m).any(|(i, _)| i + m.len() < f.len()))
        || (f.starts_with("test_") && f.ends_with(".py") && f.len() > 8)
        || ["_test.py", "_test.go", "Test.swift", "Tests.swift"]
            .iter()
            .any(|e| p.ends_with(e))
        || (path_dirs(p).last() == Some("bin") && f.starts_with("test-") && f.len() > 5)
}

fn named(p: &str, entry: &str) -> bool {
    match entry.strip_suffix('/') {
        Some(dir) => path_dirs(p).any(|d| d == dir),
        None => path_file(p) == entry,
    }
}

fn no_runtime_path(p: &str, ci: &[&str]) -> bool {
    [".md", ".txt", ".rst"].iter().any(|e| p.ends_with(e))
        || DOCS_AND_META.iter().chain(ci).any(|e| named(p, e))
}

fn unmark(line: &str) -> &str {
    let s = line.trim_start();
    let after = s.strip_prefix(['-', '*', '+']).or_else(|| {
        let digits = s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        (digits > 0)
            .then(|| s[digits..].strip_prefix(['.', ')']))
            .flatten()
    });
    match after {
        Some(r) if r.starts_with(char::is_whitespace) => r.trim_start(),
        _ => line,
    }
}

fn is_none(s: &str) -> bool {
    s.to_lowercase().trim_end_matches('.') == "none"
}

pub fn open_items(answer: &str) -> Option<Vec<String>> {
    let rest = line_starts(answer)
        .filter_map(|l| after_ci(l.trim_start(), "open:"))
        .last()?;
    let (line, after) = rest.split_at(rest.find('\n').unwrap_or(rest.len()));
    let first = line.trim().trim_matches(['`', '*']).trim();
    let mut closed = is_none(first);
    let mut items: Vec<String> = match first.is_empty() || closed {
        true => Vec::new(),
        false => vec![first.to_string()],
    };
    // ponytail: lines() splits on \n only, Python's splitlines also on a lone \r; captured answers use \n.
    for l in after.get(1..).unwrap_or("").lines() {
        if l.trim().is_empty() {
            if !items.is_empty() {
                break;
            }
            continue;
        }
        if l.trim().starts_with("```") {
            break;
        }
        items.push(unmark(l).trim().to_string());
    }
    if first.is_empty() && items.len() == 1 && is_none(&items[0]) {
        items.clear();
        closed = true;
    }
    if items.is_empty() && !closed {
        items.push("`open:` lists nothing; a closed list says `open: none`".into());
    }
    Some(items)
}

fn critic_says(text: &str) -> BTreeSet<&'static str> {
    let mut says: BTreeSet<&str> = line_starts(text)
        .filter_map(|l| {
            let s = after_ci(l.trim_start().trim_start_matches('*'), "verdict")?;
            let s = s.trim_start_matches('*').strip_prefix(':')?;
            let s = s.trim_start().trim_start_matches('*').trim_start();
            ["PASS", "TASTE", "FAIL", "BLOCKED"]
                .into_iter()
                .find(|w| word_ci(s, w))
        })
        .collect();
    let defect = line_starts(text).any(|l| {
        l.trim_start()
            .strip_prefix(['-', '*'])
            .and_then(|r| after_ci(r.trim_start(), "[defect]"))
            .is_some()
    });
    if says.contains("FAIL") && !defect {
        says.remove("FAIL");
        says.insert("TASTE");
    }
    says
}

fn ruled(review: &str, label: &str) -> bool {
    line_starts(review).any(|l| {
        optional(l.trim_start(), &['-', '*']).any(|s| {
            optional(s.trim_start(), &['`']).any(|s| {
                after_ci(s, label).is_some_and(|r| {
                    optional(r, &['`']).any(|r| {
                        r.strip_prefix(':').is_some_and(|r| {
                            let r = r.trim_start().trim_start_matches(['*', '_', '`']);
                            word_ci(r, "not a defect") || word_ci(r, "pre-existing")
                        })
                    })
                })
            })
        })
    })
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn field<'a>(v: &'a Value, key: &str) -> &'a Value {
    v.get(key).unwrap_or(&Value::Null)
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v.get(key) {
        Some(Value::Arr(a)) => a,
        _ => &[],
    }
}

fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Num(_) | Value::Bool(_) => v.as_f64(),
        _ => None,
    }
}

pub fn proves_nothing_on_head(exit: &Value) -> bool {
    *exit == Value::Null || num(exit).is_some_and(|n| [0.0, 124.0, 126.0, 127.0].contains(&n))
}

fn or(v: &Value, default: &str) -> String {
    match v.truthy() {
        true => py_str(v),
        false => default.to_string(),
    }
}

fn changed_paths(ev: &Value) -> Vec<String> {
    if let Some(Value::Arr(a)) = ev.get("changed") {
        return a.iter().map(py_str).collect();
    }
    text(ev, "porcelain")
        .lines()
        .filter(|l| l.chars().count() > 3)
        .map(|l| {
            let rest: String = l.chars().skip(3).collect();
            let last = rest.rsplit(" -> ").next().unwrap_or("");
            last.trim_matches('"').to_string()
        })
        .collect()
}

struct Tally<'a> {
    owner_cls: Option<&'a str>,
    criteria: Vec<Value>,
    not_verified: Vec<Value>,
    classes: Vec<Value>,
}

impl Tally<'_> {
    fn add(&mut self, name: &str, status: &str, why: String, cls: Option<&str>, shared: bool) {
        let (mut status, mut why) = (status, why);
        let cls = cls.or(if shared { self.owner_cls } else { None });
        if status == "not-verified" && cls.is_none() {
            status = "UNMET";
            why = format!(
                "not verified with no reason class ({why}): mark it `[manual: <class>]`, `no-check: <class> <why>` \
                 or STATE.md `needs-owner: <class> <why>`, class one of {}; or verify it",
                CLASSES.join(", ")
            );
        }
        let mut c = vec![
            ("name".to_string(), Value::str(name)),
            ("status".to_string(), Value::str(status)),
            ("why".to_string(), Value::Str(why.clone())),
        ];
        if let (Some(cls), "not-verified") = (cls, status) {
            c.push(("class".into(), Value::str(cls)));
            self.not_verified
                .push(Value::Str(format!("{name} [{cls}]: {why}")));
            self.classes.push(Value::Obj(vec![
                ("name".into(), Value::str(name)),
                ("class".into(), Value::str(cls)),
            ]));
        }
        self.criteria.push(Value::Obj(c));
    }

    fn met(&mut self, name: &str, why: String) {
        self.add(name, "MET", why, None, true)
    }

    fn unmet(&mut self, name: &str, why: String) {
        self.add(name, "UNMET", why, None, true)
    }

    fn unverified(&mut self, name: &str, why: String, cls: Option<&str>) {
        self.add(name, "not-verified", why, cls, true)
    }

    fn verify(&mut self, steps: &[&Value], review: &str) {
        let label = |s: &Value| py_str(field(s, "label"));
        let red: Vec<String> = steps
            .iter()
            .filter(|s| *field(s, "exit") != Value::Null && text(s, "status") != "ok")
            .map(|s| label(s))
            .collect();
        let (ruled, unruled): (Vec<&str>, Vec<&str>) = red
            .iter()
            .map(String::as_str)
            .partition(|l| !review.is_empty() && ruled(review, l));
        let unrun: Vec<&&Value> = steps
            .iter()
            .filter(|s| *field(s, "exit") == Value::Null)
            .collect();
        if steps.is_empty() {
            self.unverified("verify", "the `## Verify` recipe has no steps".into(), None);
        } else if !unruled.is_empty() {
            self.unmet("verify", format!("red step(s): {}", unruled.join(", ")));
        } else if !ruled.is_empty() || !unrun.is_empty() {
            if !ruled.is_empty() {
                let why = format!("red, ruled by adversarial-review: {}", ruled.join(", "));
                self.unverified("verify", why, None);
            }
            for s in unrun {
                let why = format!("not run ({})", py_str(field(s, "status")));
                let cls = klass(text(s, "manual_class"));
                self.add(
                    &format!("verify:{}", label(s)),
                    "not-verified",
                    why,
                    cls,
                    false,
                );
            }
        } else {
            self.met(
                "verify",
                format!("{} step(s), every one exit 0", steps.len()),
            );
        }
    }

    fn check(&mut self, ev: &Value, state: &str, paths: &[String], no_diff: bool) {
        let chk = ev.get("check").filter(|c| c.truthy());
        let c = |k: &str| chk.map_or(&Value::Null, |c| field(c, k));
        let ftp_skip = field(ev, "fail_to_pass_skip");
        let no_check = no_check(text(ev, "done_condition")).or_else(|| no_check(state));
        let (tree, head) = (py_str(c("tree_exit")), py_str(c("head_exit")));
        let against = or(c("against"), "HEAD");
        let tree_green = num(c("tree_exit")) == Some(0.0);
        let red_to_green = format!("green on the tree, red on {against} (exit {head})");
        let not_red =
            format!("tree exit {tree} (must be 0), HEAD exit {head} (must be a real red)");
        let moved: Vec<String> = chk
            .map_or(&[][..], |c| list(c, "lock_changed"))
            .iter()
            .map(py_str)
            .collect();
        if !moved.is_empty() {
            let why = format!(
                "the check changed after it was locked ({}, see the run's check.lock): restore the locked \
                command and files, a run never loosens the check that judges it",
                moved.join(", ")
            );
            self.unmet("check", why);
        } else if field(ev, "bug_fix").truthy() {
            let kind = c("head_failure_kind").as_str().unwrap_or("");
            let detail = |default: &str| or(c("head_failure_detail"), default);
            let confirm = "rather than failing an assertion; confirm this proves the bug on base?";
            if ftp_skip.truthy() {
                let why = format!("fail_to_pass: skip: {}", py_str(ftp_skip));
                self.unverified("check", why, Some("owner-taste:bug-no-unit-test"));
            } else if chk.is_none() {
                self.unmet(
                    "check",
                    "bug-fix card requires a fail-to-pass `## check` target (green on tree, red \
                    on base), or `fail_to_pass: skip: <reason>` in card frontmatter"
                        .into(),
                );
            } else if !tree_green {
                self.unmet(
                    "check",
                    format!("tree exit {tree} (must be 0), HEAD exit {head}"),
                );
            } else if kind == "passed" || num(c("head_exit")) == Some(0.0) {
                let why = format!("pass-on-both: check passed on {against} and tree (exit 0)");
                self.unmet("check", why);
            } else if kind == "build_error" {
                let why = format!(
                    "base failed to compile/import ({}) {confirm}",
                    detail("build error")
                );
                self.unverified("check", why, Some("owner-taste:bug-base-build-error"));
            } else if kind == "setup_error" {
                let why = format!(
                    "base failed on test setup ({}) {confirm}",
                    detail("setup error")
                );
                self.unverified("check", why, Some("owner-taste:bug-base-setup-error"));
            } else if !proves_nothing_on_head(c("head_exit")) {
                self.met("check", red_to_green);
            } else {
                self.unmet("check", not_red);
            }
        } else if chk.is_none() && no_diff {
            self.met(
                "check",
                "no `## check` and no diff: nothing changed to prove (a dogfood or report-only \
                run)"
                    .into(),
            );
        } else if let (None, Some((said, word))) = (chk, no_check) {
            match klass(word) {
                Some(cls) => self.unverified("check", format!("no `## check`: {said}"), Some(cls)),
                None => {
                    let why = format!("`{said}` names no class of {}", CLASSES.join(", "));
                    self.unmet("check", why)
                }
            }
        } else if chk.is_none() && !paths.is_empty() && paths.iter().all(|p| test_path(p)) {
            let why = format!(
                "no `## check`, but the diff is tests only ({} path(s)): they are the check",
                paths.len()
            );
            self.met("check", why);
        } else if chk.is_none() {
            self.unmet(
                "check",
                format!(
                    "no `## check` declared: write one (green on the tree, red on HEAD), or \
                say `no-check: <class> <why>` in the done_condition, class one of {}",
                    CLASSES.join(", ")
                ),
            );
        } else if tree_green && !proves_nothing_on_head(c("head_exit")) {
            self.met("check", red_to_green);
        } else {
            self.unmet("check", not_red);
        }
    }

    fn review(&mut self, diff: bool, review: Option<&Capture>, task_id: &str) {
        let name = "adversarial-review";
        let Some(r) = review.filter(|_| diff) else {
            match diff {
                false => self.met(name, "no diff to review".into()),
                true => self.unmet(name, format!("no adversarial-review answer captured in runs/.contracts/\
                    {task_id}/: dispatch it with a first line `task_id: <id>` (every non-empty diff gets one)")),
            }
            return;
        };
        match open_items(r.text) {
            None => self.unmet(
                name,
                format!(
                    "the latest captured answer ({}) has no `open:` line",
                    r.name
                ),
            ),
            Some(items) if !items.is_empty() => {
                self.unmet(name, format!("open: {}", items.join("; ")))
            }
            Some(_) => self.met(
                name,
                format!("the latest captured answer ({}) says `open: none`", r.name),
            ),
        }
    }

    fn runtime(&mut self, rt: &Value, steps: &[&Value]) {
        let wanted = list(rt, "steps");
        let tagged: Vec<&&Value> = steps
            .iter()
            .filter(|s| wanted.iter().any(|w| w.py_eq(field(s, "label"))))
            .collect();
        let green: Vec<String> = tagged
            .iter()
            .filter(|s| text(s, "status") == "ok")
            .map(|s| py_str(field(s, "label")))
            .collect();
        if !green.is_empty() {
            let why = format!("the app ran and was driven: {} green", green.join(", "));
            self.met("runtime", why);
        } else if field(rt, "none").truthy() {
            let why = format!(
                "the repo boots nothing: no-runtime: {}",
                py_str(field(rt, "none"))
            );
            self.met("runtime", why);
        } else if tagged.is_empty() {
            self.add("runtime", "not-verified", "no `[runtime]` step in the `## Verify` recipe, so nothing booted \
                the app: tag the drive, smoke or e2e step `[runtime]`, add one (create-verification-skill), or say \
                `no-runtime: <why>`".into(), Some("owner-taste:no-runtime"), false);
        }
    }

    fn ui(&mut self, ui: &Value, critic: Option<&Capture>) {
        let says = critic.map_or(BTreeSet::new(), |c| critic_says(c.text));
        let critic_name = critic.map_or("", |c| c.name);
        let missing = field(ui, "missing");
        let needs_owner = field(ui, "needs_owner");
        if missing.truthy() {
            let why = match missing {
                Value::Arr(a) => a.iter().map(py_str).collect::<Vec<_>>().join("; "),
                m => py_str(m),
            };
            self.unmet("ui", why);
        } else if needs_owner.truthy() {
            let said = py_str(needs_owner);
            let cls = said
                .split_whitespace()
                .next()
                .and_then(|w| klass(w.trim_matches('`')));
            self.unverified("ui", format!("needs-owner: {said}"), cls);
        } else if says.contains("FAIL") {
            let why = format!(
                "design-critic FAIL with a [defect] finding ({critic_name}): fix it and re-grade"
            );
            self.unmet("ui", why);
        } else if says.contains("BLOCKED") {
            let why =
                format!("design-critic BLOCKED ({critic_name}): it could not judge the screen");
            self.unverified("ui", why, Some("owner-taste:design-critic-blocked"));
        } else if says.contains("TASTE") {
            let why = format!(
                "design-critic TASTE ({critic_name}): nothing broken, a score under 8; the owner \
                judges the taste"
            );
            self.unverified("ui", why, Some("owner-taste:design-critic"));
        } else {
            self.met(
                "ui",
                "before and after shots of every changed screen, UI test green".into(),
            );
        }
    }

    fn gates(&mut self, gates: &Value, approvals: &[Value]) {
        let gate = |g: &Value| py_str(field(g, "gate"));
        let approved: Vec<String> = approvals
            .iter()
            .filter(|a| matches!(a, Value::Obj(_)) && field(a, "counted").truthy())
            .map(gate)
            .collect();
        let failed: BTreeSet<String> = list(gates, "failed").iter().map(gate).collect();
        let fired: Vec<String> = match list(gates, "fired") {
            [] => {
                let flagged = list(gates, "flagged").iter().map(gate);
                let all: BTreeSet<String> = failed.iter().cloned().chain(flagged).collect();
                all.into_iter().collect()
            }
            f => f.iter().map(py_str).collect(),
        };
        for name in fired {
            let detail = ["failed", "flagged"]
                .iter()
                .flat_map(|k| list(gates, k))
                .find(|g| gate(g) == name)
                .map_or(String::new(), |g| py_str(field(g, "detail")));
            let key = format!("gate:{name}");
            if approved.contains(&name) {
                self.met(&key, "the owner approved it (approvals.log)".into());
            } else if failed.contains(&name) {
                self.unmet(&key, format!("FAILED: {detail}"));
            } else {
                let cls = format!("owner-taste:gate-{name}");
                self.unverified(&key, format!("FLAG: {detail}"), Some(&cls));
            }
        }
    }
}

pub fn judge(i: &Inputs) -> Value {
    let ev = i.evidence;
    let mut t = Tally {
        owner_cls: needs_owner_class(i.state),
        criteria: Vec::new(),
        not_verified: Vec::new(),
        classes: Vec::new(),
    };
    let steps: Vec<&Value> = list(ev, "steps")
        .iter()
        .filter(|s| matches!(s, Value::Obj(_)))
        .collect();
    t.verify(&steps, i.review.as_ref().map_or("", |r| r.text));

    let paths = changed_paths(ev);
    let (stat, porcelain) = (text(ev, "diff_stat"), text(ev, "porcelain"));
    let no_diff = ev.get("diff_stat").is_some()
        && ev.get("porcelain").is_some()
        && paths.is_empty()
        && stat.trim().is_empty()
        && porcelain.trim().is_empty();
    t.check(ev, i.state, &paths, no_diff);
    let diff = !stat.trim().is_empty() || !porcelain.trim().is_empty();
    t.review(diff, i.review.as_ref(), i.task_id);

    let rt = field(ev, "runtime");
    let code = paths
        .iter()
        .any(|p| !test_path(p) && !no_runtime_path(p, i.ci_paths));
    if matches!(rt, Value::Obj(_)) && code {
        t.runtime(rt, &steps);
    }
    let ui = field(ev, "ui");
    if field(ui, "files").truthy() {
        t.ui(ui, i.critic.as_ref());
    }
    t.gates(field(ev, "gates"), list(ev, "approvals"));

    let status_is = |s: &str| t.criteria.iter().any(|c| text(c, "status") == s);
    let overall = match (status_is("UNMET"), status_is("not-verified")) {
        (true, _) => "unmet",
        (false, true) => "all-met-with-unverified",
        _ => "all-met",
    };
    let mut out = vec![
        ("schema".to_string(), Value::str("squad.verdict/v1")),
        ("task_id".into(), Value::str(i.task_id)),
        ("repo".into(), field(ev, "repo").clone()),
        ("overall".into(), Value::str(overall)),
        ("criteria".into(), Value::Arr(t.criteria)),
        ("not_verified".into(), Value::Arr(t.not_verified)),
        ("classes".into(), Value::Arr(t.classes)),
        ("suggested_checks".into(), Value::Arr(Vec::new())),
        ("tested_sha".into(), field(ev, "tested_sha").clone()),
        ("done_condition".into(), field(ev, "done_condition").clone()),
        ("judge".into(), Value::str(JUDGE)),
    ];
    if !i.also.is_empty() {
        let also = i.also.iter().map(|r| Value::str(r));
        let repos = std::iter::once(field(ev, "repo").clone()).chain(also);
        out.push(("repos".into(), Value::Arr(repos.collect())));
    }
    Value::Obj(out)
}

fn without(md: &str, head: &str) -> String {
    let found = line_starts(md).find(|l| {
        l.strip_prefix(head)
            .is_some_and(|r| r.is_empty() || r.starts_with('\n'))
    });
    let Some(l) = found else {
        return md.to_string();
    };
    let at = md.len() - l.len();
    let start = md[..at].trim_end_matches('\n').len();
    let end = md[at..].find("\n## ").map_or(md.len(), |e| at + e + 1);
    match (&md[..start], &md[end..]) {
        (before, "") => before.to_string(),
        ("", after) => after.to_string(),
        (before, after) => format!("{before}\n\n{after}"),
    }
}

pub fn with_block(evidence_md: &str, verdict: &Value) -> String {
    let rows = list(verdict, "criteria").iter().map(|c| {
        let why = py_str(field(c, "why"));
        let why: Vec<&str> = why.split_whitespace().collect();
        format!(
            "| `{}` | {} | {} |",
            text(c, "name"),
            text(c, "status"),
            why.join(" ")
        )
    });
    let mut lines = vec![
        String::new(),
        HEAD.to_string(),
        String::new(),
        format!("overall: **{}**", text(verdict, "overall")),
        String::new(),
        "| criterion | status | why |".to_string(),
        "|---|---|---|".to_string(),
    ];
    lines.extend(rows);
    lines.push(String::new());
    let block = lines.join("\n") + "\n";
    let kept = [HEAD, SCRIPT_HEAD]
        .iter()
        .fold(evidence_md.to_string(), |md, head| without(&md, head));
    format!("{}\n{block}", kept.trim_end_matches('\n'))
}

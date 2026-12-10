use squad_core::json::{parse, Value};
use squad_core::schema;
use squad_core::verdict::{judge, latest, with_block, Capture, Inputs, HEAD, SCRIPT_HEAD};

const TASK: &str = "2026-11-24-app-1";
const CI: [&str; 3] = [".gitlab-ci.yml", ".github/", ".gitlab/"];
const GREEN: &str = r#"{"repo": "app", "tested_sha": {"base": "b1", "diff": "d1"}, "done_condition": "it greets",
  "steps": [{"label": "build", "exit": 0, "status": "ok"}, {"label": "test", "exit": 0, "status": "ok"}],
  "check": {"command": "t", "tree_exit": 0, "head_exit": 1}, "diff_stat": " a.ts | 2 +-", "porcelain": " M a.ts",
  "gates": {"failed": [], "flagged": [], "fired": []}, "ui": {"files": []}, "approvals": []}"#;
const RED_TEST: (&str, &str) = (
    "steps.1",
    r#"{"label": "test", "exit": 1, "status": "failed"}"#,
);
const UI_OK: (&str, &str) = (
    "ui",
    r#"{"files": ["app/page.tsx"], "missing": [], "needs_owner": ""}"#,
);

struct Case {
    name: &'static str,
    edits: &'static [(&'static str, &'static str)],
    state: &'static str,
    review: Option<&'static str>,
    critic: Option<&'static str>,
    overall: &'static str,
    criteria: &'static str,
}

const NONE: Option<&str> = Some("open: none");

fn slot<'a>(v: &'a mut Value, key: &str) -> &'a mut Value {
    if let Value::Obj(m) = v {
        if !m.iter().any(|(k, _)| k == key) {
            m.push((key.to_string(), Value::Null));
        }
    }
    match v {
        Value::Arr(a) => &mut a[key.parse::<usize>().unwrap()],
        Value::Obj(m) => &mut m.iter_mut().find(|(k, _)| k == key).unwrap().1,
        _ => panic!("no {key} in a scalar"),
    }
}

fn evidence(edits: &[(&str, &str)]) -> Value {
    let mut ev = parse(GREEN).unwrap();
    for (path, json) in edits {
        if let Some(key) = path.strip_prefix('-') {
            if let Value::Obj(m) = &mut ev {
                m.retain(|(k, _)| k != key);
            }
            continue;
        }
        let (path, push) = match path.strip_suffix('+') {
            Some(p) => (p, true),
            None => (*path, false),
        };
        let target = path.split('.').fold(&mut ev, slot);
        match (push, target) {
            (true, Value::Arr(a)) => a.push(parse(json).unwrap()),
            (true, _) => panic!("{path} is no list"),
            (false, t) => *t = parse(json).unwrap(),
        }
    }
    ev
}

fn review_text(body: &str) -> String {
    format!("task_id: {TASK}\nNo blockers.\n{body}\n")
}

fn critic_text(body: &str) -> String {
    format!("task_id: {TASK}\nopened: ref.png\n{body}\n")
}

fn verdict_of(ev: &Value, state: &str, review: Option<&str>, critic: Option<&str>) -> Value {
    let (review, critic) = (review.map(review_text), critic.map(critic_text));
    judge(&Inputs {
        task_id: TASK,
        evidence: ev,
        state,
        review: review.as_deref().map(|text| Capture {
            name: "0002-adversarial-review-a1.md",
            text,
        }),
        critic: critic.as_deref().map(|text| Capture {
            name: "0003-design-critic-c1.md",
            text,
        }),
        ci_paths: &CI,
        also: &[],
    })
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn criteria(v: &Value) -> String {
    let Some(Value::Arr(cs)) = v.get("criteria") else {
        return String::new();
    };
    let pairs: Vec<String> = cs
        .iter()
        .map(|c| format!("{}={}", text(c, "name"), text(c, "status")))
        .collect();
    pairs.join(" ")
}

fn criterion<'a>(v: &'a Value, name: &str) -> &'a Value {
    let Some(Value::Arr(cs)) = v.get("criteria") else {
        panic!("no criteria")
    };
    cs.iter().find(|c| text(c, "name") == name).unwrap()
}

const CASES: &[Case] = &[
    Case { name: "every step 0, check red to green, open: none", edits: &[], state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "a red Verify step", edits: &[RED_TEST], state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=UNMET check=MET adversarial-review=MET" },
    Case { name: "a red step ruled pre-existing but no reason class (lazy unverified)", edits: &[RED_TEST], state: "",
        review: Some("- test: pre-existing (HEAD fails it too)\nopen: none"), critic: None,
        overall: "unmet", criteria: "verify=UNMET check=MET adversarial-review=MET" },
    Case { name: "...with a bold bullet **needs-owner:** <class> in STATE.md", edits: &[RED_TEST],
        state: "- **needs-owner:** external:ci the flaky suite fails on HEAD too\n",
        review: Some("- test: pre-existing (HEAD fails it too)\nopen: none"), critic: None,
        overall: "all-met-with-unverified", criteria: "verify=not-verified check=MET adversarial-review=MET" },
    Case { name: "...or the ## needs-owner section form", edits: &[RED_TEST],
        state: "## needs-owner\nexternal:ci the flaky suite fails on HEAD too\n",
        review: Some("- test: pre-existing (HEAD fails it too)\nopen: none"), critic: None,
        overall: "all-met-with-unverified", criteria: "verify=not-verified check=MET adversarial-review=MET" },
    Case { name: "a ruling outside the captured answer does not count", edits: &[RED_TEST], state: "",
        review: NONE, critic: None, overall: "unmet", criteria: "verify=UNMET check=MET adversarial-review=MET" },
    Case { name: "a [manual: hardware:iphone] step that never ran",
        edits: &[("steps+", r#"{"label": "device", "exit": null, "status": "not verified: manual", "manual_class": "hardware:iphone"}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify:device=not-verified check=MET adversarial-review=MET" },
    Case { name: "a bare [manual] step (no class)",
        edits: &[("steps+", r#"{"label": "device", "exit": null, "status": "not verified: manual", "manual_class": null}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify:device=UNMET check=MET adversarial-review=MET" },
    Case { name: "...an unknown class (later)",
        edits: &[("steps+", r#"{"label": "device", "exit": null, "status": "not verified: manual", "manual_class": "later"}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify:device=UNMET check=MET adversarial-review=MET" },
    Case { name: "a step with no inline command and no class",
        edits: &[("steps+", r#"{"label": "look", "exit": null, "status": "not verified: no inline command"}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify:look=UNMET check=MET adversarial-review=MET" },
    Case { name: "...STATE.md needs-owner never classifies a Verify step",
        edits: &[("steps+", r#"{"label": "look", "exit": null, "status": "not verified: no inline command"}"#)],
        state: "needs-owner: permission:tcc screen recording grant\n", review: NONE, critic: None,
        overall: "unmet", criteria: "verify:look=UNMET check=MET adversarial-review=MET" },
    Case { name: "a check green on HEAD (vacuous)", edits: &[("check.head_exit", "0")], state: "", review: NONE,
        critic: None, overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "a check red on the tree", edits: &[("check.tree_exit", "1")], state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "a check that could not run on HEAD (127) is no red", edits: &[("check.head_exit", "127")], state: "",
        review: NONE, critic: None, overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "no check declared", edits: &[("check", "null")], state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "...no-check: external:telegram in the done_condition",
        edits: &[("check", "null"), ("done_condition", r#""it greets\nno-check: external:telegram the bot answers only in prod""#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=not-verified adversarial-review=MET" },
    Case { name: "...or a no-check: line in STATE.md", edits: &[("check", "null")],
        state: "## done_condition\nit greets\n\nno-check: hardware:watch the reminder fires on the wrist\n",
        review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=not-verified adversarial-review=MET" },
    Case { name: "...no-check: with no valid class",
        edits: &[("check", "null"), ("done_condition", r#""no-check: trivial rename""#)], state: "", review: NONE,
        critic: None, overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "...a test-only diff needs no check",
        edits: &[("check", "null"), ("changed", r#"["src/a.test.ts", "tests/test_b.py", "AppTests/CTests.swift", "bin/test-x"]"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "...a test plus a source file is no test-only diff",
        edits: &[("check", "null"), ("changed", r#"["src/a.test.ts", "src/a.ts"]"#)], state: "", review: NONE,
        critic: None, overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "...a run with no diff (dogfood) needs no check",
        edits: &[("check", "null"), ("diff_stat", r#""""#), ("porcelain", r#""""#)], state: "", review: NONE,
        critic: None, overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "...but evidence with no diff record at all is no proof of an empty diff",
        edits: &[("check", "null"), ("-diff_stat", ""), ("-porcelain", "")], state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "...test-only read from porcelain when changed is absent",
        edits: &[("check", "null"), ("porcelain", r#"" M src/a.spec.ts\n?? e2e/flow.ts""#)], state: "",
        review: NONE, critic: None, overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "an open High in the last adversarial pass", edits: &[], state: "",
        review: Some("open:\n- High src/a.ts:12 the retry drops the last row"), critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "...an open: none typed elsewhere does not close a captured open High", edits: &[], state: "",
        review: Some("open:\n- High x"), critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "an adversarial pass with no open: line", edits: &[], state: "", review: Some(""), critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "`open:` then a lone `- none` bullet reads as closed", edits: &[], state: "",
        review: Some("open:\n- none"), critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "...but a none bullet beside a finding keeps it open", edits: &[], state: "",
        review: Some("open:\n- none\n- High a.ts:3 still racy"), critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "open list as a numbered item", edits: &[], state: "", review: Some("open:\n1. High a.ts:1 bad"),
        critic: None, overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "open list as a bare line", edits: &[], state: "", review: Some("open:\nHigh a.ts:1 bad"),
        critic: None, overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "open list after a blank line", edits: &[], state: "", review: Some("open:\n\n- High a.ts:1 bad"),
        critic: None, overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "open list as a + bullet", edits: &[], state: "", review: Some("open:\n+ High a.ts:1 bad"),
        critic: None, overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "open: with nothing", edits: &[], state: "", review: Some("open:"), critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "a bullet after the fenced open: none is not an open item", edits: &[], state: "",
        review: Some("```\nopen: none\n```\n- not checked: perf"), critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "a captured report with its own ## heading keeps its open: line", edits: &[], state: "",
        review: Some("## Report\n\nNo blockers.\n\nopen: none"), critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "a red step ruled real (\"not pre-existing\") stays unmet", edits: &[RED_TEST], state: "",
        review: Some("- test: real regression, not pre-existing\nopen: none"), critic: None,
        overall: "unmet", criteria: "verify=UNMET check=MET adversarial-review=MET" },
    Case { name: "no captured answer with a diff", edits: &[], state: "", review: None, critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=UNMET" },
    Case { name: "no diff: nothing to review", edits: &[("diff_stat", r#""""#), ("porcelain", r#""""#)], state: "",
        review: None, critic: None, overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "a FAILED diff gate",
        edits: &[("gates", r#"{"failed": [{"gate": "protected", "file": "ci.yml", "detail": "CI changed"}], "flagged": [], "fired": ["protected"]}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET gate:protected=UNMET" },
    Case { name: "...the owner's counted approval clears it",
        edits: &[("gates", r#"{"failed": [{"gate": "protected", "file": "ci.yml", "detail": "CI changed"}], "flagged": [], "fired": ["protected"]}"#),
            ("approvals", r#"[{"gate": "protected", "counted": true}]"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET gate:protected=MET" },
    Case { name: "...an approval that is not an owner turn does not",
        edits: &[("gates", r#"{"failed": [{"gate": "protected", "file": "ci.yml", "detail": "x"}], "flagged": [], "fired": ["protected"]}"#),
            ("approvals", r#"[{"gate": "protected", "counted": false}]"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET gate:protected=UNMET" },
    Case { name: "a FLAG waits for the owner",
        edits: &[("gates", r#"{"failed": [], "flagged": [{"gate": "deps", "file": "package.json", "detail": "a dependency changed"}], "fired": ["deps"]}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET gate:deps=not-verified" },
    Case { name: "a gate list with no fired names still judges its failed and flagged gates",
        edits: &[("gates", r#"{"failed": [{"gate": "zeta", "detail": "z"}], "flagged": [{"gate": "alpha", "detail": "a"}]}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET gate:alpha=not-verified gate:zeta=UNMET" },
    Case { name: "a UI change missing its shots",
        edits: &[("ui", r#"{"files": ["app/page.tsx"], "missing": ["no screenshots"], "needs_owner": ""}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET ui=UNMET" },
    Case { name: "...a needs-owner reason with no class",
        edits: &[("ui", r#"{"files": ["app/page.tsx"], "missing": [], "needs_owner": "no UI tests in this repo"}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET ui=UNMET" },
    Case { name: "...a needs-owner reason led by a class",
        edits: &[("ui", r#"{"files": ["app/page.tsx"], "missing": [], "needs_owner": "hardware:iphone no UI tests in this repo"}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET ui=not-verified" },
    Case { name: "...shots and a green UI test", edits: &[UI_OK], state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET ui=MET" },
    Case { name: "...a design-critic TASTE (nothing broken, a 7)", edits: &[UI_OK], state: "", review: NONE,
        critic: Some("home.png\nverdict: TASTE\nscores: purpose 8, hierarchy 7, layout 8, fidelity 7, restraint 9, craft 9\n- [taste] hero too quiet -> larger"),
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET ui=not-verified" },
    Case { name: "...a FAIL with a [defect] finding", edits: &[UI_OK], state: "", review: NONE,
        critic: Some("home.png\nverdict: FAIL\n- [defect] the title is clipped at 390 -> wrap it\n- [taste] spacing"),
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET ui=UNMET" },
    Case { name: "...one defective screen beside a passing one", edits: &[UI_OK], state: "", review: NONE,
        critic: Some("a.png\nverdict: PASS\nb.png\nverdict: FAIL\n- [defect] b overlaps the toolbar"),
        overall: "unmet", criteria: "verify=MET check=MET adversarial-review=MET ui=UNMET" },
    Case { name: "...a FAIL that names no [defect] (the old contract)", edits: &[UI_OK], state: "", review: NONE,
        critic: Some("home.png\nverdict: FAIL\nscore 6\n- spacing is off"),
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET ui=not-verified" },
    Case { name: "...a BLOCKED critic", edits: &[UI_OK], state: "", review: NONE,
        critic: Some("home.png\nverdict: BLOCKED\nthe image did not open"),
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET ui=not-verified" },
    Case { name: "...a later critic PASS", edits: &[UI_OK], state: "", review: NONE,
        critic: Some("home.png\nverdict: PASS\nscores: purpose 8, hierarchy 8, layout 9, fidelity 8, restraint 9, craft 9"),
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET ui=MET" },
    Case { name: "a [runtime] step green",
        edits: &[("runtime", r#"{"steps": ["drive"], "none": null}"#), ("steps+", r#"{"label": "drive", "exit": 0, "status": "ok"}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET runtime=MET" },
    Case { name: "no [runtime] step on a code diff", edits: &[("runtime", r#"{"steps": [], "none": null}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET runtime=not-verified" },
    Case { name: "...a STATE.md needs-owner line never relabels it", edits: &[("runtime", r#"{"steps": [], "none": null}"#)],
        state: "needs-owner: external:ci something else\n", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET runtime=not-verified" },
    Case { name: "no-runtime: <why>",
        edits: &[("runtime", r#"{"steps": [], "none": "a library, nothing to boot"}"#)], state: "", review: NONE,
        critic: None, overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET runtime=MET" },
    Case { name: "a red [runtime] step is unmet by verify, no second runtime item",
        edits: &[("runtime", r#"{"steps": ["drive"], "none": null}"#), ("steps+", r#"{"label": "drive", "exit": 1, "status": "failed"}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=UNMET check=MET adversarial-review=MET" },
    Case { name: "a docs, CI and tests diff has no runtime criterion",
        edits: &[("runtime", r#"{"steps": [], "none": null}"#), ("changed", r#"["README.md", "docs/a.md", ".gitlab-ci.yml", "src/a.test.ts"]"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "...one code path among them",
        edits: &[("runtime", r#"{"steps": [], "none": null}"#), ("changed", r#"["README.md", "src/a.ts"]"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=MET adversarial-review=MET runtime=not-verified" },
    Case { name: "an older bundle without runtime", edits: &[], state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "bug_fix with assertion fail-to-pass",
        edits: &[("bug_fix", "true"), ("check", r#"{"command": "pytest t.py", "tree_exit": 0, "head_exit": 1, "head_failure_kind": "assertion"}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met", criteria: "verify=MET check=MET adversarial-review=MET" },
    Case { name: "bug_fix pass-on-both",
        edits: &[("bug_fix", "true"), ("check", r#"{"command": "pytest t.py", "tree_exit": 0, "head_exit": 0, "head_failure_kind": "passed"}"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "bug_fix disallows the test-only check bypass",
        edits: &[("bug_fix", "true"), ("check", "null"), ("changed", r#"["tests/test_a.py"]"#)],
        state: "", review: NONE, critic: None,
        overall: "unmet", criteria: "verify=MET check=UNMET adversarial-review=MET" },
    Case { name: "bug_fix base build_error",
        edits: &[("bug_fix", "true"), ("check", r#"{"command": "pytest t.py", "tree_exit": 0, "head_exit": 1, "head_failure_kind": "build_error", "head_failure_detail": "ImportError: no x"}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=not-verified adversarial-review=MET" },
    Case { name: "bug_fix base setup_error",
        edits: &[("bug_fix", "true"), ("check", r#"{"command": "pytest t.py", "tree_exit": 0, "head_exit": 127, "head_failure_kind": "setup_error", "head_failure_detail": "exit 127"}"#)],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=not-verified adversarial-review=MET" },
    Case { name: "bug_fix fail_to_pass: skip",
        edits: &[("bug_fix", "true"), ("fail_to_pass_skip", r#""hardware race""#), ("check", "null")],
        state: "", review: NONE, critic: None,
        overall: "all-met-with-unverified", criteria: "verify=MET check=not-verified adversarial-review=MET" },
];

#[test]
fn each_case_gives_the_scripts_overall_and_criteria() {
    let mut wrong = Vec::new();
    for c in CASES {
        let v = verdict_of(&evidence(c.edits), c.state, c.review, c.critic);
        let got = (text(&v, "overall"), criteria(&v));
        if got != (c.overall, c.criteria.to_string()) {
            wrong.push(format!(
                "{}\n   want {} {}\n   got  {} {}",
                c.name, c.overall, c.criteria, got.0, got.1
            ));
        }
        if let Err(e) = schema::verdict(&v) {
            wrong.push(format!("{}: not squad.verdict/v1: {e}", c.name));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} cases differ:\n{}",
        wrong.len(),
        CASES.len(),
        wrong.join("\n")
    );
}

fn class_of<'a>(v: &'a Value, name: &str) -> &'a str {
    text(criterion(v, name), "class")
}

fn case(name: &str) -> Value {
    let c = CASES.iter().find(|c| c.name == name).unwrap();
    verdict_of(&evidence(c.edits), c.state, c.review, c.critic)
}

#[test]
fn each_not_verified_item_carries_the_scripts_class() {
    let classes = [
        (
            "...with a bold bullet **needs-owner:** <class> in STATE.md",
            "verify",
            "external:ci",
        ),
        (
            "a [manual: hardware:iphone] step that never ran",
            "verify:device",
            "hardware:iphone",
        ),
        (
            "...no-check: external:telegram in the done_condition",
            "check",
            "external:telegram",
        ),
        (
            "...or a no-check: line in STATE.md",
            "check",
            "hardware:watch",
        ),
        (
            "a FLAG waits for the owner",
            "gate:deps",
            "owner-taste:gate-deps",
        ),
        (
            "...a needs-owner reason led by a class",
            "ui",
            "hardware:iphone",
        ),
        (
            "...a design-critic TASTE (nothing broken, a 7)",
            "ui",
            "owner-taste:design-critic",
        ),
        (
            "...a FAIL that names no [defect] (the old contract)",
            "ui",
            "owner-taste:design-critic",
        ),
        (
            "...a BLOCKED critic",
            "ui",
            "owner-taste:design-critic-blocked",
        ),
        (
            "no [runtime] step on a code diff",
            "runtime",
            "owner-taste:no-runtime",
        ),
        (
            "...a STATE.md needs-owner line never relabels it",
            "runtime",
            "owner-taste:no-runtime",
        ),
        (
            "bug_fix base build_error",
            "check",
            "owner-taste:bug-base-build-error",
        ),
        (
            "bug_fix base setup_error",
            "check",
            "owner-taste:bug-base-setup-error",
        ),
        (
            "bug_fix fail_to_pass: skip",
            "check",
            "owner-taste:bug-no-unit-test",
        ),
    ];
    for (name, criterion, class) in classes {
        let v = case(name);
        assert_eq!(class_of(&v, criterion), class, "{name}");
        let Some(Value::Arr(cs)) = v.get("classes") else {
            panic!("{name}: no classes")
        };
        assert!(
            cs.iter().any(|c| text(c, "class") == class),
            "{name}: classes lacks {class}"
        );
    }
}

#[test]
fn a_blocked_screen_beside_a_taste_one_is_blocked() {
    let v = verdict_of(
        &evidence(&[UI_OK]),
        "",
        NONE,
        Some("a.png\nverdict: TASTE\nb.png\nverdict: BLOCKED"),
    );
    assert_eq!(class_of(&v, "ui"), "owner-taste:design-critic-blocked");
}

#[test]
fn the_why_names_what_is_open_and_where_the_answer_goes() {
    let v = case("an open High in the last adversarial pass");
    assert!(
        text(criterion(&v, "adversarial-review"), "why").contains("the retry drops the last row")
    );
    let v = case("no captured answer with a diff");
    assert!(text(criterion(&v, "adversarial-review"), "why").contains("`task_id: <id>`"));
    let v = case("a [manual: hardware:iphone] step that never ran");
    let Some(Value::Arr(nv)) = v.get("not_verified") else {
        panic!("no not_verified")
    };
    let first = nv[0].as_str().unwrap();
    assert!(
        first.starts_with("verify:device [hardware:iphone]: "),
        "{first}"
    );
}

#[test]
fn the_verdict_carries_the_evidences_repo_sha_and_done_condition() {
    let v = case("every step 0, check red to green, open: none");
    assert_eq!(text(&v, "schema"), "squad.verdict/v1");
    assert_eq!(text(&v, "task_id"), TASK);
    assert_eq!(text(&v, "repo"), "app");
    assert_eq!(text(&v, "judge"), "squad verdict");
    assert_eq!(text(&v, "done_condition"), "it greets");
    let sha = v.get("tested_sha").unwrap();
    assert_eq!((text(sha, "base"), text(sha, "diff")), ("b1", "d1"));
    assert!(v.get("repos").is_none());
}

#[test]
fn also_names_the_second_repo_the_task_changed() {
    let ev = evidence(&[]);
    let also = ["web".to_string()];
    let v = judge(&Inputs {
        task_id: TASK,
        evidence: &ev,
        state: "",
        review: Some(Capture {
            name: "0001-adversarial-review-a1.md",
            text: "open: none",
        }),
        critic: None,
        ci_paths: &CI,
        also: &also,
    });
    let repos = v.get("repos").unwrap();
    assert!(repos.py_eq(&parse(r#"["app", "web"]"#).unwrap()));
}

#[test]
fn the_latest_capture_of_each_kind_is_the_last_name_sorted() {
    let names: Vec<String> = [
        "0003-adversarial-review-a1.md",
        "0010-adversarial-review-a1.md",
        "0011-design-critic-c1.md",
        "0012-adversarial-review-a1.txt",
        ".0099-adversarial-review-a1.md",
        "0009-design-critic-c1.md",
    ]
    .map(String::from)
    .to_vec();
    assert_eq!(
        latest(&names, "adversarial-review").unwrap(),
        "0010-adversarial-review-a1.md"
    );
    assert_eq!(
        latest(&names, "design-critic").unwrap(),
        "0011-design-critic-c1.md"
    );
    assert!(latest(&names, "claim-auditor").is_none());
}

#[test]
fn the_criterion_table_lands_in_evidence_md_once() {
    let v = case("every step 0, check red to green, open: none");
    let once = with_block("# Evidence\n", &v);
    assert!(once.contains("| `check` | MET |"), "{once}");
    assert!(once.contains("overall: **all-met**"), "{once}");
    let twice = with_block(&once, &v);
    assert_eq!(twice, once);
    let later = with_block(&format!("{once}\n## Notes\nkept\n"), &v);
    assert_eq!(later.matches(HEAD).count(), 1, "{later}");
    assert!(
        later.starts_with("# Evidence\n\n## Notes\nkept\n"),
        "{later}"
    );
    let first = with_block(&format!("{HEAD}\nold\n## Notes\nkept\n"), &v);
    assert!(first.starts_with("## Notes\nkept\n\n## Verdict"), "{first}");
    let both = with_block(&format!("# Evidence\n\n{SCRIPT_HEAD}\nold\n"), &v);
    assert_eq!(
        both, once,
        "the script's table is replaced, not kept beside ours"
    );
    assert!(later.ends_with("| `adversarial-review` | MET | the latest captured answer (0002-adversarial-review-a1.md) says `open: none` |\n\n"), "{later}");
}

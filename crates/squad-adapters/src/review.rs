use squad_core::json::{parse, Value};

pub const MAX_DIFF_BYTES: usize = 60_000;
pub const MAX_FINDINGS_BYTES: usize = 4_000;
pub const TIMEOUT_MINUTES: f64 = 10.0;
pub const TOOLS: &str = "Read,Grep,Glob";
pub const NONE: &str = "AI review: no blocking issues";
pub const MIN_CONFIDENCE: i64 = 80;
pub const MAX_FINDINGS: usize = 5;
pub const SCHEMA: &str = r#"{"type":"object","additionalProperties":false,"required":["status","issues"],"properties":{"status":{"type":"string","enum":["NO_ISSUES","ISSUES_FOUND"]},"issues":{"type":"array","maxItems":5,"items":{"type":"object","additionalProperties":false,"required":["file","line","category","confidence","description","why_tests_missed"],"properties":{"file":{"type":"string"},"line":{"type":"integer"},"category":{"type":"string","enum":["requirement_gap","weak_test","runtime_risk","claude_md_violation"]},"confidence":{"type":"integer","minimum":0,"maximum":100},"description":{"type":"string"},"why_tests_missed":{"type":"string"}}}}}}"#;
const CATEGORIES: [&str; 4] = [
    "requirement_gap",
    "weak_test",
    "runtime_risk",
    "claude_md_violation",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub file: String,
    pub line: i64,
    pub category: String,
    pub confidence: i64,
    pub description: String,
    pub why_tests_missed: String,
}

pub fn cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\n[cut: {} more bytes]", &text[..end], text.len() - end)
}

pub fn input(card: &str, diff: &str) -> String {
    format!(
        "<ticket>\n{card}\n</ticket>\n\n<diff>\n{}\n</diff>\n",
        cap(diff, MAX_DIFF_BYTES)
    )
}

pub fn result_of(log: &str) -> String {
    log.lines()
        .rev()
        .filter_map(|l| parse(l.trim()).ok())
        .find_map(|v| v.get("result").and_then(Value::as_str).map(String::from))
        .unwrap_or_else(|| log.to_string())
}

fn structured(log: &str) -> Result<Value, String> {
    let whole = parse(log.trim()).map_err(|_| "the reviewer's output is not JSON".to_string())?;
    let found = match &whole {
        Value::Arr(all) => all
            .iter()
            .rev()
            .find(|v| v.get("result").is_some())
            .cloned(),
        v => Some(v.clone()),
    };
    let envelope = found.ok_or("the reviewer's output has no result")?;
    if let Some(v @ Value::Obj(_)) = envelope.get("structured_output") {
        return Ok(v.clone());
    }
    let text = envelope
        .get("result")
        .and_then(Value::as_str)
        .ok_or("the reviewer's output has no structured result")?;
    parse(text.trim()).map_err(|_| "the reviewer's result is not JSON".to_string())
}

fn finding(v: &Value) -> Result<Finding, String> {
    let bad = |k: &str| format!("the reviewer's issue has no valid `{k}`");
    let text = |k: &str| {
        v.get(k)
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or_else(|| bad(k))
    };
    let whole = |k: &str| {
        v.get(k)
            .and_then(Value::as_f64)
            .filter(|n| n.fract() == 0.0)
            .map(|n| n as i64)
            .ok_or_else(|| bad(k))
    };
    let category = text("category")?;
    let confidence = whole("confidence")?;
    if !CATEGORIES.contains(&category.as_str()) || !(0..=100).contains(&confidence) {
        return Err(bad("category or confidence"));
    }
    Ok(Finding {
        file: text("file")?,
        line: whole("line")?,
        category,
        confidence,
        description: text("description")?,
        why_tests_missed: text("why_tests_missed")?,
    })
}

pub fn findings(log: &str, changed: &[String]) -> Result<Vec<Finding>, String> {
    let out = structured(log)?;
    let status = out.get("status").and_then(Value::as_str).unwrap_or("");
    let Some(Value::Arr(issues)) = out.get("issues") else {
        return Err("the reviewer's result has no `issues` list".into());
    };
    if !["NO_ISSUES", "ISSUES_FOUND"].contains(&status) {
        return Err(format!(
            "the reviewer's status {status:?} is not in the schema"
        ));
    }
    let mut all = issues.iter().map(finding).collect::<Result<Vec<_>, _>>()?;
    if status == "NO_ISSUES" {
        return Ok(Vec::new());
    }
    all.retain(|f| f.confidence >= MIN_CONFIDENCE && changed.contains(&f.file));
    all.sort_by_key(|f| std::cmp::Reverse(f.confidence));
    all.truncate(MAX_FINDINGS);
    Ok(all)
}

pub fn block(outcome: Result<Vec<Finding>, String>) -> String {
    match outcome {
        Err(why) => format!("AI review: did not run ({why}); review this change by hand."),
        Ok(found) if found.is_empty() => NONE.to_string(),
        Ok(found) => {
            let items: Vec<String> = found
                .iter()
                .map(|f| {
                    format!(
                        "- `{}:{}` [{}, confidence {}]: {}\n  Why tests missed it: {}",
                        f.file, f.line, f.category, f.confidence, f.description, f.why_tests_missed
                    )
                })
                .collect();
            format!(
                "AI review: findings for the human to weigh (one read-only pass, not re-checked)\n\n{}",
                cap(&items.join("\n"), MAX_FINDINGS_BYTES)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(file: &str, confidence: i64) -> String {
        format!(
            r#"{{"file":"{file}","line":3,"category":"weak_test","confidence":{confidence},"description":"d {confidence}","why_tests_missed":"w"}}"#
        )
    }

    fn log(status: &str, issues: &[String]) -> String {
        format!(
            r#"{{"type":"result","result":"x","structured_output":{{"status":"{status}","issues":[{}]}}}}"#,
            issues.join(",")
        )
    }

    fn changed() -> Vec<String> {
        vec!["a.rs".to_string(), "b.rs".to_string()]
    }

    #[test]
    fn the_input_wraps_card_and_capped_diff_in_tags_and_cuts_on_a_char_boundary() {
        let text = input("the card", "small diff");
        assert_eq!(
            text,
            "<ticket>\nthe card\n</ticket>\n\n<diff>\nsmall diff\n</diff>\n"
        );
        let big = input("c", &"\u{e9}".repeat(MAX_DIFF_BYTES));
        assert!(big.contains("[cut: ") && big.len() < MAX_DIFF_BYTES + 200);
    }

    #[test]
    fn findings_below_80_are_dropped_and_more_than_five_are_trimmed_highest_first() {
        let issues: Vec<String> = [79, 80, 85, 90, 99, 81, 82, 95, 50]
            .iter()
            .map(|c| issue("a.rs", *c))
            .collect();
        let got = findings(&log("ISSUES_FOUND", &issues), &changed()).unwrap();
        let scores: Vec<i64> = got.iter().map(|f| f.confidence).collect();
        assert_eq!(scores, vec![99, 95, 90, 85, 82]);
    }

    #[test]
    fn a_finding_on_a_file_outside_the_diff_is_dropped() {
        let issues = vec![issue("other.rs", 99), issue("b.rs", 90)];
        let got = findings(&log("ISSUES_FOUND", &issues), &changed()).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].file, "b.rs");
    }

    #[test]
    fn nothing_that_survives_renders_the_one_line_and_findings_render_one_item_each() {
        let none = findings(&log("NO_ISSUES", &[]), &changed()).unwrap();
        assert_eq!(block(Ok(none)), NONE);
        let weak = findings(&log("ISSUES_FOUND", &[issue("a.rs", 40)]), &changed()).unwrap();
        assert_eq!(block(Ok(weak)), NONE);
        let got = findings(
            &log("ISSUES_FOUND", &[issue("a.rs", 90), issue("b.rs", 85)]),
            &changed(),
        )
        .unwrap();
        let text = block(Ok(got));
        assert!(
            text.starts_with("AI review: findings for the human"),
            "{text}"
        );
        assert!(
            text.contains("- `a.rs:3` [weak_test, confidence 90]: d 90\n  Why tests missed it: w"),
            "{text}"
        );
        assert!(
            text.contains("- `b.rs:3` [weak_test, confidence 85]"),
            "{text}"
        );
    }

    #[test]
    fn invalid_output_means_the_review_did_not_run() {
        let bad = [
            "not json".to_string(),
            "{\"result\":\"plain words\"}".to_string(),
            log("MAYBE", &[]),
            log("ISSUES_FOUND", &[issue("a.rs", 101)]),
            log("ISSUES_FOUND", &["{\"file\":\"a.rs\"}".to_string()]),
            "{\"structured_output\":{\"status\":\"NO_ISSUES\"}}".to_string(),
        ];
        for b in bad {
            let err = findings(&b, &changed()).unwrap_err();
            assert!(
                block(Err(err)).starts_with("AI review: did not run ("),
                "{b}"
            );
        }
    }

    #[test]
    fn the_real_claude_json_envelope_parses_from_structured_output_or_the_result_text() {
        let real = r#"{"type":"result","subtype":"success","is_error":false,"result":"{\"status\":\"ISSUES_FOUND\",\"issues\":[{\"file\":\"math.js\",\"line\":2,\"category\":\"requirement_gap\",\"confidence\":98,\"description\":\"add(\\\"1\\\", 2) must throw\",\"why_tests_missed\":\"no tests\"}]}","structured_output":{"status":"ISSUES_FOUND","issues":[{"file":"math.js","line":2,"category":"requirement_gap","confidence":98,"description":"add(\"1\", 2) must throw","why_tests_missed":"no tests"}]}}"#;
        let got = findings(real, &["math.js".to_string()]).unwrap();
        assert_eq!((got[0].line, got[0].confidence), (2, 98));
        let only_result = real.replace("structured_output", "other");
        assert_eq!(
            findings(&only_result, &["math.js".to_string()]).unwrap(),
            got
        );
    }

    #[test]
    fn the_result_comes_from_the_claude_json_else_the_raw_text() {
        assert_eq!(result_of("{\"type\":\"result\",\"result\":\"hi\"}\n"), "hi");
        assert_eq!(result_of("plain words"), "plain words");
    }
}

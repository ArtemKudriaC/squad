use squad_core::json::{parse, Value};

pub const MAX_DIFF_BYTES: usize = 60_000;
pub const MAX_FINDINGS_BYTES: usize = 4_000;
pub const TIMEOUT_MINUTES: f64 = 10.0;
pub const TOOLS: &str = "Read,Grep,Glob";
pub const NONE: &str = "AI review: no blocking issues";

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

pub fn prompt(card: &str, diff: &str) -> String {
    format!(
        "You review one finished change, read only: do not edit or create files. Below are the card the change was made for and its git diff. Report only real blocking problems: a bug, something the card asks for that is missing, a security or data-loss risk, a test that checks nothing. Leave out style remarks. If there is nothing blocking, reply with exactly `{NONE}`. Otherwise reply with a short list, one item per line as `path:line: problem`.\n\n## Card\n\n{card}\n\n## Diff\n\n{}",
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

pub fn block(outcome: Result<&str, &str>) -> String {
    let did_not_run = |why: &str| {
        format!(
            "{} ({why}); review this change by hand.",
            "AI review: did not run"
        )
    };
    match outcome {
        Err(why) => did_not_run(why),
        Ok(text) => match text.trim() {
            "" => did_not_run("the reviewer returned nothing"),
            t if t.to_lowercase().starts_with(&NONE.to_lowercase()) => NONE.to_string(),
            t => format!(
                "AI review: findings for the human to weigh (one read-only pass, not re-checked)\n\n{}",
                cap(t, MAX_FINDINGS_BYTES)
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_diff_is_cut_at_the_cap_on_a_char_boundary_and_says_so() {
        let diff = "é".repeat(MAX_DIFF_BYTES);
        let p = prompt("the card", &diff);
        assert!(
            p.contains("the card") && p.contains("[cut: "),
            "{}",
            &p[..300]
        );
        assert!(p.len() < MAX_DIFF_BYTES + 1500);
        assert!(!prompt("c", "small diff").contains("[cut"));
    }

    #[test]
    fn the_result_comes_from_the_claude_json_else_the_raw_text() {
        let log = "{\"type\":\"result\",\"result\":\"AI review: no blocking issues\"}\n";
        assert_eq!(result_of(log), NONE);
        assert_eq!(result_of("plain words"), "plain words");
    }

    #[test]
    fn no_findings_a_list_and_a_failed_call_each_give_their_own_block() {
        assert_eq!(block(Ok("AI review: no blocking issues.")), NONE);
        let found = block(Ok("a.rs:3: unchecked index"));
        assert!(
            found.starts_with("AI review: findings for the human"),
            "{found}"
        );
        assert!(found.ends_with("a.rs:3: unchecked index"), "{found}");
        assert!(block(Err("timed out")).starts_with("AI review: did not run (timed out)"));
        assert!(block(Ok("  ")).starts_with("AI review: did not run"));
    }
}

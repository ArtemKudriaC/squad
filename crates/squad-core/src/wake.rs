use crate::json::{py_str, Value};
use crate::queue::text;

pub const RETRY_SEC: f64 = 15.0 * 60.0;
pub const PUSH_MAX: usize = 200;
pub const PER_HOUR: u32 = 6;
pub const PROGRESS_SEC: f64 = 60.0 * 60.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Owner,
    Lead,
    Routine,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Owner => "owner-needed",
            Class::Lead => "lead-needed",
            Class::Routine => "routine",
        }
    }
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn class(w: &Value, label: &str) -> (Class, String) {
    let status = text(w, "status");
    let reason = one_line(text(w, "reason"));
    let why = |fallback: &str| {
        if reason.is_empty() {
            fallback.to_string()
        } else {
            reason.clone()
        }
    };
    match status {
        "done" | "queued" | "running" | "cancelled" => (Class::Routine, status.to_string()),
        "waits_owner" if w.get("waits_main").is_some_and(Value::truthy) => {
            (Class::Routine, "waits for main to go green".into())
        }
        "waits_owner" => (Class::Owner, why("its merge request waits for the owner")),
        "needs_owner" => (Class::Owner, why("failed attempts reached maxFailures")),
        _ if label == "blocked" => (Class::Owner, why("blocked: it waits for the owner")),
        _ if label == "format_refused" => (Class::Lead, why("the ship step refused it")),
        "verified" => (Class::Lead, why("verified but not shipped")),
        _ => (Class::Lead, why(status)),
    }
}

pub fn next_card(statuses: &[&str], unrun: &[String]) -> bool {
    !unrun.is_empty() && !statuses.iter().any(|s| matches!(*s, "queued" | "running"))
}

pub fn wake_line(w: &Value, label: &str, reason: &str) -> String {
    let or_none = |s: &str| {
        if s.is_empty() {
            "none".to_string()
        } else {
            s.to_string()
        }
    };
    format!(
        "- {}: status {}, outcome_label {}, run {}, reason: {}",
        text(w, "key"),
        or_none(text(w, "status")),
        or_none(label),
        or_none(text(w, "task_id")),
        reason
    )
}

pub fn wake_text(p: &str, id: &str, summary: &str, lines: &[String], file: &str) -> String {
    format!(
        "squad: batch {id} finished ({summary}). These cards wait on the lead:\n{}\n\
         Read squad status {p} --json, act on each card above, then run: squad inbox {p} --consume {file}\n",
        lines.join("\n")
    )
}

pub fn prompt(p: &str, files: &[String]) -> String {
    let consume: Vec<String> = files
        .iter()
        .map(|f| format!("squad inbox {p} --consume {f}"))
        .collect();
    format!(
        "You are coordinator-{p}, for one turn. Read these unconsumed wake files in the inbox/ of project {p} in the squad state: {}. \
         Read squad status {p} --json, act on each card they list (run it again, end it, or file the next card), \
         then mark each file consumed and exit:\n{}",
        files.join(", "),
        consume.join("\n")
    )
}

pub fn push_text(p: &str, card: &str, class: Class, reason: &str) -> String {
    let head = format!("{p}: {card}: {}: ", class.name());
    let tail = "; squad needs-you";
    let room = PUSH_MAX.saturating_sub(head.chars().count() + tail.chars().count());
    let reason: String = one_line(reason).chars().take(room).collect();
    format!("{head}{reason}{tail}")
}

pub fn progress_text(p: &str, card: &str, what: &str) -> String {
    let head = format!("{p}: {card}: ");
    let room = PUSH_MAX.saturating_sub(head.chars().count());
    let what: String = one_line(what).chars().take(room).collect();
    format!("{head}{what}")
}

pub fn push_key(p: &str, w: &Value, label: &str) -> String {
    format!(
        "{p}/{}/{}/{}/{}",
        text(w, "key"),
        text(w, "status"),
        label,
        py_str(w.get("attempt").unwrap_or(&Value::Null))
    )
}

#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    Seen,
    Send,
    Hold,
}

fn sent_in_hour(rows: &[Value], now: f64) -> u32 {
    rows.iter()
        .filter(|r| text(r, "kind") != "held")
        .filter(|r| now - crate::journal::iso_epoch(text(r, "ts")) < 3600.0)
        .count() as u32
}

pub fn gate(rows: &[Value], key: &str, now: f64, max: u32) -> Gate {
    if rows.iter().any(|r| text(r, "key") == key) {
        Gate::Seen
    } else if sent_in_hour(rows, now) < max {
        Gate::Send
    } else {
        Gate::Hold
    }
}

pub fn more(rows: &[Value], now: f64, max: u32) -> Option<usize> {
    let last = rows.iter().rposition(|r| text(r, "kind") == "more");
    let n = rows[last.map_or(0, |i| i + 1)..]
        .iter()
        .filter(|r| text(r, "kind") == "held")
        .count();
    (n > 0 && sent_in_hour(rows, now) < max).then_some(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    fn w(json: &str) -> Value {
        parse(json).unwrap()
    }

    fn class_of(json: &str, label: &str) -> Class {
        class(&w(json), label).0
    }

    #[test]
    fn a_merge_waiting_for_the_owner_is_owner_needed() {
        let r = class(
            &w(r#"{"key": "k", "status": "waits_owner", "reason": "judge path: x"}"#),
            "",
        );
        assert_eq!(r, (Class::Owner, "judge path: x".into()));
    }

    #[test]
    fn a_merge_waiting_for_main_is_routine() {
        assert_eq!(
            class_of(r#"{"status": "waits_owner", "waits_main": true}"#, ""),
            Class::Routine
        );
    }

    #[test]
    fn a_decision_to_the_owner_is_owner_needed() {
        assert_eq!(class_of(r#"{"status": "failed"}"#, "blocked"), Class::Owner);
    }

    #[test]
    fn a_block_is_owner_needed() {
        let r = class(
            &w(r#"{"status": "stopped", "reason": "no key"}"#),
            "blocked",
        );
        assert_eq!(r, (Class::Owner, "no key".into()));
    }

    #[test]
    fn needs_owner_after_max_failures_is_owner_needed() {
        assert_eq!(class_of(r#"{"status": "needs_owner"}"#, ""), Class::Owner);
    }

    #[test]
    fn unmet_failed_stalled_interrupted_are_lead_needed() {
        for s in ["unmet", "failed", "stalled", "interrupted"] {
            let json = format!(r#"{{"status": "{s}"}}"#);
            assert_eq!(class(&w(&json), ""), (Class::Lead, s.to_string()), "{s}");
        }
    }

    #[test]
    fn a_reaped_worker_is_lead_needed() {
        let r = class(
            &w(r#"{"status": "failed", "reason": "the worker died"}"#),
            "interrupted",
        );
        assert_eq!(r, (Class::Lead, "the worker died".into()));
    }

    #[test]
    fn verified_but_not_shipped_is_lead_needed() {
        let r = class(&w(r#"{"status": "verified"}"#), "interrupted");
        assert_eq!(r, (Class::Lead, "verified but not shipped".into()));
    }

    #[test]
    fn a_ship_refusal_is_lead_needed() {
        let r = class(&w(r#"{"status": "failed"}"#), "format_refused");
        assert_eq!(r, (Class::Lead, "the ship step refused it".into()));
    }

    #[test]
    fn done_queued_running_cancelled_are_routine() {
        for s in ["done", "queued", "running", "cancelled"] {
            let json = format!(r#"{{"status": "{s}"}}"#);
            assert_eq!(class_of(&json, "blocked"), Class::Routine, "{s}");
        }
    }

    #[test]
    fn an_idle_project_with_an_unrun_card_is_lead_needed() {
        let unrun = vec!["next".to_string()];
        assert!(next_card(&["done", "failed"], &unrun));
        assert!(!next_card(&["done", "queued"], &unrun));
        assert!(!next_card(&["done", "running"], &unrun));
        assert!(!next_card(&["done"], &[]));
    }

    #[test]
    fn a_push_is_one_line_of_at_most_200_characters() {
        let t = push_text("p", "k", Class::Owner, &"why\nnot ".repeat(80));
        assert!(t.chars().count() <= PUSH_MAX, "{}", t.chars().count());
        assert!(!t.contains('\n'));
        assert!(t.starts_with("p: k: owner-needed: why not"));
        assert!(t.ends_with("; squad needs-you"));
    }

    #[test]
    fn the_wake_and_the_prompt_name_no_bin_squad_and_no_report() {
        let line = wake_line(
            &w(r#"{"key": "k", "status": "unmet", "task_id": "r-1"}"#),
            "progressed_failed",
            "unmet",
        );
        assert_eq!(
            line,
            "- k: status unmet, outcome_label progressed_failed, run r-1, reason: unmet"
        );
        let t = wake_text("p", "1", "1 cards: 1 unmet", &[line], "x-batch-1.md");
        let pr = prompt("p", &["x-batch-1.md".into(), "y-batch-2.md".into()]);
        for s in [&t, &pr] {
            assert!(!s.contains("bin/squad") && !s.contains("report"), "{s}");
            assert!(s.contains("squad status p --json"), "{s}");
        }
        assert!(t.contains("squad inbox p --consume x-batch-1.md"));
        assert!(pr.ends_with(
            "squad inbox p --consume x-batch-1.md\nsquad inbox p --consume y-batch-2.md"
        ));
    }

    fn row(kind: &str, key: &str, ts: &str) -> Value {
        w(&format!(
            r#"{{"kind": "{kind}", "key": "{key}", "ts": "{ts}"}}"#
        ))
    }

    #[test]
    fn a_key_is_pushed_once_and_the_hour_holds_at_most_max() {
        let now = crate::journal::iso_epoch("2026-12-05T12:00:00Z");
        let mut rows = vec![row("push", "a", "2026-12-05T11:30:00Z")];
        assert_eq!(gate(&rows, "a", now, 2), Gate::Seen);
        assert_eq!(gate(&rows, "b", now, 2), Gate::Send);
        rows.push(row("push", "b", "2026-12-05T11:40:00Z"));
        assert_eq!(gate(&rows, "c", now, 2), Gate::Hold);
        rows.push(row("held", "c", "2026-12-05T12:00:00Z"));
        rows.push(row("held", "d", "2026-12-05T12:00:00Z"));
        assert_eq!(gate(&rows, "c", now, 2), Gate::Seen);
        assert_eq!(more(&rows, now, 2), None);
        let later = crate::journal::iso_epoch("2026-12-05T12:31:00Z");
        assert_eq!(more(&rows, later, 2), Some(2));
        rows.push(row("more", "", "2026-12-05T12:31:00Z"));
        assert_eq!(more(&rows, later, 2), None);
    }
}

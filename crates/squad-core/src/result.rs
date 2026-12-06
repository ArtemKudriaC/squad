use crate::json::Value;
use crate::queue::{text, Forge};
use crate::schema::{overall_lets_it_ship, Overall};

pub const ENDS: [&str; 3] = ["failed", "unmet", "verified"];

pub fn by_verdict(verdict: &Value, reason: &str) -> Option<(&'static str, String)> {
    let overall = verdict.get("overall").and_then(Value::as_str)?;
    if overall_lets_it_ship(overall) {
        let why = match reason {
            "" => format!("verdict {overall}, not shipped"),
            r => r.to_string(),
        };
        return Some(("verified", why));
    }
    Overall::parse(overall)?;
    let unmet: Vec<&str> = match verdict.get("criteria") {
        Some(Value::Arr(cs)) => cs
            .iter()
            .filter(|c| text(c, "status") == "UNMET")
            .map(|c| text(c, "name"))
            .filter(|n| !n.is_empty())
            .collect(),
        _ => Vec::new(),
    };
    let names = match unmet.is_empty() {
        true => "no criterion named".to_string(),
        false => unmet.join(", "),
    };
    Some(("unmet", format!("verdict unmet: {names}")))
}

pub fn ended(w: &Value, reason: &str, forge: &dyn Forge) -> (&'static str, String) {
    let task = text(w, "task_id");
    let verdict = match task {
        "" => Value::Null,
        t => forge.run_file(t, "verdict.json"),
    };
    match by_verdict(&verdict, reason) {
        Some(("verified", _)) if shipped(task, forge) => ("failed", reason.to_string()),
        Some(end) => end,
        None => ("failed", reason.to_string()),
    }
}

pub fn judged(w: &Value, forge: &dyn Forge) -> bool {
    match text(w, "task_id") {
        "" => false,
        t => forge
            .run_file(t, "verdict.json")
            .get("overall")
            .is_some_and(Value::truthy),
    }
}

pub fn passed_unshipped(w: &Value, forge: &dyn Forge) -> bool {
    let task = text(w, "task_id");
    !task.is_empty()
        && matches!(
            forge
                .run_file(task, "verdict.json")
                .get("overall")
                .and_then(Value::as_str),
            Some("all-met" | "all-met-with-unverified")
        )
        && !shipped(task, forge)
}

pub fn cap_reason(w: &Value, forge: &dyn Forge, stops: i64) -> String {
    if passed_unshipped(w, forge) {
        format!("its run passed and did not ship; stopped {stops} times; it goes to the owner")
    } else {
        format!("stopped {stops} times before its result; it goes to the owner")
    }
}

fn shipped(task: &str, forge: &dyn Forge) -> bool {
    !task.is_empty()
        && forge
            .run_file(task, "SHIPPED.json")
            .get("mr_url")
            .is_some_and(Value::truthy)
}

pub fn read_as(w: &Value, forge: &dyn Forge) -> Value {
    if text(w, "status") != "failed" {
        return w.clone();
    }
    let (status, why) = ended(w, text(w, "reason"), forge);
    let mut out = w.clone();
    out.set("status", Value::str(status));
    out.set("reason", Value::str(&why));
    out
}

pub fn failures(w: &Value, forge: &dyn Forge) -> f64 {
    let n = w.get("failures").and_then(Value::as_f64).unwrap_or(0.0);
    let failed_with_verdict = match text(w, "status") {
        "queued" => text(w, "prior_status"),
        st => st,
    } == "failed"
        && ended(w, "", forge).0 != "failed";
    // ponytail: only the last attempt is judged again; an earlier attempt that ended unmet still counts.
    match failed_with_verdict {
        true => (n - 1.0).max(0.0),
        false => n,
    }
}

pub const DIED: &str = "the worker process ended without writing its result";
pub const LOST: &str = "the worker process ended without writing its result; back in the queue";
const FINISHED: [&str; 8] = [
    "done",
    "cancelled",
    "failed",
    "unmet",
    "verified",
    "stalled",
    "interrupted",
    "stopped",
];

pub fn finished(w: &Value) -> bool {
    !text(w, "task_id").is_empty() && FINISHED.contains(&text(w, "status"))
}

fn same_attempt(e: &Value, w: &Value) -> bool {
    ["task_id", "dispatch", "attempt"].iter().all(|k| {
        let (a, b) = (
            e.get(k).unwrap_or(&Value::Null),
            w.get(k).unwrap_or(&Value::Null),
        );
        a.py_eq(b)
    })
}

pub fn label_of(w: &Value, events: &[Value]) -> Option<String> {
    events
        .iter()
        .rfind(|e| text(e, "type") == "outcome_label" && same_attempt(e, w))
        .map(|e| text(e, "label").to_string())
}

fn section<'a>(state: &'a str, head: &str) -> &'a str {
    let mut lines = state.lines().skip_while(|l| l.trim() != head).skip(1);
    lines.find(|l| !l.trim().is_empty()).unwrap_or("").trim()
}

pub fn outcome_label(
    w: &Value,
    forge: &dyn Forge,
    events: &[Value],
    ops: &dyn crate::cmds::Ops,
    reaped: bool,
) -> (&'static str, String) {
    let task = text(w, "task_id");
    let (status, reason) = (text(w, "status"), text(w, "reason"));
    if shipped(task, forge) {
        return (
            "done",
            format!("runs/{task}/SHIPPED.json names a merge request"),
        );
    }
    if reason.starts_with("bin/ship-run exit") && reason.contains("refused:") {
        return ("format_refused", reason.chars().take(200).collect());
    }
    let since = crate::journal::iso_epoch(match text(w, "started") {
        "" => text(w, "reserved"),
        s => s,
    });
    let mine: Vec<&Value> = events
        .iter()
        .filter(|e| crate::journal::iso_epoch(text(e, "ts")) >= since)
        .collect();
    if mine
        .iter()
        .any(|e| text(e, "type") == "outcome" && text(e, "outcome") == "block")
    {
        return ("blocked", "the attempt ended with squad end block".into());
    }
    if mine
        .iter()
        .any(|e| text(e, "schema") == "decision@1" && text(e, "actor").starts_with("worker-"))
    {
        return (
            "blocked",
            "the worker asked the owner for a decision".into(),
        );
    }
    let overall = forge
        .run_file(task, "verdict.json")
        .get("overall")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if reaped || reason == DIED {
        return ("interrupted", format!("the reaper ended it: {DIED}"));
    }
    if reason.starts_with("lease lost") || mine.iter().any(|e| text(e, "type") == "lease_lost") {
        return ("interrupted", "its lease expired".into());
    }
    if matches!(status, "interrupted" | "stalled" | "stopped") {
        return ("interrupted", format!("status {status}"));
    }
    if overall_lets_it_ship(&overall) {
        return ("interrupted", format!("verdict {overall} and no ship ran"));
    }
    let state = forge.run_text(task, "STATE.md");
    let worktree = section(&state, "## worktree");
    let diff = (!worktree.is_empty())
        .then(|| ops.changed(worktree))
        .flatten()
        .unwrap_or_else(|| !forge.run_text(task, "diff.patch").trim().is_empty());
    let verdict = match overall.as_str() {
        "" => "missing".to_string(),
        o => o.to_string(),
    };
    if diff {
        return (
            "progressed_failed",
            format!("a diff, and the verdict is {verdict}"),
        );
    }
    let planned = state
        .lines()
        .any(|l| l.starts_with("## ") && l.trim() != "## worktree");
    let session = text(w, "session");
    let transcript = !session.is_empty() && ops.transcript(session);
    match (planned, transcript) {
        (true, true) => (
            "plan_only",
            "no diff; STATE.md past the claim and a transcript".into(),
        ),
        (true, false) => ("plan_only", "no diff; STATE.md past the claim".into()),
        (false, true) => ("plan_only", "no diff; a transcript".into()),
        (false, false) => (
            "did_nothing",
            format!("no diff, verdict {verdict}, no transcript"),
        ),
    }
}

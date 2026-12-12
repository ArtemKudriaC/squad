use crate::STATE_DIR;
use squad_core::config::Config;
use squad_core::json::{dumps, parse, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

pub const PHASES: [&str; 8] = [
    "setup",
    "agent_initial",
    "checks_initial",
    "agent_retries",
    "checks_retries",
    "diff_gates",
    "ai_review",
    "publish",
];
pub const AGENT_INITIAL: usize = 1;
pub const AGENT_RETRIES: usize = 3;
pub const DIFF_GATES: usize = 5;
pub const AI_REVIEW: usize = 6;
pub const PUBLISH: usize = 7;
const GATES: [&str; 2] = ["gate:diff", "gate:redgreen"];

pub struct Finally<F: FnMut()>(pub F);

impl<F: FnMut()> Drop for Finally<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

pub struct Tel {
    start: Instant,
    phase: [u64; 8],
    setup_done: bool,
    attempt: u32,
    pub repo: String,
    checks: Vec<Value>,
    calls: Vec<Value>,
    pub risk_score: i64,
    pub review_triggered: bool,
    pub review_issues: i64,
    pub gate_failures: Vec<String>,
    unmet: Vec<String>,
}

fn ms(since: Instant) -> u64 {
    since.elapsed().as_millis() as u64
}

fn n(v: u64) -> Value {
    Value::Num(v.to_string())
}

impl Default for Tel {
    fn default() -> Self {
        Tel {
            start: Instant::now(),
            phase: [0; 8],
            setup_done: false,
            attempt: 0,
            repo: String::new(),
            checks: Vec::new(),
            calls: Vec::new(),
            risk_score: 0,
            review_triggered: false,
            review_issues: 0,
            gate_failures: Vec::new(),
            unmet: Vec::new(),
        }
    }
}

impl Tel {
    pub fn add(&mut self, phase: usize, since: Instant) {
        self.phase[phase] += ms(since);
    }

    pub fn setup_end(&mut self) {
        if !self.setup_done {
            self.setup_done = true;
            self.phase[0] = ms(self.start);
        }
    }

    pub fn checks_done(&mut self, since: Instant) {
        self.add(if self.attempt == 0 { 2 } else { 4 }, since);
    }

    pub fn check(&mut self, name: &str, since: Instant, exit: i32) {
        self.checks.push(Value::Obj(vec![
            ("attempt".into(), n(self.attempt.into())),
            ("name".into(), Value::str(name)),
            ("ms".into(), n(ms(since))),
            ("exit".into(), Value::int(exit.into())),
        ]));
    }

    pub fn call(&mut self, stage: &str, since: Instant, log: &str) {
        self.calls.push(call_value(stage, ms(since), log));
    }

    pub fn agent_initial(&mut self, since: Instant, log: &str) {
        self.add(AGENT_INITIAL, since);
        self.call("initial", since, log);
    }

    pub fn agent_retry(&mut self, since: Instant, log: &str) {
        self.attempt += 1;
        self.add(AGENT_RETRIES, since);
        self.call(&format!("retry_{}", self.attempt), since, log);
    }

    pub fn judged(&mut self, verdict: &Value) {
        self.unmet = names(verdict, |s| s == "UNMET");
    }

    pub fn scored(&mut self, verdict: &Value, level: &str) {
        let open = names(verdict, |s| s != "MET").len() as i64;
        self.risk_score = open + i64::from(level == "medium");
    }

    pub fn line(&self, run_id: &str, p: &str, key: &str, status: &str, stamp: &str) -> String {
        let mut phases = self.phase;
        if !self.setup_done {
            phases[0] = ms(self.start);
        }
        let outcome = match (status, &self.unmet) {
            ("waits_owner", _) => "pr_opened",
            ("unmet", u) if u.iter().any(|x| !GATES.contains(&x.as_str())) => "failed_checks",
            ("unmet", u) if !u.is_empty() => "failed_diff_gates",
            ("unmet", _) => "failed_checks",
            _ => "error",
        };
        let repo = match self.repo.is_empty() {
            true => p,
            false => &self.repo,
        };
        let strs = |v: &[String]| Value::Arr(v.iter().map(|s| Value::str(s)).collect());
        dumps(
            &Value::Obj(vec![
                ("schema_version".into(), Value::int(1)),
                ("run_id".into(), Value::str(run_id)),
                ("timestamp".into(), Value::str(stamp)),
                ("repo".into(), Value::str(repo)),
                ("card_id".into(), Value::str(key)),
                ("outcome".into(), Value::str(outcome)),
                ("total_wall_ms".into(), n(ms(self.start))),
                (
                    "phases_ms".into(),
                    Value::Obj(
                        PHASES
                            .iter()
                            .zip(phases)
                            .map(|(k, v)| (k.to_string(), n(v)))
                            .collect(),
                    ),
                ),
                (
                    "checks_breakdown_ms".into(),
                    Value::Arr(self.checks.clone()),
                ),
                ("llm_calls".into(), Value::Arr(self.calls.clone())),
                ("retries".into(), n(self.attempt.into())),
                ("risk_score".into(), Value::int(self.risk_score)),
                (
                    "review_triggered".into(),
                    Value::Bool(self.review_triggered),
                ),
                ("review_issues_count".into(), Value::int(self.review_issues)),
                ("diff_gate_failures".into(), strs(&self.gate_failures)),
            ]),
            None,
        )
    }
}

fn names(verdict: &Value, pick: impl Fn(&str) -> bool) -> Vec<String> {
    let Some(Value::Arr(cs)) = verdict.get("criteria") else {
        return Vec::new();
    };
    let g = |c: &Value, k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    cs.iter()
        .filter(|c| pick(&g(c, "status")))
        .map(|c| g(c, "name"))
        .collect()
}

fn cli_json(log: &str) -> Option<Value> {
    let known = |v: &Value| {
        matches!(v, Value::Obj(_))
            && ["usage", "duration_ms", "result"]
                .iter()
                .any(|k| v.get(k).is_some())
    };
    match parse(log.trim()) {
        Ok(Value::Arr(all)) => all.into_iter().rev().find(known),
        Ok(v) if known(&v) => Some(v),
        _ => log
            .lines()
            .rev()
            .filter_map(|l| parse(l.trim()).ok())
            .find(known),
    }
}

pub fn call_value(stage: &str, local_ms: u64, log: &str) -> Value {
    let cli = cli_json(log);
    let num = |v: Option<&Value>| v.filter(|v| matches!(v, Value::Num(_))).cloned();
    let top = |k: &str| num(cli.as_ref().and_then(|v| v.get(k)));
    let used = |k: &str| num(cli.as_ref().and_then(|v| v.get("usage")?.get(k)));
    let duration = top("duration_ms").unwrap_or_else(|| n(local_ms));
    let api = top("duration_api_ms");
    let tools = match (duration.as_f64(), api.as_ref().and_then(Value::as_f64)) {
        (Some(d), Some(a)) => n((d - a).max(0.0) as u64),
        _ => Value::Null,
    };
    let or_null = |v: Option<Value>| v.unwrap_or(Value::Null);
    Value::Obj(vec![
        ("stage".into(), Value::str(stage)),
        ("duration_ms".into(), duration),
        ("duration_api_ms".into(), or_null(api)),
        ("local_tools_ms".into(), tools),
        ("num_turns".into(), or_null(top("num_turns"))),
        ("input_tokens".into(), or_null(used("input_tokens"))),
        (
            "cache_read_tokens".into(),
            or_null(used("cache_read_input_tokens")),
        ),
        (
            "cache_create_tokens".into(),
            or_null(used("cache_creation_input_tokens")),
        ),
        ("output_tokens".into(), or_null(used("output_tokens"))),
        ("total_cost_usd".into(), or_null(top("total_cost_usd"))),
        ("parse_error".into(), Value::Bool(cli.is_none())),
    ])
}

pub fn path(root: &Path, p: &str, cfg: &Config) -> PathBuf {
    match cfg.telemetry_file.as_str() {
        "" => root.join(STATE_DIR).join(p).join("telemetry/runs.jsonl"),
        f => root.join(f),
    }
}

pub fn append(file: &Path, line: &str) {
    if let Some(dir) = file.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(file) {
        let _ = f.write_all(format!("{line}\n").as_bytes());
    }
}

fn pct(v: &[u64], p: usize) -> Option<u64> {
    let mut v = v.to_vec();
    v.sort_unstable();
    let at = (p * v.len()).div_ceil(100).max(1) - 1;
    v.get(at).copied()
}

fn show(v: Option<u64>) -> String {
    v.map_or("-".into(), |v| v.to_string())
}

fn int(v: Option<&Value>) -> Option<u64> {
    match v {
        Some(v @ Value::Num(_)) => v.as_f64().map(|f| f.max(0.0) as u64),
        _ => None,
    }
}

fn rows(v: Option<&Value>) -> Vec<&Value> {
    match v {
        Some(Value::Arr(a)) => a.iter().collect(),
        _ => Vec::new(),
    }
}

pub fn report(text: &str, last: Option<usize>) -> String {
    let all: Vec<Value> = text
        .lines()
        .filter_map(|l| parse(l.trim()).ok())
        .filter(|v| v.get("outcome").and_then(Value::as_str).is_some())
        .collect();
    let skipped = text.lines().filter(|l| !l.trim().is_empty()).count() - all.len();
    let from = last.map_or(0, |n| all.len().saturating_sub(n));
    let runs = &all[from..];
    if runs.is_empty() {
        return format!("no telemetry records ({skipped} unreadable lines skipped)");
    }
    let mut out = format!("{} runs", runs.len());
    if skipped > 0 {
        out += &format!(" ({skipped} unreadable lines skipped)");
    }
    let mut by: Vec<(String, usize)> = Vec::new();
    for r in runs {
        let o = r.get("outcome").and_then(Value::as_str).unwrap_or("");
        match by.iter_mut().find(|(k, _)| k == o) {
            Some(e) => e.1 += 1,
            None => by.push((o.to_string(), 1)),
        }
    }
    let by: Vec<String> = by.iter().map(|(k, c)| format!("{k} {c}")).collect();
    let totals: Vec<u64> = runs
        .iter()
        .filter_map(|r| int(r.get("total_wall_ms")))
        .collect();
    out += &format!(
        "\noutcomes: {}\ntotal_wall_ms: median {}, p90 {}\n",
        by.join(", "),
        show(pct(&totals, 50)),
        show(pct(&totals, 90))
    );
    let all_time: u64 = totals.iter().sum();
    let mut table: Vec<(u64, String)> = PHASES
        .iter()
        .map(|k| {
            let v: Vec<u64> = runs
                .iter()
                .filter_map(|r| int(r.get("phases_ms")?.get(k)))
                .collect();
            let share = v.iter().sum::<u64>() as f64 * 100.0 / all_time.max(1) as f64;
            let line = format!(
                "  {k:<15} median {:>8}  p90 {:>8}  share {share:>5.1}%",
                show(pct(&v, 50)),
                show(pct(&v, 90))
            );
            (v.iter().sum(), line)
        })
        .collect();
    table.sort_by_key(|(sum, _)| std::cmp::Reverse(*sum));
    out += "phases, largest share first:\n";
    for (_, line) in table {
        out += &format!("{line}\n");
    }
    let mut checks: Vec<(String, Vec<u64>)> = Vec::new();
    let mut calls: Vec<(String, Vec<&Value>)> = Vec::new();
    for r in runs {
        for c in rows(r.get("checks_breakdown_ms")) {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("?");
            let Some(t) = int(c.get("ms")) else { continue };
            match checks.iter_mut().find(|(k, _)| k == name) {
                Some(e) => e.1.push(t),
                None => checks.push((name.to_string(), vec![t])),
            }
        }
        for c in rows(r.get("llm_calls")) {
            let stage = c.get("stage").and_then(Value::as_str).unwrap_or("?");
            match calls.iter_mut().find(|(k, _)| k == stage) {
                Some(e) => e.1.push(c),
                None => calls.push((stage.to_string(), vec![c])),
            }
        }
    }
    checks.sort_by_key(|(_, v)| std::cmp::Reverse(pct(v, 50)));
    out += "slowest checks, median ms:\n";
    for (name, v) in checks.iter().take(10) {
        out += &format!(
            "  {name:<20} median {:>8}  runs {}\n",
            show(pct(v, 50)),
            v.len()
        );
    }
    calls.sort_by_key(|(k, _)| {
        ["initial", "retry_1", "retry_2", "review"]
            .iter()
            .position(|s| s == k)
    });
    out += "llm calls by stage, medians:\n";
    for (stage, cs) in &calls {
        let med = |k: &str| {
            let v: Vec<u64> = cs.iter().filter_map(|c| int(c.get(k))).collect();
            show(pct(&v, 50))
        };
        out += &format!(
            "  {stage:<8} n {:<3} duration_ms {} api_ms {} tools_ms {} turns {} in {} cache_read {} cache_create {} out {}\n",
            cs.len(),
            med("duration_ms"),
            med("duration_api_ms"),
            med("local_tools_ms"),
            med("num_turns"),
            med("input_tokens"),
            med("cache_read_tokens"),
            med("cache_create_tokens"),
            med("output_tokens"),
        );
    }
    out.trim_end().to_string()
}

pub fn report_file(file: &Path, last: Option<usize>) -> Result<String, String> {
    let text = fs::read(file)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .map_err(|e| {
            format!(
                "squad: no telemetry at {}: {e}; set spec.telemetry.enabled: true in squad.yaml",
                file.display()
            )
        })?;
    Ok(report(&text, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(v: &Value, k: &str) -> String {
        dumps(v.get(k).unwrap(), None)
    }

    #[test]
    fn the_guard_runs_when_the_scope_panics() {
        let ran = std::cell::Cell::new(0);
        let out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _g = Finally(|| ran.set(ran.get() + 1));
            panic!("inside the run");
        }));
        assert!(out.is_err());
        assert_eq!(ran.get(), 1);
    }

    #[test]
    fn a_full_cli_answer_gives_every_metric() {
        let log = r#"{"type":"result","duration_ms":9000,"duration_api_ms":6500,"num_turns":4,"total_cost_usd":0.5,"usage":{"input_tokens":10,"cache_read_input_tokens":20,"cache_creation_input_tokens":30,"output_tokens":40},"result":"x"}"#;
        let v = call_value("initial", 5, log);
        let got: Vec<String> = [
            "duration_ms",
            "duration_api_ms",
            "local_tools_ms",
            "num_turns",
            "input_tokens",
            "cache_read_tokens",
            "cache_create_tokens",
            "output_tokens",
            "total_cost_usd",
            "parse_error",
        ]
        .iter()
        .map(|k| field(&v, k))
        .collect();
        assert_eq!(
            got,
            ["9000", "6500", "2500", "4", "10", "20", "30", "40", "0.5", "false"]
        );
    }

    #[test]
    fn without_duration_api_ms_the_tool_time_is_null() {
        let v = call_value(
            "retry_1",
            5,
            r#"{"duration_ms":100,"usage":{"output_tokens":1}}"#,
        );
        assert_eq!(field(&v, "duration_ms"), "100");
        assert_eq!(field(&v, "duration_api_ms"), "null");
        assert_eq!(field(&v, "local_tools_ms"), "null");
        assert_eq!(field(&v, "total_cost_usd"), "null");
        assert_eq!(field(&v, "parse_error"), "false");
    }

    #[test]
    fn api_time_above_the_total_gives_zero_tool_time() {
        let v = call_value("initial", 5, r#"{"duration_ms":100,"duration_api_ms":150}"#);
        assert_eq!(field(&v, "local_tools_ms"), "0");
    }

    #[test]
    fn invalid_json_falls_back_to_the_local_timer_and_flags_it() {
        let v = call_value("review", 321, "just words");
        assert_eq!(field(&v, "duration_ms"), "321");
        assert_eq!(field(&v, "num_turns"), "null");
        assert_eq!(field(&v, "parse_error"), "true");
    }

    #[test]
    fn json_on_the_last_line_after_stderr_noise_still_parses() {
        let v = call_value("initial", 5, "warning\n{\"duration_ms\":7}\n");
        assert_eq!(field(&v, "duration_ms"), "7");
        assert_eq!(field(&v, "parse_error"), "false");
    }

    #[test]
    fn the_report_skips_a_malformed_line_and_sorts_phases_by_share() {
        let rec = |outcome: &str, total: u64, agent: u64, unit: u64| {
            format!(
                r#"{{"schema_version":1,"outcome":"{outcome}","total_wall_ms":{total},"phases_ms":{{"setup":1,"agent_initial":{agent},"checks_initial":{unit},"agent_retries":0,"checks_retries":0,"diff_gates":0,"ai_review":0,"publish":2}},"checks_breakdown_ms":[{{"attempt":0,"name":"unit","ms":{unit},"exit":0}}],"llm_calls":[{{"stage":"initial","duration_ms":{agent},"duration_api_ms":{agent},"local_tools_ms":0,"num_turns":3,"input_tokens":5,"cache_read_tokens":6,"cache_create_tokens":7,"output_tokens":8}}]}}"#
            )
        };
        let text = format!(
            "{}\nnot json at all\n{}\n{{\"a\":1}}\n{}\n",
            rec("pr_opened", 1000, 700, 200),
            rec("failed_checks", 2000, 1500, 400),
            rec("pr_opened", 3000, 2000, 900)
        );
        let out = report(&text, None);
        assert!(
            out.starts_with("3 runs (2 unreadable lines skipped)"),
            "{out}"
        );
        assert!(
            out.contains("outcomes: pr_opened 2, failed_checks 1"),
            "{out}"
        );
        assert!(
            out.contains("total_wall_ms: median 2000, p90 3000"),
            "{out}"
        );
        let at = |s: &str| out.find(s).unwrap_or_else(|| panic!("{s}\n{out}"));
        assert!(at("agent_initial ") < at("checks_initial"), "{out}");
        assert!(at("checks_initial") < at("publish"), "{out}");
        assert!(
            out.contains("unit                 median      400  runs 3"),
            "{out}"
        );
        assert!(out.contains("initial  n 3   duration_ms 1500"), "{out}");
        let one = report(&text, Some(1));
        assert!(one.starts_with("1 runs"), "{one}");
    }
}

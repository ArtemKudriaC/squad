use squad_core::json::{parse, py_float, Value};
use squad_core::ports::{AgentEvent, AgentExit, AgentRunner, AgentSpec, Usage, Workspace};
use squad_core::{epoch, iso};
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const LIMIT_EXIT: u8 = 75;
const TAIL_BYTES: usize = 2000;
const MAX_HOLD: f64 = 14.0 * 86400.0;
const MAX_BACKOFF: f64 = 6.0 * 3600.0;
const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

pub struct ClaudeCode {
    pub permission_mode: String,
    pub settings: String,
    pub timeout_minutes: f64,
    pub drop_env: Vec<String>,
    pub env: Vec<(String, String)>,
    pub notes: Vec<String>,
    pub effort: Option<String>,
    pub log: PathBuf,
    pub jail: Vec<String>,
    pub readonly: Option<Readonly>,
}

pub struct Readonly {
    pub tools: String,
    pub system_prompt: String,
    pub schema: String,
}

pub fn state_paths(home: &std::path::Path, drop_env: &[String]) -> Vec<PathBuf> {
    let kept = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|_| !drop_env.iter().any(|k| k == "CLAUDE_CONFIG_DIR"));
    let dir = kept.map_or_else(|| home.join(".claude"), PathBuf::from);
    vec![dir, home.join(".claude.json")]
}

pub const REMOVED: &str = "[secret removed]";

pub fn forms(value: &str) -> Vec<String> {
    let mut base = vec![value.to_string()];
    base.extend(
        value
            .lines()
            .map(|l| l.trim_end_matches('\r').to_string())
            .filter(|l| l.chars().count() >= 8),
    );
    let escaped: Vec<String> = base
        .iter()
        .map(|b| {
            let q = squad_core::json::dumps(&Value::str(b), None);
            q[1..q.len() - 1].to_string()
        })
        .collect();
    let mut all: Vec<String> = base.into_iter().chain(escaped).collect();
    all.sort();
    all.dedup();
    all.sort_by_key(|f| std::cmp::Reverse(f.len()));
    all
}

pub fn scrubbed(text: &str, values: &[(String, String)]) -> String {
    let mut all: Vec<String> = values.iter().flat_map(|(_, v)| forms(v)).collect();
    all.sort_by_key(|f| std::cmp::Reverse(f.len()));
    all.iter()
        .fold(text.to_string(), |t, f| t.replace(f.as_str(), REMOVED))
}

impl ClaudeCode {
    fn scrub(&self) {
        if self.env.is_empty() {
            return;
        }
        let Ok(bytes) = std::fs::read(&self.log) else {
            return;
        };
        let text = scrubbed(&String::from_utf8_lossy(&bytes), &self.env);
        let _ = std::fs::write(&self.log, text);
    }
}

impl AgentRunner for ClaudeCode {
    fn run(
        &mut self,
        spec: &AgentSpec,
        ws: &Workspace,
        resume: Option<&str>,
        events: &mut dyn FnMut(AgentEvent),
    ) -> Result<AgentExit, String> {
        let session = resume.map_or_else(new_session, String::from);
        let mut cmd = match self.jail.split_first() {
            Some((jail, args)) => {
                let mut c = Command::new(jail);
                c.args(args).arg("claude");
                c
            }
            None => Command::new("claude"),
        };
        cmd.arg("-p");
        match &self.readonly {
            Some(r) => {
                cmd.args(["--no-session-persistence", "--tools", &r.tools]);
                cmd.args(["--system-prompt", &r.system_prompt]);
                cmd.args(["--json-schema", &r.schema]);
                cmd.args([
                    "--strict-mcp-config",
                    "--disable-slash-commands",
                    "--setting-sources",
                    "project",
                ]);
            }
            None => {
                cmd.arg(&spec.prompt).args([
                    if resume.is_some() {
                        "--resume"
                    } else {
                        "--session-id"
                    },
                    &session,
                ]);
            }
        }
        cmd.args(["--permission-mode", &self.permission_mode])
            .args(["--output-format", "json"]);
        if !self.settings.is_empty() {
            cmd.args(["--settings", &self.settings]);
        }
        for (flag, v) in [("--model", &spec.model), ("--effort", &self.effort)] {
            if let Some(v) = v.as_deref().filter(|v| !v.is_empty()) {
                cmd.args([flag, v]);
            }
        }
        for k in &self.drop_env {
            cmd.env_remove(k);
        }
        let mut out =
            File::create(&self.log).map_err(|e| format!("{}: {e}", self.log.display()))?;
        for note in &self.notes {
            let _ = writeln!(out, "{note}");
        }
        let err = out.try_clone().map_err(|e| e.to_string())?;
        cmd.envs(ws.env.iter().map(|(k, v)| (k, v)))
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(&ws.id)
            .stdin(match self.readonly {
                Some(_) => Stdio::piped(),
                None => Stdio::null(),
            })
            .stdout(out)
            .stderr(err)
            .process_group(0);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("claude did not start: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let input = spec.prompt.clone();
            std::thread::spawn(move || {
                let _ = std::io::Write::write_all(&mut stdin, input.as_bytes());
            });
        }
        events(AgentEvent::Started {
            session: session.clone(),
        });
        let group = |child: &std::process::Child| {
            if let Ok(pid) = i32::try_from(child.id()) {
                unsafe { crate::kill(-pid, 9) };
            }
        };
        let deadline = Duration::try_from_secs_f64(self.timeout_minutes * 60.0)
            .ok()
            .and_then(|d| Instant::now().checked_add(d));
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    group(&child);
                    break st;
                }
                Ok(None) if deadline.is_none_or(|d| Instant::now() < d) => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                stopped => {
                    group(&child);
                    let _ = child.kill();
                    let _ = child.wait();
                    self.scrub();
                    return Err(match stopped {
                        Err(e) => format!("claude: {e}"),
                        _ => format!(
                            "claude ran past its {}-minute limit (spec.agent.timeoutMinutes) and was stopped",
                            self.timeout_minutes
                        ),
                    });
                }
            }
        };
        self.scrub();
        let mut text = String::new();
        let _ = File::open(&self.log).and_then(|mut f| f.read_to_string(&mut text));
        if let Some(u) = usage(&text) {
            events(AgentEvent::Cost(u));
        }
        events(AgentEvent::Text(text));
        Ok(AgentExit {
            session,
            exit: status.code().unwrap_or(-1),
        })
    }
}

fn usage(text: &str) -> Option<Usage> {
    let u = text
        .lines()
        .rev()
        .filter_map(|l| parse(l.trim()).ok())
        .find_map(|v| v.get("usage").cloned())?;
    let n = |k: &str| u.get(k).and_then(Value::as_f64).unwrap_or(0.0) as u64;
    Some(Usage {
        tokens_in: n("input_tokens"),
        tokens_out: n("output_tokens"),
        cache_read: n("cache_read_input_tokens"),
        cache_write: n("cache_creation_input_tokens"),
    })
}

pub fn new_session() -> String {
    let mut b = [0u8; 16];
    let _ = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    )
}

fn tail(text: &str) -> &str {
    let mut at = text.len().saturating_sub(TAIL_BYTES);
    while !text.is_char_boundary(at) {
        at += 1;
    }
    &text[at..]
}

pub fn limit_hit(text: &str) -> bool {
    let t = tail(text);
    t.match_indices("hit your ").any(|(i, m)| {
        let rest = &t[i + m.len()..];
        let word = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        word > 0 && rest[word..].starts_with(" limit")
    })
}

pub fn zone_offset(zone: &str) -> i64 {
    let ok = !zone.is_empty()
        && zone
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_+-".contains(&b));
    let out = ok
        .then(|| {
            Command::new("date")
                .arg("+%z")
                .env("TZ", zone)
                .stdin(Stdio::null())
                .output()
                .ok()
        })
        .flatten()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let b = out.as_bytes();
    if b.len() != 5 || !b[1..].iter().all(u8::is_ascii_digit) {
        return 0;
    }
    let n = |r: std::ops::Range<usize>| out[r].parse::<i64>().unwrap_or(0);
    let secs = n(1..3) * 3600 + n(3..5) * 60;
    if b[0] == b'-' {
        -secs
    } else {
        secs
    }
}

struct Reset {
    month_day: Option<(usize, i64)>,
    hour: i64,
    minute: i64,
    zone: String,
}

fn digits(s: &str, max: usize) -> (Option<i64>, &str) {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    match n {
        1.. if n <= max => (s[..n].parse().ok(), &s[n..]),
        _ => (None, s),
    }
}

fn clock(s: &str) -> Option<(i64, i64, String)> {
    let (hour, mut s) = digits(s, 2);
    let hour = hour?;
    let mut minute = 0;
    if let Some(r) = s.strip_prefix(':') {
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        if n == 2 {
            minute = r[..2].parse().ok()?;
            s = &r[2..];
        }
    }
    let t = s.trim_start();
    let low = t.to_ascii_lowercase();
    let mut hour = hour;
    let t = match (low.starts_with("am"), low.starts_with("pm")) {
        (true, _) => {
            hour = if hour == 12 { 0 } else { hour };
            &t[2..]
        }
        (_, true) => {
            hour = if hour == 12 { 12 } else { hour + 12 };
            &t[2..]
        }
        _ => s,
    };
    let zone = t
        .trim_start()
        .strip_prefix('(')
        .and_then(|r| r.split_once(')'))
        .map(|(z, _)| z.trim().to_string())
        .unwrap_or_default();
    Some((hour, minute, zone))
}

fn reset(s: &str) -> Option<Reset> {
    let s = s.strip_prefix(char::is_whitespace)?.trim_start();
    let word = s
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(s.len());
    let month = MONTHS
        .iter()
        .position(|m| (3..=9).contains(&word) && s[..word].to_ascii_lowercase().starts_with(m));
    let dated = month.and_then(|m| {
        let r = s[word..].strip_prefix(char::is_whitespace)?.trim_start();
        let (day, r) = digits(r, 2);
        let r = r.strip_prefix(',').unwrap_or(r);
        let r = r.trim_start();
        let r = r.strip_prefix("at").unwrap_or(r);
        let (hour, minute, zone) = clock(r.trim_start())?;
        Some(Reset {
            month_day: Some((m + 1, day?)),
            hour,
            minute,
            zone,
        })
    });
    dated.or_else(|| {
        let (hour, minute, zone) = clock(s)?;
        Some(Reset {
            month_day: None,
            hour,
            minute,
            zone,
        })
    })
}

fn month_days(year: i64, month: usize) -> i64 {
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][month - 1]
}

fn target(r: &Reset, now: f64, offset: i64) -> Option<f64> {
    if !(0..=23).contains(&r.hour) || !(0..=59).contains(&r.minute) {
        return None;
    }
    let off = offset as f64;
    let local = now + off;
    let at = |y: i64, m: usize, d: i64| {
        epoch(&format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:00Z",
            r.hour, r.minute
        ))
        .map(|t| t - off)
    };
    let today = iso(local);
    let n = |r: std::ops::Range<usize>| today[r].parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)? as usize, n(8..10)?);
    match r.month_day {
        Some((mon, day)) => [y, y + 1]
            .into_iter()
            .filter(|yr| (1..=month_days(*yr, mon)).contains(&day))
            .filter_map(|yr| at(yr, mon, day))
            .find(|t| *t > now - 86400.0),
        None => at(y, m, d).map(|t| if t <= now { t + 86400.0 } else { t }),
    }
}

pub fn limit_until(
    text: &str,
    now: f64,
    attempt: u32,
    hold: f64,
    offset: &dyn Fn(&str) -> i64,
) -> f64 {
    let t = tail(text);
    let low = t.to_ascii_lowercase();
    let parsed = low
        .match_indices("resets")
        .find_map(|(i, m)| reset(&t[i + m.len()..]));
    if let Some(r) = parsed {
        let zone = if r.zone.is_empty() { "UTC" } else { &r.zone };
        if let Some(at) = target(&r, now, offset(zone)) {
            let delta = at - now + 60.0;
            if (hold..=MAX_HOLD).contains(&delta) {
                return (now + delta).ceil();
            }
        }
    }
    let steps = attempt.saturating_sub(1).min(5);
    (now + MAX_BACKOFF.min(hold * f64::from(1u32 << steps))).ceil()
}

pub fn tree_state(dir: &std::path::Path) -> Option<Vec<u8>> {
    let git = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::null())
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| o.stdout)
    };
    let mut state = git(&["status", "--porcelain", "-uall"])?;
    state.extend(git(&["diff", "HEAD", "--binary"])?);
    Some(state)
}

pub fn cost_record(minutes: f64, u: &Usage) -> Value {
    Value::Obj(vec![
        (
            "minutes".into(),
            Value::Num(py_float((minutes * 10.0).round() / 10.0)),
        ),
        ("tokens_in".into(), Value::int(u.tokens_in as i64)),
        ("tokens_out".into(), Value::int(u.tokens_out as i64)),
        ("cache_read".into(), Value::int(u.cache_read as i64)),
        ("cache_write".into(), Value::int(u.cache_write as i64)),
    ])
}

use crate::config::{self, Config, ConfigError};
use crate::fence::{self, FenceError, Want};
use crate::json::{dumps, parse, Value};
use std::io;

pub trait Store {
    type Lock;
    fn lock(&self, path: &str) -> io::Result<Self::Lock>;
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()>;
    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>>;
    fn is_dir(&self, path: &str) -> bool;
    fn list(&self, dir: &str) -> io::Result<Vec<String>>;
}

pub trait Clock {
    fn now(&self) -> f64;
    fn mono(&self) -> Option<f64> {
        None
    }
    fn sleep(&self, secs: f64) {
        std::thread::sleep(std::time::Duration::from_secs_f64(secs.max(0.0)));
    }
}

pub const LEASE_SEC: f64 = 300.0;

pub fn slug(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    let ok = |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !b.is_empty() && b.len() <= max && ok(&b[0]) && b[1..].iter().all(|c| ok(c) || *c == b'-')
}

pub fn iso(t: f64) -> String {
    let secs = t.floor() as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

pub fn epoch(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() != 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[19] != b'Z' {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (hh, mm, ss) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + hh * 3600 + mm * 60 + ss) as f64)
}

pub struct Engine<S, C> {
    pub store: S,
    pub clock: C,
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn put_worker(
        &self,
        p: &str,
        key: &str,
        data: Value,
        expect: &[(&str, Want)],
    ) -> Result<Value, FenceError> {
        fence::put(
            &self.store,
            &format!("{p}/workers/{key}.json"),
            data,
            expect,
        )
    }

    pub fn lease(
        &self,
        p: &str,
        key: &str,
        payload: &str,
        lease_sec: f64,
    ) -> io::Result<Option<String>> {
        let ev = match parse(if payload.is_empty() { "{}" } else { payload }) {
            Ok(v @ Value::Obj(_)) => v,
            _ => Value::Obj(Vec::new()),
        };
        if !slug(key, 81) || !self.store.is_dir(p) {
            return Ok(None);
        }
        let (now, mut secs) = (self.clock.now(), lease_sec);
        let event = ev.get("hook_event_name").and_then(Value::as_str);
        let timeout = match ev.get("tool_input") {
            Some(t @ Value::Obj(_)) => t.get("timeout").and_then(Value::as_f64),
            _ => None,
        };
        if let (Some("PreToolUse"), Some(ms)) = (event, timeout) {
            if ms > 0.0 {
                secs += (ms / 1000.0).min(600.0);
            }
        }
        let record = Value::Obj(vec![
            ("until".into(), Value::str(&iso(now + secs))),
            ("at".into(), Value::str(&iso(now))),
        ]);
        self.store.write(
            &format!("{p}/leases/{key}.json"),
            dumps(&record, Some(1)).as_bytes(),
        )?;
        if event != Some("PostToolUse") {
            return Ok(None);
        }
        Ok(self.store.take(&format!("{p}/news/{key}.md"))?.map(|b| {
            String::from_utf8_lossy(&b)
                .replace("\r\n", "\n")
                .replace('\r', "\n")
        }))
    }

    pub fn config(&self, p: &str) -> Result<Config, ConfigError> {
        match self.store.read(&format!("{p}/squad.yaml")) {
            Ok(b) => config::parse(&String::from_utf8_lossy(&b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(ConfigError {
                line: 0,
                msg: e.to_string(),
            }),
        }
    }
}

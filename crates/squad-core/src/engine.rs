use crate::config::{self, Config, ConfigError, Machine, Pipeline};
use crate::fence::{self, FenceError, Want};
use crate::json::{dumps, parse, py_float, Value};
use crate::queue::{whole, MACHINE_CAP, PROJECT_CAP};
use std::io;

pub trait Store {
    type Lock;
    fn lock(&self, path: &str) -> io::Result<Self::Lock>;
    fn read(&self, path: &str) -> io::Result<Vec<u8>>;
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()>;
    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>>;
    fn is_dir(&self, path: &str) -> bool;
    fn list(&self, dir: &str) -> io::Result<Vec<String>>;
    fn append(&self, path: &str, add: &mut dyn FnMut(&[u8]) -> Vec<u8>) -> io::Result<()> {
        let mut have = match self.read(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            r => r?,
        };
        let more = add(&have);
        have.extend(more);
        self.write(path, &have)
    }
}

pub trait Clock {
    fn now(&self) -> f64;
    fn mono(&self) -> Option<f64> {
        None
    }
    fn sleep(&self, secs: f64) {
        std::thread::sleep(std::time::Duration::from_secs_f64(secs.max(0.0)));
    }
    fn stamp(&self, t: f64) -> String {
        iso(t).replace(['-', ':', 'Z'], "")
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
        self.project(p).map(|(c, _, _)| c)
    }

    pub fn project(&self, p: &str) -> Result<Project, ConfigError> {
        let file = format!("{p}/squad.yaml");
        match self.store.read(&file) {
            Ok(b) => {
                let text = String::from_utf8_lossy(&b);
                let (cfg, pl) = config::parse_with_pipeline(&text)?;
                Ok((cfg, config::lines(&text)?, pl))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Project::default()),
            Err(e) => Err(ConfigError {
                file,
                line: 0,
                msg: e.to_string(),
            }),
        }
    }

    pub fn settings(
        &self,
        p: &str,
        (cfg, lines, pl): &Project,
        m: &Machine,
        load_env: Option<f64>,
        cpus: usize,
    ) -> Vec<Setting> {
        let mut out = Vec::new();
        let mut put = |key: &str, value: Value, source: &'static str, at: String| {
            out.push(Setting {
                key: key.into(),
                value,
                source,
                at,
            })
        };
        let line = |key: &str| {
            let full = format!("spec.{key}");
            let key = if key == "name" {
                "metadata.name"
            } else {
                &full
            };
            lines.iter().find(|(k, _)| k == key).map(|(_, n)| *n)
        };
        let inherited = line("pipeline.worker").is_none() && line("worker.command").is_some();
        let mut project = |key: &str, value: Value| match line(match key {
            "pipeline.worker" if inherited => "worker.command",
            _ => key,
        }) {
            Some(n) => put(key, value, "project", format!("{p}/squad.yaml:{n}")),
            None => put(key, value, "default", String::new()),
        };
        let argv = |a: &[String]| Value::Arr(a.iter().map(|s| Value::str(s)).collect());
        project("name", Value::str(&cfg.name));
        project("lead", Value::str(&cfg.lead));
        for (risk, who) in &cfg.merge {
            project(&format!("merge.{risk}"), Value::str(who));
        }
        project("test.command", argv(&cfg.test_command));
        project("cardsDir", Value::str(&cfg.cards_dir));
        project("repos", argv(&cfg.repos));
        project("worker.command", argv(&cfg.worker_command));
        project("worker.resume", argv(&cfg.worker_resume));
        project("rust", Value::Bool(cfg.rust));
        for (name, r) in &cfg.secrets {
            project(&format!("secrets.{name}"), Value::str(r));
        }
        if line("pipeline").is_some() {
            project("pipeline.runs", Value::str(&pl.runs));
            for (key, a) in [
                ("pipeline.new_run", &pl.new_run),
                ("pipeline.worker", &pl.worker),
                ("pipeline.evidence", &pl.evidence),
                ("pipeline.verdict", &pl.verdict),
                ("pipeline.ship", &pl.ship),
                ("pipeline.forge", &pl.forge),
                ("pipeline.hooks.lease", &pl.hooks_lease),
                ("pipeline.hooks.stop", &pl.hooks_stop),
            ] {
                project(key, argv(a));
            }
        }
        let legacy = |file: &str, key: &str, (dflt, lo, hi): (i64, i64, i64)| match whole(
            fence::read(&self.store, file).get(key),
            (0, lo, hi),
        ) {
            0 => (Value::int(dflt), "default", String::new()),
            n => (Value::int(n), "state", file.to_string()),
        };
        let (v, src, at) = match line("workers.max") {
            Some(n) => (
                Value::int(cfg.workers_max.into()),
                "project",
                format!("{p}/squad.yaml:{n}"),
            ),
            None => legacy(&format!("{p}/model.json"), "workers", PROJECT_CAP),
        };
        put("workers.max", v, src, at);
        let (v, src, at) = match m.workers_max {
            Some((n, line)) => (
                Value::int(n.into()),
                "machine",
                format!("{}:{line}", m.file),
            ),
            None => legacy("config.json", "max_workers", MACHINE_CAP),
        };
        put("machine.workers.max", v, src, at);
        let (v, src, at) = match (load_env, m.load_max) {
            (Some(n), _) => (n, "env", "SQUAD_LOAD_MAX".to_string()),
            (None, Some((n, line))) => (n, "machine", format!("{}:{line}", m.file)),
            (None, None) => (2.0 * cpus as f64, "default", format!("2 x {cpus} CPUs")),
        };
        put("machine.load.max", Value::Num(py_float(v)), src, at);
        if let Some(pr) = m.projects.iter().find(|pr| pr.name == p) {
            let at = format!("{}:{}", m.file, pr.line);
            put("machine.project.path", Value::str(&pr.path), "machine", at);
        }
        out
    }
}

pub type Project = (Config, Vec<(String, usize)>, Pipeline);

#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub key: String,
    pub value: Value,
    pub source: &'static str,
    pub at: String,
}

pub fn setting(set: &[Setting], key: &str) -> f64 {
    set.iter()
        .find(|s| s.key == key)
        .and_then(|s| s.value.as_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;

    impl Clock for Fixed {
        fn now(&self) -> f64 {
            0.0
        }
    }

    #[test]
    fn stamp_defaults_to_the_utc_inbox_name_form() {
        assert_eq!(Clock::stamp(&Fixed, 1_764_806_405.0), "20251204T000005");
    }
}

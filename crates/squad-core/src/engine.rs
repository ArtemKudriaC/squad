use crate::applied;
use crate::config::{self, Config, ConfigError, Machine, Pipeline, LIMIT_ENV};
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
    pub yaml: config::Yaml,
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
        self.config_with(p, &|name| std::env::var(name).ok())
    }

    pub fn config_with(
        &self,
        p: &str,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Config, ConfigError> {
        let (mut cfg, _, _) = self.project(p)?;
        cfg.limits = cfg.limits.with_env(env)?;
        Ok(cfg)
    }

    pub fn project_initialized(&self, p: &str) -> bool {
        self.store.read(&format!("{p}/SQUAD.md")).is_ok()
            || self.store.read(&format!("{p}/squad.yaml")).is_ok()
            || self.store.read(&format!("{p}/applied/squad.yaml")).is_ok()
            || self.store.is_dir(&format!("{p}/cards"))
            || self.store.is_dir(&format!("{p}/workers"))
    }

    pub fn config_or_default(&self, p: &str) -> Config {
        let cfg = self.project(p).map(|(c, _, _)| c).unwrap_or_default();
        let limits = cfg.limits.with_valid_env(&|name| std::env::var(name).ok());
        Config { limits, ..cfg }
    }

    pub fn project(&self, p: &str) -> Result<Project, ConfigError> {
        match self.applied(p)? {
            Some((text, _)) => {
                let (cfg, pl) = config::parse_with_pipeline(self.yaml, &text)
                    .map_err(|e| e.in_file(applied::snapshot_file(p)))?;
                Ok((cfg, config::lines(self.yaml, &text)?, pl))
            }
            None => Ok(Project::default()),
        }
    }

    pub fn pipeline(&self, p: &str) -> Pipeline {
        let (cfg, lines, mut pl) = self.project(p).unwrap_or_default();
        if pl.is_builtin() {
            return pl;
        }
        let named = |k: &str| lines.iter().any(|(l, _)| l == k);
        if !named("spec.pipeline.worker") {
            pl.worker = cfg.worker_command;
        }
        if !named("spec.pipeline.forge") {
            pl.forge = Vec::new();
        }
        if !named("spec.pipeline.hooks.lease") {
            pl.hooks_lease = Vec::new();
        }
        pl
    }

    pub fn in_runs<'a>(
        &self,
        p: &str,
        forge: &'a dyn crate::queue::Forge,
    ) -> crate::queue::InRuns<'a> {
        crate::queue::InRuns {
            inner: forge,
            runs: self.pipeline(p).runs,
        }
    }

    pub fn lease_hook_env(&self, p: &str, key: &str) -> Option<(String, String)> {
        let words = self.pipeline(p).hooks_lease;
        let filled: Vec<String> = words
            .iter()
            .map(|w| w.replace("{project}", p).replace("{key}", key))
            .collect();
        (!filled.is_empty()).then(|| ("SQUAD_LEASE_HOOK".to_string(), filled.join(" ")))
    }

    pub fn settings(
        &self,
        p: &str,
        (cfg, lines, pl): &Project,
        m: &Machine,
        load_env: Option<f64>,
        env: &dyn Fn(&str) -> Option<String>,
        cpus: usize,
    ) -> Result<Vec<Setting>, ConfigError> {
        let limits = cfg.limits.with_env(env)?;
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
        let source = |key: &str| {
            line(match key {
                "pipeline.worker" if inherited => "worker.command",
                _ => key,
            })
        };
        let snapshot = applied::snapshot_file(p);
        for (key, value) in applied::values(cfg) {
            if key == "workers.max" {
                continue;
            }
            let env_name = LIMIT_ENV
                .iter()
                .find(|(name, k)| *k == key && env(name).is_some())
                .map(|(name, _)| *name);
            match (env_name, source(&key)) {
                (Some(name), _) => {
                    let n = limits.get(&key).unwrap_or(0.0);
                    put(&key, applied::number(n), "env", name.to_string());
                }
                (None, Some(n)) => put(&key, value, "applied", format!("{snapshot}:{n}")),
                (None, None) => put(&key, value, "default", String::new()),
            }
        }
        if line("pipeline").is_some() {
            for (key, value) in applied::pipeline_values(pl) {
                match source(&key) {
                    Some(n) => put(&key, value, "applied", format!("{snapshot}:{n}")),
                    None => put(&key, value, "default", String::new()),
                }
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
                "applied",
                format!("{snapshot}:{n}"),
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
            None => (Value::int(MACHINE_CAP.0), "default", String::new()),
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
        Ok(out)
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

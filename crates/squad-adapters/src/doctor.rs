use crate::services::{seconds, Ctl, Unit, Units};
use crate::{load_machine, STATE_DIR};
use squad_core::config::{ConfigError, Machine, Schedule, AT_START};
use squad_core::iso;
use squad_core::json::Value;
use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub struct Row {
    pub name: String,
    pub when: String,
    pub ok: bool,
    pub what: String,
    pub fix: Option<String>,
}

impl Row {
    fn fail(name: String, what: String, fix: Option<&str>) -> Row {
        Row {
            name,
            when: String::new(),
            ok: false,
            what,
            fix: fix.map(String::from),
        }
    }

    fn bad_file(e: ConfigError) -> Row {
        Row::fail(format!("{}:{}", e.file, e.line), e.msg, None)
    }

    pub fn line(&self) -> String {
        let status = if self.ok { "ok" } else { "FAIL" };
        let when = match self.when.is_empty() {
            true => String::new(),
            false => format!(" {}", self.when),
        };
        let fix = self
            .fix
            .as_ref()
            .map_or_else(String::new, |f| format!("; {f}"));
        format!("{status} {}{when}: {}{fix}", self.name, self.what)
    }

    pub fn json(&self) -> Value {
        let s = |k: &str, v: &str| (k.to_string(), Value::str(v));
        Value::Obj(vec![
            s("name", &self.name),
            s("when", &self.when),
            s("status", if self.ok { "ok" } else { "fail" }),
            s("what", &self.what),
            (
                "fix".into(),
                self.fix.as_deref().map_or(Value::Null, Value::str),
            ),
        ])
    }
}

/// A failure row when claude on this machine is logged out, so every worker would die at its start.
pub fn login(dir: &Path) -> Option<Row> {
    crate::board::signed_out(dir).map(|_| {
        Row::fail(
            "claude login".into(),
            "claude is not logged in on this machine, so no worker can start".into(),
            Some("run `claude /login`, then the queue starts on its own"),
        )
    })
}

pub fn configs(file: &Path, units: &Units) -> (Option<Machine>, Vec<Row>) {
    if !file.exists() {
        let what = "does not exist".to_string();
        let row = Row::fail(file.display().to_string(), what, Some("run `squad setup`"));
        return (None, vec![row]);
    }
    let m = match load_machine(file, true) {
        Ok(m) => m,
        Err(e) => return (None, vec![Row::bad_file(e)]),
    };
    let mut rows = Vec::new();
    let mut seen_roots = Vec::new();
    for p in &m.projects {
        // ponytail: a project's state dir is <path>/.claude/squad/<name>, as setup writes it; a project that names it otherwise is not checked.
        let dir = units.resolve(&units.base, &p.path);
        let state_root = dir.join(STATE_DIR);
        let f = state_root.join(&p.name).join("squad.yaml");
        let at = f.display().to_string();
        let checked = match fs::read_to_string(&f) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(ConfigError {
                file: at,
                line: 0,
                msg: e.to_string(),
            }),
            Ok(text) => crate::yaml::parse(&text)
                .map(drop)
                .map_err(|e| e.in_file(at)),
        };
        rows.extend(checked.err().map(Row::bad_file));
        let pid_file = state_root.join(&p.name).join("watch.pid");
        if let Ok(raw) = fs::read_to_string(&pid_file) {
            if let Ok(pid) = raw.trim().parse::<i64>() {
                if !crate::pid_alive(pid) {
                    let fix = format!("run `squad watch {} --loop`", p.name);
                    rows.push(Row::fail(
                        format!("{}:watch.pid", p.name),
                        format!("dead watchdog (pid {pid})"),
                        Some(&fix),
                    ));
                }
            }
        }
        if !seen_roots.contains(&state_root) {
            seen_roots.push(state_root.clone());
            let lock_file = state_root.join("coordinator.lock");
            if let Ok(raw) = fs::read_to_string(&lock_file) {
                if let Ok(v) = squad_core::json::parse(&raw) {
                    if let Some(pid) = v
                        .get("pid")
                        .and_then(Value::as_f64)
                        .filter(|n| *n > 0.0)
                        .map(|n| n as i64)
                    {
                        if !crate::pid_alive(pid) {
                            rows.push(Row::fail(
                                "coordinator.lock".into(),
                                format!("stale coordinator lock (dead pid {pid})"),
                                Some("run `squad watch` or remove the stale lock"),
                            ));
                        }
                    }
                }
            }
        }
    }
    (Some(m), rows)
}

pub fn jobs(units: &Units, m: &Machine, ctl: &Ctl, now: f64) -> Vec<Row> {
    let all = m.schedules.iter().zip(units.units(m));
    all.flat_map(|(s, u)| job(s, &u, ctl, now)).collect()
}

fn mtime(p: &Path) -> Option<f64> {
    let t = fs::metadata(p).and_then(|m| m.modified()).ok()?;
    Some(t.duration_since(UNIX_EPOCH).ok()?.as_secs_f64())
}

fn job(s: &Schedule, u: &Unit, ctl: &Ctl, now: f64) -> Vec<Row> {
    let row = |ok: bool, what: String, fix: Option<String>| Row {
        name: u.name.clone(),
        when: u.when.clone(),
        ok,
        what,
        fix,
    };
    if u.files.iter().any(|(p, _)| !p.exists()) {
        let fix = Some("run `squad apply`".into());
        return vec![row(false, "not installed".into(), fix)];
    }
    let mut rows = Vec::new();
    if u.files
        .iter()
        .any(|(p, text)| fs::read_to_string(p).ok().as_ref() != Some(text))
    {
        let what = "the installed unit differs from machine.yaml".into();
        rows.push(row(
            false,
            what,
            Some("run `squad plan`, then `squad apply`".into()),
        ));
    }
    let probe = match ctl.probe(u) {
        Ok(p) => p,
        Err(e) => {
            rows.push(row(
                false,
                format!("cannot ask the service manager: {e}"),
                None,
            ));
            return rows;
        }
    };
    if !probe.loaded {
        let fix = format!("run `{}`", ctl.load_hint(u));
        rows.push(row(false, "not loaded".into(), Some(fix)));
        return rows;
    }
    let see = match &u.log {
        Some(l) => format!("see {}", l.display()),
        None => format!(
            "run `journalctl --user -u {}`",
            u.id.replace(".timer", ".service")
        ),
    };
    let last_run = probe.last_run.or_else(|| u.log.as_deref().and_then(mtime));
    let interval = match (s.every.is_empty(), AT_START.contains(&s.at.as_str())) {
        (false, _) => seconds(&s.every).map(|n| (n, s.every.as_str())),
        (true, true) => None,
        (true, false) => Some((86400, "1d")),
    };
    if let Some((secs, label)) = interval {
        let (since, at) = match last_run {
            Some(t) => ("last run", Some(t)),
            None => ("no run since install at", mtime(&u.files[0].0)),
        };
        if let Some(at) = at.filter(|t| now - t > 2.0 * secs as f64) {
            let what = format!("{since} {}, over 2x its interval {label}", iso(at));
            rows.push(row(false, what, Some(see.clone())));
        }
    }
    if let Some(n) = probe.last_exit.filter(|n| *n != 0) {
        rows.push(row(false, format!("last exit {n}"), Some(see)));
    }
    if rows.is_empty() {
        let what = last_run.map_or_else(
            || "loaded, no run yet".into(),
            |t| format!("last run {}", iso(t)),
        );
        rows.push(row(true, what, None));
    }
    rows
}

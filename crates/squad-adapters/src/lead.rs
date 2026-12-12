use crate::board::{self, runs};
use crate::ops::SystemOps;
use crate::{
    home, term, AdapterForge, CommandLaunch, FileStore, SystemClock, SystemLoad, FORGE_TIMEOUT,
    STATE_DIR,
};
use squad_core::api::*;
use squad_core::cmds::{Exit, Ops};
use squad_core::config::Machine;
use squad_core::feed::{Ask, AskState};
use squad_core::fence;
use squad_core::json::{dumps, parse, py_str, Value};
use squad_core::queue::{whole, Host};
use squad_core::status::{lead_repos, project_cap};
use squad_core::{iso, slug, Clock, Engine, Store};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SQUAD_MD: &str = "# squad: {p}\n\nrepos: {repos}\nskill: .claude/skills/squad-lead/SKILL.md\n\nYou are the squad lead of {p}. squad-guard puts the skill named above into every turn; it is how you work. After each step run `bin/squad now {p} \"<what you do now, one line>\"`.\n";
const CHANNEL_MD: &str = "# squad: {p}\n\nchannel: free\n\n{instruction}\n";
const START: &str = "You are squad-{p}. SQUAD.md, the skill it names and memory.md in .claude/squad/{p}/ come with every turn; read them now, then wait for the owner's tasks with a Monitor on `bin/squad wait {p}`. After each step run `bin/squad now {p} \"<what you do now, one line>\"`.";
const PARTNER: &str = "You are the partner of the channel #{p}. SQUAD.md in .claude/squad/{p}/ holds the channel's instruction and comes with every turn. Run `bin/squad inbox {p}`, answer each message in its thread with `bin/squad post {p} <thread> \"<reply>\"`, then wait with a Monitor on `bin/squad wait {p}`.";
const REVIVE: &str = "You are squad-{p}, back after a restart; this session holds your earlier conversation. Re-read LEAD.md and memory.md in .claude/squad/{p}/, run `bin/squad inbox {p}` and `bin/squad status {p}`, run each interrupted worker again once with `bin/squad run {p} <key>`, then wait with a Monitor on `bin/squad wait {p}`. After each step run `bin/squad now {p} \"<what you do now, one line>\"`.";
const FRESH: &str = "You are squad-{p}, started fresh because the last lead's context degraded; you do not have its conversation. SQUAD.md, the skill it names and memory.md in .claude/squad/{p}/ come with every turn; read them now, run `bin/squad inbox {p}` and `bin/squad status {p}`, run each interrupted worker again once with `bin/squad run {p} <key>`, then wait with a Monitor on `bin/squad wait {p}`. After each step run `bin/squad now {p} \"<what you do now, one line>\"`.";
/// Fresh restarts in a row, each flagged degraded again, after which `start --fresh` asks the owner instead.
const FRESH_TRIES: usize = 2;
/// A fresh lead that degraded within this many seconds of its start did not help; one that ran longer did.
const FRESH_WINDOW: f64 = 6.0 * 3600.0;
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const RUNNERS: [&str; 2] = ["task", "run-task"];
const PICK: [&str; 3] = ["model", "effort", "runner"];
const WORKERS: (i64, i64, i64) = (0, 1, 10);

pub struct Lead {
    pub engine: Engine<FileStore, SystemClock>,
    pub ops: SystemOps,
    pub launch: CommandLaunch,
}

type Answer = Result<Reply, ApiError>;

fn refused<T>(text: impl Into<String>) -> Result<T, ApiError> {
    Err(ApiError::Refused(text.into()))
}

fn text(s: String) -> Answer {
    Ok(Reply {
        text: s,
        ..Reply::default()
    })
}

fn json(v: Value) -> Answer {
    Ok(Reply {
        json: Some(v),
        ..Reply::default()
    })
}

fn io(e: std::io::Error) -> ApiError {
    ApiError::Refused(format!("squad: {e}"))
}

fn fill(t: &str, p: &str) -> String {
    t.replace("{p}", p)
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    Value::Obj(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn local(format: &str) -> String {
    let out = Command::new("date").arg(format).output().ok();
    out.map_or(String::new(), |o| {
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    })
}

fn name_span(text: &str) -> Option<(usize, usize)> {
    let heading = text
        .starts_with("# ")
        .then(|| text.find('\n'))
        .flatten()
        .filter(|i| text[i + 1..].starts_with('\n'))
        .map(|i| i + 2);
    let at = [heading, Some(0)]
        .into_iter()
        .flatten()
        .find(|&i| text[i..].starts_with("name:"))?;
    let start =
        at + 5 + text[at + 5..].len() - text[at + 5..].trim_start_matches([' ', '\t']).len();
    let end = text[start..].find('\n').map_or(text.len(), |i| start + i);
    Some((start, end))
}

impl Lead {
    pub fn at(root: PathBuf) -> Self {
        let state = root.join(STATE_DIR);
        Lead {
            engine: Engine {
                store: FileStore::new(&state),
                clock: SystemClock,
                yaml: crate::yaml::node,
            },
            ops: SystemOps {
                root: root.clone(),
                state: state.clone(),
            },
            launch: CommandLaunch { root, state },
        }
    }

    fn state(&self) -> &Path {
        &self.ops.state
    }

    fn dir(&self, p: &str) -> PathBuf {
        self.state().join(p)
    }

    fn has(&self, p: &str, f: &str) -> bool {
        self.dir(p).join(f).is_file()
    }

    fn read(&self, p: &str, f: &str) -> String {
        fs::read_to_string(self.dir(p).join(f)).unwrap_or_default()
    }

    fn need_project(&self, p: &str) -> Result<(), ApiError> {
        if self.has(p, "SQUAD.md") {
            return Ok(());
        }
        refused(format!(
            "squad: no project {p}: start it with /squad {p}, bin/squad start {p} or bin/squad channel {p}"
        ))
    }

    fn channel_settings(&self, p: &str) -> Answer {
        if !self.read(p, "SQUAD.md").contains("channel: free\n") {
            return refused(format!("squad: #{p} is not a channel"));
        }
        json(self.engine.channel_settings(p))
    }

    fn owned_channel(&self, p: &str, what: &str) -> Result<(), ApiError> {
        if self.ops.actor() != "owner" {
            return refused(format!(
                "squad: {what} a channel is the owner's: run it from their terminal or Cockpit"
            ));
        }
        if !self.has(p, "SQUAD.md") {
            return refused(format!("squad: no channel #{p}"));
        }
        Ok(())
    }

    fn commit(&self, paths: &[String], message: &str) {
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&self.ops.root)
                .args(args)
                .args(paths)
                .stdin(Stdio::null())
                .output()
                .is_ok_and(|o| o.status.success())
        };
        if git(&["add", "-A", "--"]) {
            git(&["commit", "-q", "-m", message, "--"]);
        }
    }

    fn rel(&self, p: &str, f: &str) -> String {
        format!("{STATE_DIR}/{p}/{f}")
    }

    fn model_json(&self, p: &str) -> Value {
        fence::read(&self.engine.store, &format!("{p}/model.json"))
    }

    fn pick(&self, p: &str) -> Vec<(&'static str, Value)> {
        let m = self.model_json(p);
        PICK.iter()
            .map(|&k| (k, m.get(k).cloned().unwrap_or(Value::Null)))
            .collect()
    }

    fn ensure_project(&self, p: &str, repos: &[String]) -> Result<(), ApiError> {
        if self.has(p, "SQUAD.md") {
            return Ok(());
        }
        if repos.is_empty() {
            return refused(
                "squad: a new project needs --repos <repo,...>: the repos its workers may change",
            );
        }
        let name = |r: &String| {
            r.starts_with(|c: char| c.is_ascii_alphanumeric())
                && r.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
        };
        if let Some(bad) = repos.iter().find(|r| !name(r)) {
            return refused(format!("squad: {bad:?} is not a repo name"));
        }
        let d = self.dir(p);
        fs::create_dir_all(&d).map_err(io)?;
        let squad_md = fill(SQUAD_MD, p).replace("{repos}", &repos.join(", "));
        let memory = format!("# memory: {p}\n\nDated lines (YYYY-MM-DD: decision or pitfall), under 200. A line ending in `until YYYY-MM-DD` goes after that day.\n");
        let yaml = format!(
            "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: {p}\nspec:\n  repos: [{}]\n",
            repos.join(", ")
        );
        for (f, body) in [
            ("squad.yaml", yaml),
            ("memory.md", memory),
            ("SQUAD.md", squad_md),
        ] {
            fs::write(d.join(f), body).map_err(io)?;
        }
        let files = ["SQUAD.md", "squad.yaml"].map(|f| self.rel(p, f));
        self.commit(&files, &format!("squad: {p} SQUAD.md"));
        Ok(())
    }

    fn bg(&self, p: &str, prompt: &str, extra: &[&str]) -> Result<String, ApiError> {
        let d = self.dir(p);
        let starting = d.join("lead.starting");
        fs::write(&starting, "").map_err(io)?;
        let r = self.launch_bg(p, prompt, extra);
        let _ = fs::remove_file(&starting);
        let sid = r?;
        fs::write(d.join("lead.id"), format!("{sid}\n")).map_err(io)?;
        let _ = fs::remove_file(d.join("lead.stopping"));
        Ok(sid)
    }

    fn launch_bg(&self, p: &str, prompt: &str, extra: &[&str]) -> Result<String, ApiError> {
        let flags: Vec<String> = self
            .pick(p)
            .into_iter()
            .filter(|(k, v)| *k != "runner" && v.truthy())
            .flat_map(|(k, v)| [format!("--{k}"), v.as_str().unwrap_or_default().to_string()])
            .collect();
        let out = Command::new(claude())
            .arg("--bg")
            .args(extra)
            .args(&flags)
            .args([
                "--name",
                &format!("squad-{p}"),
                "--permission-mode",
                "auto",
                prompt,
            ])
            .current_dir(&self.ops.root)
            .env_remove("SQUAD_ROLE")
            .env_remove("SQUAD_KEY")
            .env("SQUAD_PROJECT", p)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| ApiError::Refused(format!("squad: claude --bg failed: {e}")))?;
        let said = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        let stdout = said(&out.stdout);
        if !out.status.success() {
            let err = said(&out.stderr);
            return refused(format!(
                "squad: claude --bg failed: {}",
                if err.is_empty() { &stdout } else { &err }
            ));
        }
        let sid = stdout
            .split("claude attach ")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .filter(|s| !s.is_empty());
        match sid {
            Some(s) => Ok(s.to_string()),
            None => refused(format!(
                "squad: no session id in the claude --bg output: {stdout}"
            )),
        }
    }

    fn revive(&self, p: &str, sid: &str, lead: &Value) -> Result<String, ApiError> {
        if lead.get("login").is_some_and(Value::truthy) {
            if let Some(pid) = lead.get("pid").and_then(Value::as_f64) {
                term(pid as i64);
            }
        }
        // ponytail: revive does not mark dead workers interrupted; the watcher's lease reap (Engine::reap) requeues them once their lease runs out.
        let Some(full) = transcript_id(sid) else {
            return Ok(format!(
                "{p}: the lead {sid} is gone and has no transcript to continue; bin/squad start {p} starts a new one"
            ));
        };
        let new = self.bg(p, &fill(REVIVE, p), &["--resume", &full])?;
        let d = self.dir(p);
        let _ = fs::remove_file(d.join("lead-session"));
        let row = obj(vec![
            ("ts", Value::str(&iso(self.engine.clock.now()))),
            ("from", Value::str(&full)),
            ("to", Value::str(&new)),
        ]);
        let mut history = self.read(p, "lead-history.jsonl");
        history.push_str(&format!("{}\n", dumps(&row, None)));
        fs::write(d.join("lead-history.jsonl"), history).map_err(io)?;
        let watcher = self
            .ops
            .watcher(p)
            .map_or(String::new(), |w| format!("; watcher {w}"));
        Ok(format!(
            "{p}: the lead continues its conversation in the background as {new} (claude attach {new}){watcher}"
        ))
    }

    fn interrupt(&self, p: &str) -> Vec<String> {
        let boot = boot_time();
        let mut out = Vec::new();
        for mut w in self.engine.workers(p).unwrap_or_default() {
            let pid = w.get("pid").and_then(Value::as_f64).map(|n| n as i64);
            let started = squad_core::epoch(field(&w, "started")).unwrap_or(0.0);
            if field(&w, "status") != "running"
                || pid.is_some_and(crate::pid_alive) && started >= boot
            {
                continue;
            }
            let key = field(&w, "key").to_string();
            let dispatch = w.get("dispatch").cloned().unwrap_or(Value::Null);
            let expect = [
                ("dispatch", fence::Want::Is(dispatch.clone())),
                (
                    "attempt",
                    fence::Want::Is(w.get("attempt").cloned().unwrap_or(Value::Null)),
                ),
                ("status", fence::Want::Is(Value::str("running"))),
            ];
            w.set("status", Value::str("interrupted"));
            w.set(
                "reason",
                Value::str("squad was down (a restart); bin/squad run starts it again once"),
            );
            w.set("finished", Value::str(&iso(self.engine.clock.now())));
            let store = &self.engine.store;
            if fence::put(store, &format!("{p}/workers/{key}.json"), w, &expect).is_err() {
                continue;
            }
            let lock = format!("{p}/locks/{key}");
            let held = fence::read(store, &lock).get("dispatch").cloned();
            if held.is_none_or(|d| d == Value::Null || d == dispatch) {
                let _ = store.take(&lock);
            }
            out.push(format!("{p}: worker {key} interrupted"));
        }
        out
    }

    fn no_worker_command(&self, p: &str) -> Option<String> {
        let workers = fs::read_dir(self.dir(p).join("workers"))
            .into_iter()
            .flatten()
            .flatten();
        if !workers
            .into_iter()
            .any(|f| f.file_name().to_string_lossy().ends_with(".json"))
        {
            return None;
        }
        if !names_a_worker_command(&self.read(p, "squad.yaml")) {
            return Some(format!(
                "{p}: worker records and no spec.worker.command in {STATE_DIR}/{p}/squad.yaml: its cards cannot start"
            ));
        }
        (!names_a_worker_command(&self.read(p, "applied/squad.yaml"))).then(|| {
            format!("{p}: squad.yaml has a worker command the binary has not applied: its cards cannot start until squad apply {p}")
        })
    }

    fn stop_lead(&self, p: &str) -> Vec<String> {
        let sid = self.read(p, "lead.id").trim().to_string();
        if !self.has(p, "lead.id") {
            return Vec::new();
        }
        match self.ops.stop_session(&sid) {
            Ok(()) => {
                let d = self.dir(p);
                let _ = fs::rename(d.join("lead.id"), d.join("lead.stopping"));
                let _ = fs::remove_file(d.join("now.json"));
                vec![format!("stopped the lead {sid}")]
            }
            Err(e) => vec![format!(
                "could not stop the lead {sid}: {}",
                e.strip_prefix("claude stop: ").unwrap_or(&e)
            )],
        }
    }

    fn stop_listener(&self, p: &str) {
        let pidf = self.dir(p).join("listen.pid");
        let pid = fs::read_to_string(&pidf)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok());
        if pid.is_some_and(|pid| runs(pid, "wait", p) && term(pid)) {
            let _ = fs::remove_file(pidf);
        }
    }

    /// The degraded lead's way back: stop it and start a new session that reads memory.md, unless the lead is the
    /// owner's own session or FRESH_TRIES fresh restarts in a row ended at it; then one owner ask instead. With
    /// `session` (the degraded transcript's id, which starts with the lead id) it acts only while that is the lead.
    fn fresh(&self, p: &str, why: &str, session: &str) -> Result<String, ApiError> {
        let (sid, kind) = self.engine.lead_ref(p);
        if !session.is_empty() && (sid.is_empty() || !session.starts_with(sid.as_str())) {
            return Ok(format!(
                "{p}: the lead is no longer {session}; the fresh restart already happened"
            ));
        }
        if sid.is_empty() {
            return self.bg(p, &fill(START, p), &[]);
        }
        let history = self.read(p, "lead-history.jsonl");
        let rows: Vec<Value> = history.lines().filter_map(|l| parse(l).ok()).collect();
        let (mut at, mut tries, mut degraded_at) = (sid.as_str(), 0, self.engine.clock.now());
        for r in rows.iter().rev() {
            let field = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("");
            let started = squad_core::journal::iso_epoch(field("ts"));
            if field("kind") != "fresh"
                || field("to") != at
                || started <= 0.0
                || degraded_at - started > FRESH_WINDOW
            {
                break;
            }
            tries += 1;
            degraded_at = started;
            at = r.get("from").and_then(Value::as_str).unwrap_or("");
        }
        let why_part = if why.is_empty() {
            String::new()
        } else {
            format!(": {why}")
        };
        if kind == "interactive" || tries >= FRESH_TRIES {
            let question = if kind == "interactive" {
                format!("lead context degraded in your own session {sid}{why_part}; start a fresh session there, it reads .claude/squad/{p}/memory.md")
            } else {
                format!("lead context degraded and {tries} fresh restarts in a row did not help{why_part}; check .claude/squad/{p}/memory.md, then `squad stop {p}` and `squad start {p}`")
            };
            self.ask_lead_health(p, &sid, &question)?;
            return Ok(format!("{p}: asked the owner: {question}"));
        }
        let stopped = self.stop_lead(p);
        if stopped.iter().any(|l| l.starts_with("could not stop")) {
            return refused(format!(
                "squad: {p}: {}; no fresh lead starts, so two never run",
                stopped.join("; ")
            ));
        }
        let new = match self.bg(p, &fill(FRESH, p), &[]) {
            Ok(new) => new,
            Err(e) => {
                let question = format!("lead context degraded{why_part}; the lead {sid} stopped but the fresh lead did not start; run `squad start {p}`");
                self.ask_lead_health(p, &sid, &question)?;
                return Err(e);
            }
        };
        let mut row = obj(vec![
            ("ts", Value::str(&iso(self.engine.clock.now()))),
            ("from", Value::str(&sid)),
            ("to", Value::str(&new)),
            ("kind", Value::str("fresh")),
        ]);
        if !why.is_empty() {
            row.set("why", Value::str(why));
        }
        let mut history = history;
        if !history.is_empty() && !history.ends_with('\n') {
            history.push('\n');
        }
        history.push_str(&format!("{}\n", dumps(&row, None)));
        fs::write(self.dir(p).join("lead-history.jsonl"), history).map_err(io)?;
        Ok(format!(
            "{p}: the lead {sid} stopped; a fresh lead {new} reads memory.md and goes on (claude attach {new})"
        ))
    }

    fn ask_lead_health(&self, p: &str, sid: &str, question: &str) -> Result<(), ApiError> {
        let feed =
            fs::read_to_string(self.state().join(squad_core::feed::FEED)).unwrap_or_default();
        let open = feed.lines().filter_map(|l| parse(l).ok()).any(|v| {
            let field = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            field("kind") == "lead-health"
                && field("session") == sid
                && v.get("question").is_some()
                && self.engine.ask_state(&field("id")).ok() == Some(AskState::Open)
        });
        if open {
            return Ok(());
        }
        self.engine
            .ask(&Ask {
                project: p.into(),
                session: sid.into(),
                question: question.into(),
                default: "the lead keeps running".into(),
                kind: "lead-health".into(),
                actor: "squad".into(),
                ..Ask::default()
            })
            .map(drop)
            .map_err(io)
    }

    fn stop_all(&self, p: &str) -> Result<Vec<String>, ApiError> {
        let mut out = self.stop_lead(p);
        self.stop_listener(p);
        let forge = AdapterForge {
            root: self.ops.root.clone(),
            command: None,
            timeout: FORGE_TIMEOUT,
        };
        let machine = Machine::default();
        let host = Host {
            load: &SystemLoad,
            forge: &forge,
            launch: &self.launch,
            load_max: None,
            machine: &machine,
        };
        out.extend(self.engine.stop_workers(p, &host).map_err(io)?);
        Ok(out)
    }
}

pub fn launch(
    root: &Path,
    argv: &[String],
    env: &[(&str, &str)],
    err: &Path,
) -> std::io::Result<Result<String, String>> {
    let mut cmd = Command::new("/bin/sh");
    cmd.args([
        "-c",
        "\"$@\" </dev/null >/dev/null 2>>\"$SQUAD_THREAD_ERR\" & echo $!",
        "sh",
    ])
    .args(argv)
    .current_dir(root)
    .envs(env.iter().copied())
    .env("SQUAD_THREAD_ERR", err)
    .stdin(Stdio::null())
    .process_group(0);
    for k in [
        "SQUAD_KEY",
        "CLAUDE_JOB_DIR",
        "CLAUDECODE",
        "CLAUDE_CODE_SESSION_ID",
        "CLAUDE_CODE_ENTRYPOINT",
    ] {
        cmd.env_remove(k);
    }
    let out = cmd.output()?;
    let pid = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Ok(Err(if err.is_empty() { pid } else { err }));
    }
    Ok(Ok(pid))
}

pub fn coordinator_argv(command: &[String], prompt: &str) -> Vec<String> {
    let mut argv = match command {
        [] => vec![
            claude(),
            "-p".into(),
            "--permission-mode".into(),
            "auto".into(),
        ],
        c => c.to_vec(),
    };
    argv.push(prompt.into());
    argv
}

fn claude() -> String {
    std::env::var("SQUAD_CLAUDE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claude".into())
}

fn transcripts(sid: &str) -> Vec<(f64, PathBuf)> {
    let found = home()
        .map(|h| h.join(".claude/projects"))
        .and_then(|d| fs::read_dir(d).ok());
    let mut found: Vec<(f64, PathBuf)> = found
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter_map(|f| {
            let name = f.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".jsonl")?;
            stem.starts_with(sid)
                .then(|| (board::mtime(&f.path()), f.path()))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

pub(crate) fn transcript_path(sid: &str) -> Option<PathBuf> {
    transcripts(sid).pop().map(|(_, path)| path)
}

pub(crate) fn transcript_exact(sid: &str) -> Option<PathBuf> {
    let found = transcripts(sid);
    let same: Vec<&(f64, PathBuf)> = found.iter().filter(|(_, p)| stem(p) == sid).collect();
    if let Some((_, path)) = same.last() {
        return Some(path.clone());
    }
    let full: Vec<&(f64, PathBuf)> = found.iter().filter(|(_, p)| stem(p).len() == 36).collect();
    let names: std::collections::BTreeSet<String> = full.iter().map(|(_, p)| stem(p)).collect();
    let one = sid.len() >= 8 && names.len() == 1;
    one.then(|| full[full.len() - 1].1.clone())
}

fn transcript_id(sid: &str) -> Option<String> {
    let path = transcript_path(sid)?;
    Some(path.file_stem()?.to_string_lossy().into_owned())
}

const WAKE: &str = "You are squad-{p}, woken from sleep: you slept with no work and an event arrived; this session holds your earlier conversation. Run `bin/squad inbox {p}` and `bin/squad status {p}`, act on what is new, then wait with a Monitor on `bin/squad wait {p}`. After each step run `bin/squad now {p} \"<what you do now, one line>\"`.";
const ANSWER: &str = "You are squad-{p}, answering thread {t} of #{p} for one turn. SQUAD.md and memory.md in .claude/squad/{p}/ come with it. Read the thread with `bin/squad thread {p} {t}`, answer in it with `bin/squad post {p} {t} \"<reply>\"`, read it once more and answer anything new, then end your turn.";
const REARM_SEC: f64 = 25.0 * 60.0;
const REPLACED: u8 = 6;

fn exit(e: Exit) -> ApiError {
    ApiError::Refused(e.0)
}

fn rearm(p: &str) -> String {
    format!("rearm: nothing new for 25 minutes; arm the Monitor on bin/squad wait {p} again")
}

fn session_id(s: &str) -> bool {
    (1..=80).contains(&s.chars().count())
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

fn alive_in(listed: &Option<Vec<Value>>, sid: &str) -> Option<bool> {
    let listed = listed.as_ref()?;
    let a = listed.iter().find(|x| {
        ["id", "sessionId"]
            .iter()
            .any(|k| x.get(k).and_then(Value::as_str) == Some(sid))
    });
    // ponytail: a live process whose login expired counts as alive; its transcript is not read.
    Some(
        a.and_then(|a| a.get("pid"))
            .and_then(Value::as_f64)
            .is_some_and(|pid| crate::pid_alive(pid as i64)),
    )
}

fn projects(state: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(state)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

fn secs(name: &str, default: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .unwrap_or(default)
}

fn left_running(workers: &Path, since: f64) -> Option<Value> {
    let mut files: Vec<PathBuf> = fs::read_dir(workers)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|f| f.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files.into_iter().find_map(|f| {
        if board::mtime(&f) < since {
            return None;
        }
        let w = parse(&fs::read_to_string(&f).ok()?).ok()?;
        let s = w.get("status").filter(|s| **s != Value::Null)?;
        (!matches!(s.as_str(), Some("running" | "queued"))).then_some(w)
    })
}

fn started_by_tick(root: &Path, p: &str) -> String {
    let bin = std::env::var_os("SQUAD_BIN")
        .filter(|b| !b.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::current_exe().ok());
    let Some(bin) = bin else {
        return String::new();
    };
    let forge =
        std::env::var("SQUAD_FORGE_COMMAND").unwrap_or_else(|_| "bin/corrections adapter".into());
    let out = Command::new(bin)
        .args(["tick", p])
        .current_dir(root)
        .env("SQUAD_ROOT", root)
        .env("SQUAD_FORGE_COMMAND", forge)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    out.lines()
        .filter(|l| l.starts_with("started"))
        .map(|l| format!("{l}; "))
        .collect()
}

fn archived_on_a_day(p: &str, name: &str) -> bool {
    let Some(rest) = name.strip_prefix(&format!("{p}-")) else {
        return false;
    };
    let b = rest.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    (b.len() == 10 || b.len() == 17 && b[10] == b'-' && digits(11..17))
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10)
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    let _ = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b));
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn uuid4() -> String {
    let mut h: Vec<u8> = random_hex(16).into_bytes();
    h[12] = b'4';
    h[16] = b"89ab"[usize::from(h[16]) % 4];
    let s = String::from_utf8(h).unwrap_or_default();
    format!(
        "{}-{}-{}-{}-{}",
        &s[..8],
        &s[8..12],
        &s[12..16],
        &s[16..20],
        &s[20..]
    )
}

impl Lead {
    fn refreshed_status(&self, p: &str) -> std::io::Result<Value> {
        let forge = AdapterForge {
            root: self.ops.root.clone(),
            command: None,
            timeout: FORGE_TIMEOUT,
        };
        let lead = board::lead_with_asleep(&self.engine, p, &self.ops.root);
        self.engine.status(p, &forge, lead)
    }

    fn lead_stop(&self, sid: &str) -> String {
        if !session_id(sid) {
            return "this session leads no project".into();
        }
        for p in projects(self.state()) {
            let m = self.dir(&p).join("lead-session");
            if fs::read_to_string(&m).is_ok_and(|t| t.trim() == sid) {
                let _ = fs::remove_file(&m);
                let pidf = self.dir(&p).join("watch.pid");
                if let Some(pid) = fs::read_to_string(&pidf)
                    .ok()
                    .and_then(|t| t.trim().parse::<i64>().ok())
                {
                    term(pid);
                }
                let _ = fs::remove_file(&pidf);
                let n = self
                    .engine
                    .workers(&p)
                    .unwrap_or_default()
                    .iter()
                    .filter(|w| w.get("status").and_then(Value::as_str) == Some("running"))
                    .count();
                return format!("this session no longer leads {p}; the watcher stopped; {n} running worker(s) finish their cards");
            }
        }
        "this session leads no project".into()
    }

    fn sleep_lead(&self, p: &str) -> String {
        let sid = self.engine.lead_ref(p).0;
        let flag = self.dir(p).join("lead.asleep");
        let _ = fs::write(&flag, format!("{sid}\n"));
        if self.ops.stop_session(&sid).is_err() {
            let _ = fs::remove_file(&flag);
            return rearm(p);
        }
        let _ = fs::remove_file(self.dir(p).join("now.json"));
        format!("asleep: nothing to do; the lead {sid} stopped and the next task wakes it")
    }

    pub fn free_tell(&self, p: &str, said: &str) -> Result<Value, Exit> {
        let said = said.trim();
        if said.is_empty() {
            return Err(Exit("usage: bin/squad tell <project> <text>".into()));
        }
        if said.starts_with('/') {
            // ponytail: a slash command sent to a free channel is not run; it goes through bin/squad post.
            return Err(Exit(format!(
                "squad: a command in #{p} goes through bin/squad post {p} - {said}"
            )));
        }
        // ponytail: @mentions and the owner's file paths are not parsed; the thread's session reads them.
        let owner = !self.ops.agent();
        let who = if owner {
            "owner".to_string()
        } else {
            self.ops.actor()
        };
        let (t, n) = self.engine.open_thread(p, said, &who, &random_hex(2))?;
        if owner {
            self.answer(p, &t, n, said)?;
        }
        let message = if owner {
            format!("a thread session answers it in thread {t}")
        } else {
            format!("posted in thread {t}; no session started: only the owner's message starts one")
        };
        Ok(obj(vec![
            ("project", Value::str(p)),
            ("thread", Value::str(&t)),
            ("listening", Value::Bool(owner)),
            ("message", Value::Str(message)),
        ]))
    }

    fn answer(&self, p: &str, t: &str, n: i64, said: &str) -> std::io::Result<String> {
        let d = self.dir(p).join("threads");
        fs::create_dir_all(&d)?;
        let _lock = self.engine.store.lock(&format!("{p}/threads/{t}"))?;
        let sid = uuid4();
        fs::write(d.join(format!("{t}.session")), format!("{sid}\n"))?;
        let row = obj(vec![
            ("ts", Value::str(&iso(self.engine.clock.now()))),
            ("session_id", Value::str(&sid)),
            ("source", Value::str("squad-thread")),
            (
                "thread",
                Value::Str(self.ops.shown(&self.engine.journal(p, t))),
            ),
            ("n", Value::int(n)),
            ("prompt", Value::str(said)),
        ]);
        self.ops
            .root_append(&format!("runs/.turns/{sid}.jsonl"), &row)?;
        let prompt = ANSWER.replace("{p}", p).replace("{t}", t);
        let argv = [
            claude(),
            "-p".into(),
            "--session-id".into(),
            sid.clone(),
            "--permission-mode".into(),
            "auto".into(),
            prompt,
        ];
        let env = [
            ("SQUAD_PROJECT", p),
            ("SQUAD_ROLE", "thread"),
            ("SQUAD_THREAD", t),
        ];
        let pid = match launch(&self.ops.root, &argv, &env, &d.join(format!("{t}.err")))? {
            Ok(pid) => pid,
            Err(why) => return Ok(format!("no session started: {why}")),
        };
        fs::write(d.join(format!("{t}.pid")), format!("{pid}\n"))?;
        Ok(format!("thread session {}", &sid[..8]))
    }

    pub fn rouse(&self, p: &str) -> String {
        let d = self.dir(p);
        let flag = d.join("lead.asleep");
        if !flag.is_file() {
            return String::new();
        }
        let Ok(_lock) = self.engine.store.lock(&format!("{p}/wake")) else {
            return String::new();
        };
        if !flag.is_file() {
            return String::new();
        }
        let sid = self.engine.lead_ref(p).0;
        match alive_in(&board::agents(&self.ops.root), &sid) {
            None => {
                return format!(
                    "{p}: the lead sleeps and claude agents gave nothing readable; it was not woken"
                )
            }
            Some(true) => {
                let _ = fs::remove_file(&flag);
                return format!("{p}: the lead {sid} is awake");
            }
            Some(false) => {}
        }
        // ponytail: dead workers are not marked interrupted; the watch's lease reap requeues them.
        let Some(full) = transcript_id(&sid) else {
            return format!("{p}: the lead {sid} is gone and has no transcript to continue; bin/squad start {p} starts a new one");
        };
        let new = match self.resume_in_background(p, &full) {
            Ok(new) => new,
            Err(e) => return format!("{p}: the lead sleeps and could not be woken: {e}"),
        };
        let _ = fs::remove_file(d.join("lead-session"));
        let row = obj(vec![
            ("ts", Value::str(&iso(self.engine.clock.now()))),
            ("from", Value::str(&full)),
            ("to", Value::str(&new)),
        ]);
        let _ = self
            .engine
            .store
            .append(&format!("{p}/lead-history.jsonl"), &mut |_| {
                format!("{}\n", dumps(&row, None)).into_bytes()
            });
        let watcher = self
            .ops
            .watcher(p)
            .map_or(String::new(), |w| format!("; watcher {w}"));
        let _ = fs::remove_file(&flag);
        format!("{p}: the lead continues its conversation in the background as {new} (claude attach {new}){watcher}")
    }

    fn resume_in_background(&self, p: &str, full: &str) -> Result<String, String> {
        let d = self.dir(p);
        let starting = d.join("lead.starting");
        let _ = fs::write(&starting, "");
        let pick = self.model_json(p);
        let flags: Vec<String> = ["model", "effort"]
            .iter()
            .filter_map(|k| {
                pick.get(k)
                    .filter(|v| v.truthy())
                    .map(|v| [format!("--{k}"), py_str(v)])
            })
            .flatten()
            .collect();
        let out = Command::new(claude())
            .args(["--bg", "--resume", full])
            .args(&flags)
            .args([
                "--name",
                &format!("squad-{p}"),
                "--permission-mode",
                "auto",
                &fill(WAKE, p),
            ])
            .current_dir(&self.ops.root)
            .env_remove("SQUAD_ROLE")
            .env_remove("SQUAD_KEY")
            .env("SQUAD_PROJECT", p)
            .stdin(Stdio::null())
            .output();
        let _ = fs::remove_file(&starting);
        let out = out.map_err(|e| format!("squad: claude --bg failed: {e}"))?;
        let said = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        let stdout = said(&out.stdout);
        if !out.status.success() {
            let err = said(&out.stderr);
            return Err(format!(
                "squad: claude --bg failed: {}",
                if err.is_empty() { &stdout } else { &err }
            ));
        }
        let new = stdout
            .split("claude attach ")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .ok_or(format!(
                "squad: no session id in the claude --bg output: {stdout}"
            ))?
            .to_string();
        fs::write(d.join("lead.id"), format!("{new}\n")).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(d.join("lead.stopping"));
        Ok(new)
    }
}

fn field<'a>(w: &'a Value, k: &str) -> &'a str {
    w.get(k).and_then(Value::as_str).unwrap_or("")
}

fn boot_time() -> f64 {
    if let Some(t) = std::env::var("SQUAD_BOOT_TIME")
        .ok()
        .and_then(|t| t.trim().parse().ok())
    {
        return t;
    }
    let said = match fs::read_to_string("/proc/stat") {
        Ok(t) => t
            .lines()
            .find_map(|l| l.strip_prefix("btime ").map(String::from))
            .unwrap_or_default(),
        Err(_) => Command::new("sysctl")
            .args(["-n", "kern.boottime"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
            .split("sec = ")
            .nth(1)
            .unwrap_or("")
            .to_string(),
    };
    let digits: String = said
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap_or(0.0)
}

fn names_a_worker_command(yaml: &str) -> bool {
    let lines: Vec<&str> = yaml.lines().collect();
    let worker = lines.iter().position(|l| *l == "  worker:");
    lines.contains(&"apiVersion: squad/v1")
        && lines.contains(&"kind: Squad")
        && worker.is_some_and(|i| {
            lines[i + 1..]
                .iter()
                .take_while(|l| l.starts_with("    "))
                .filter_map(|l| l.strip_prefix("    command:"))
                .map(|r| r.trim_start_matches([' ', '\t']))
                .any(|r| {
                    r.strip_prefix('[')
                        .and_then(|r| r.chars().next())
                        .is_some_and(|c| c != ']' && !c.is_whitespace())
                })
        })
}

fn usage<T>(cmd: &str) -> Result<T, ApiError> {
    refused(format!("usage: bin/squad {cmd} <project> ..."))
}

impl Api for Lead {
    fn lead(&self, req: LeadRequest) -> Answer {
        let sid = req.session.as_str();
        if req.stop {
            return text(self.lead_stop(sid));
        }
        let p = req.project.unwrap_or_default();
        let p = p.as_str();
        if p == "stop" || !slug(p, 61) {
            return refused(
                "usage: bin/squad lead <project> [--repos a,b] --session <id> | lead --stop --session <id>",
            );
        }
        if !session_id(sid) {
            return refused("squad: lead needs --session <id>");
        }
        let marker = |q: &str| self.read(q, "lead-session").trim().to_string();
        if let Some(q) = projects(self.state())
            .into_iter()
            .find(|q| q != p && marker(q) == sid)
        {
            return refused(format!(
                "squad: this session already leads {q}; /squad stop first"
            ));
        }
        self.ensure_project(p, &req.repos)?;
        let listed = board::agents(&self.ops.root);
        let bg = self.read(p, "lead.id").trim().to_string();
        for (x, kind) in [(marker(p), "interactive"), (bg, "background")] {
            if !x.is_empty() && x != sid && alive_in(&listed, &x) != Some(false) {
                let fix = if kind == "interactive" {
                    "/squad stop there first".to_string()
                } else {
                    format!("bin/squad stop {p} first")
                };
                return refused(format!(
                    "squad: {p} already has a live lead, session {x} ({kind}); {fix}"
                ));
            }
        }
        fs::write(self.dir(p).join("lead-session"), format!("{sid}\n"))
            .map_err(|e| ApiError::Refused(format!("squad: {p}: lead: {e}")))?;
        let watcher = self
            .ops
            .watcher(p)
            .map_or("; the watcher runs".into(), |w| format!("; watcher {w}"));
        let st = self
            .refreshed_status(p)
            .map_err(|e| ApiError::Refused(format!("squad: {p}: status: {e}")))?;
        text(format!(
            "this session is the lead of {p}{watcher}\n{}",
            board::status_text(&st)
        ))
    }

    fn wait(&self, req: WaitRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("wait");
        }
        let d = self.dir(p);
        let pidf = d.join("listen.pid");
        let me = std::process::id().to_string();
        fs::create_dir_all(&d)
            .and_then(|_| fs::write(&pidf, format!("{me}\n")))
            .map_err(|e| ApiError::Refused(format!("squad: {p}: wait: {e}")))?;
        let mine = || fs::read_to_string(&pidf).is_ok_and(|t| t.trim() == me);
        let since = self.engine.clock.now();
        let end = since + secs("SQUAD_REARM_SEC", REARM_SEC);
        let (line, exit) = loop {
            if self.engine.clock.now() >= end {
                let line = if self.engine.idle(p).unwrap_or(false) {
                    self.sleep_lead(p)
                } else {
                    rearm(p)
                };
                break (line, 0);
            }
            if !mine() {
                break (
                    format!(
                        "replaced: another bin/squad wait {p} listens now; do not arm this Monitor again"
                    ),
                    REPLACED,
                );
            }
            let new = self.engine.unread(p).unwrap_or_default();
            if !new.is_empty() {
                break (
                    format!("inbox: {} new task(s); run bin/squad inbox {p}", new.len()),
                    0,
                );
            }
            if let Some(w) = left_running(&d.join("workers"), since) {
                let field = |k: &str| py_str(w.get(k).unwrap_or(&Value::Null));
                break (
                    format!(
                        "worker {}: {}; {}run bin/squad status {p}",
                        field("key"),
                        field("status"),
                        started_by_tick(&self.ops.root, p)
                    ),
                    0,
                );
            }
            std::thread::sleep(std::time::Duration::from_secs_f64(
                secs("SQUAD_WAIT_SEC", 2.0).max(0.0),
            ));
        };
        if mine() {
            let _ = fs::remove_file(&pidf);
            let _ = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(d.join("listen.last"))
                .and_then(|f| f.set_modified(std::time::SystemTime::now()));
        }
        Ok(Reply {
            text: line,
            json: None,
            exit,
        })
    }

    fn report(&self, req: ReportRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("report");
        }
        let done = match &req.batch {
            Some(bid) => {
                let decided: Vec<String> = req
                    .lines
                    .iter()
                    .map(|l| l.trim().trim_start_matches(['-', '*']).trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                let rows = std::cell::OnceCell::new();
                let step = |k: &str| {
                    let st = rows.get_or_init(|| self.refreshed_status(p).unwrap_or(Value::Null));
                    match st.get("workers") {
                        Some(Value::Arr(ws)) => ws
                            .iter()
                            .find(|w| w.get("key").and_then(Value::as_str) == Some(k))
                            .and_then(|w| w.get("step").cloned())
                            .unwrap_or(Value::Null),
                        _ => Value::Null,
                    }
                };
                self.engine
                    .batch_report(p, bid, &decided, &step, &self.ops)
                    .map_err(exit)
            }
            None => {
                let topic = match req.label.as_str() {
                    "" => "прогон",
                    t => t,
                };
                self.engine.report(p, topic).map_err(io)
            }
        };
        let (body, file) = done?;
        let mut st = self
            .refreshed_status(p)
            .map_err(|e| ApiError::Refused(format!("squad: {p}: report: {e}")))?;
        st.set("last_report", Value::Str(self.ops.shown(&file)));
        self.engine
            .store
            .write(&format!("{p}/state.json"), dumps(&st, Some(1)).as_bytes())
            .map_err(|e| ApiError::Refused(format!("squad: {p}: report: {e}")))?;
        text(body.strip_suffix('\n').unwrap_or(&body).to_string())
    }

    fn unread(&self, req: UnreadRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("unread");
        }
        if req.thread.is_empty() {
            return refused("usage: bin/squad unread <project> <thread> ...");
        }
        let message = Some(req.message.as_str()).filter(|m| !m.is_empty());
        json(
            self.engine
                .mark_unread(p, &req.thread, message, &self.ops.actor())
                .map_err(exit)?,
        )
    }

    fn revive(&self, req: ReviveRequest) -> Answer {
        let only = req.project.filter(|p| !p.is_empty());
        if only.as_deref().is_some_and(|p| !slug(p, 61)) {
            return refused("usage: bin/squad revive [<project>]");
        }
        let listed = board::agents(&self.ops.root);
        if listed.is_none() {
            return refused("squad: claude agents --json gave nothing readable; revive starts no lead, so none runs twice");
        }
        let ps: Vec<String> = projects(self.state())
            .into_iter()
            .filter(|p| self.has(p, "SQUAD.md") && only.as_deref().is_none_or(|o| o == p))
            .collect();
        let mut out = Vec::new();
        for p in &ps {
            let sid = self.engine.lead_ref(p).0;
            if sid.is_empty() {
                out.extend(self.interrupt(p));
            } else if self.has(p, "lead.asleep") {
                out.push(format!(
                    "{p}: the lead {sid} sleeps; the next task wakes it"
                ));
            } else {
                let lead = board::lead_of(&self.engine, p, &listed);
                if lead.get("alive") == Some(&Value::Bool(true)) {
                    out.push(format!("{p}: the lead {sid} is alive"));
                } else {
                    out.extend(self.interrupt(p));
                    out.push(self.revive(p, &sid, &lead)?);
                }
            }
        }
        for p in &ps {
            out.extend(crate::gaps::pass(&self.ops.root, p));
            out.extend(self.no_worker_command(p));
            if self.engine.watch_more(p).unwrap_or(false) {
                if let Some(w) = self.ops.watcher(p) {
                    out.push(format!("{p}: watcher {w} (squad watch {p} --loop)"));
                }
            }
        }
        text(if out.is_empty() {
            "no lead to revive".into()
        } else {
            out.join("\n")
        })
    }

    fn snooze(&self, req: SnoozeRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("snooze");
        }
        if req.thread.is_empty() {
            return refused("usage: bin/squad snooze <project> <thread> ...");
        }
        let until = req.until.as_deref().unwrap_or("1d");
        json(
            self.engine
                .snooze(p, &req.thread, until, &self.ops)
                .map_err(exit)?,
        )
    }

    fn schedule(&self, req: ScheduleRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("schedule");
        }
        let v = self
            .engine
            .schedule(p, &req.action, &req.args, &self.ops)
            .map_err(exit)?;
        text(dumps(&v, Some(1)))
    }

    fn unarchive(&self, req: UnarchiveRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return refused(
                "usage: bin/squad rename <project> <name> | archive <project> | unarchive <project>",
            );
        }
        if self.ops.actor() != "owner" {
            return refused(
                "squad: unarchiving a channel is the owner's: run it from their terminal or Cockpit",
            );
        }
        if self.has(p, "SQUAD.md") {
            return refused(format!("squad: #{p} exists"));
        }
        let archive = self.state().join(".archive");
        let Some(last) = projects(&archive)
            .into_iter()
            .rfind(|n| archived_on_a_day(p, n))
        else {
            return refused(format!("squad: #{p} is not archived"));
        };
        let here = self.dir(p);
        let moved = (|| -> std::io::Result<()> {
            if here.exists() {
                let now = self.engine.clock.now();
                let stamp = self.engine.clock.stamp(now).replace('T', "");
                fs::rename(&here, archive.join(format!("{p}-late-{stamp}")))?;
            }
            fs::rename(archive.join(&last), &here)
        })();
        moved.map_err(|e| ApiError::Refused(format!("squad: {p}: unarchive: {e}")))?;
        self.commit(
            &[format!("{STATE_DIR}/{p}")],
            &format!("squad: unarchive {p}"),
        );
        json(obj(vec![
            ("project", Value::str(p)),
            (
                "restored",
                Value::Str(self.ops.shown(&format!(".archive/{last}"))),
            ),
        ]))
    }

    fn start(&self, req: StartRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("start");
        }
        self.ensure_project(p, &req.repos)?;
        if req.fresh {
            return text(self.fresh(p, req.why.trim(), req.session.trim())?);
        }
        let (sid, kind) = self.engine.lead_ref(p);
        if sid.is_empty() {
            let free = lead_repos(&self.read(p, "SQUAD.md")).is_empty();
            return text(self.bg(p, &fill(if free { PARTNER } else { START }, p), &[])?);
        }
        let listed = board::agents(&self.ops.root);
        if listed.is_none() {
            return refused(
                "squad: claude agents --json gave nothing readable; start leaves the lead as it is",
            );
        }
        let lead = board::lead_of(&self.engine, p, &listed);
        if lead.get("alive") == Some(&Value::Bool(true)) {
            return text(format!(
                "{p} already has a live lead, session {sid} ({kind})"
            ));
        }
        text(self.revive(p, &sid, &lead)?)
    }

    fn stop(&self, req: StopRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("stop");
        }
        self.need_project(p)?;
        let out = self.stop_all(p)?;
        text(if out.is_empty() {
            "nothing ran".into()
        } else {
            out.join("\n")
        })
    }

    fn rename(&self, req: RenameRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) || req.name.is_empty() {
            return refused("usage: bin/squad rename <project> <name> | archive <project> | unarchive <project>");
        }
        self.owned_channel(p, "renaming")?;
        let name = req.name.trim();
        if name.is_empty() || name.chars().count() > 60 || name.chars().any(char::is_control) {
            return refused("squad: a channel's name is one line of at most 60 characters");
        }
        let md = self.read(p, "SQUAD.md");
        let new = match (name_span(&md), md.split_once('\n')) {
            (Some((a, b)), _) => format!("{}{name}{}", &md[..a], &md[b..]),
            (None, Some((head, rest))) if head.starts_with("# ") => {
                format!("{head}\n\nname: {name}\n{rest}")
            }
            (None, _) if md.starts_with("# ") => format!("{md}\n\nname: {name}\n"),
            (None, _) => format!("name: {name}\n\n{md}"),
        };
        fs::write(self.dir(p).join("SQUAD.md"), new).map_err(io)?;
        self.commit(&[self.rel(p, "SQUAD.md")], &format!("squad: {p} SQUAD.md"));
        json(obj(vec![
            ("project", Value::str(p)),
            ("name", Value::str(name)),
        ]))
    }

    fn model(&self, req: ModelRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return refused("usage: bin/squad model <project> [<model>|default] [--effort <level>|default] [--runner task|run-task|default] | model <project> --workers <n>");
        }
        self.need_project(p)?;
        let file = format!("{p}/model.json");
        let save =
            |v: &Value| (self.engine.store.write(&file, dumps(v, Some(1)).as_bytes())).map_err(io);
        if let Some(n) = &req.workers {
            if req.model.is_some() || req.effort.is_some() || req.runner.is_some() {
                return refused("usage: bin/squad model <project> --workers <n>");
            }
            let v = whole(Some(&Value::str(n)), WORKERS);
            if v == WORKERS.0 {
                return refused("squad: --workers is a whole number from 1 to 10");
            }
            let mut m = self.model_json(p);
            if !matches!(m, Value::Obj(_)) {
                m = Value::Obj(Vec::new());
            }
            m.set("workers", Value::int(v));
            save(&m)?;
            let mut out = vec![("project", Value::str(p))];
            out.extend(self.pick(p));
            out.push(("workers", Value::int(v)));
            return json(obj(out));
        }
        let asked = [&req.model, &req.effort, &req.runner];
        if asked.iter().all(|a| a.is_none()) {
            let mut out = vec![("project", Value::str(p))];
            out.extend(self.pick(p));
            out.push(("workers", Value::int(project_cap(&self.engine, p))));
            return json(obj(out));
        }
        fn keep(v: &Option<String>) -> Option<&str> {
            v.as_deref().filter(|v| *v != "default")
        }
        if let Some(m) = keep(&req.model) {
            let ok = |c: char| c.is_ascii_alphanumeric() || "._:[]-".contains(c);
            if m.len() > 64
                || !m.starts_with(|c: char| c.is_ascii_alphanumeric())
                || !m.chars().all(ok)
            {
                return refused(format!("squad: model '{m}' is not a model name or alias"));
            }
        }
        if keep(&req.effort).is_some_and(|e| !EFFORTS.contains(&e)) {
            return refused(format!(
                "squad: effort is one of {} or default",
                EFFORTS.join(", ")
            ));
        }
        if keep(&req.runner).is_some_and(|r| !RUNNERS.contains(&r)) {
            return refused(format!(
                "squad: runner is one of {} or default",
                RUNNERS.join(", ")
            ));
        }
        let new: Vec<(&str, Value)> = self
            .pick(p)
            .into_iter()
            .zip(asked)
            .map(|((k, now), v)| match v.as_deref() {
                None => (k, now),
                Some("default") => (k, Value::Null),
                Some(v) => (k, Value::str(v)),
            })
            .collect();
        let mut saved: Vec<(&str, Value)> =
            new.iter().filter(|(_, v)| v.truthy()).cloned().collect();
        if let Some(w) = self.model_json(p).get("workers") {
            saved.push(("workers", w.clone()));
        }
        save(&obj(saved))?;
        let mut out = vec![("project", Value::str(p))];
        out.extend(new);
        json(obj(out))
    }

    fn archive(&self, req: ArchiveRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return refused("usage: bin/squad rename <project> <name> | archive <project> | unarchive <project>");
        }
        self.owned_channel(p, "archiving")?;
        let marker = self.read(p, "lead-session").trim().to_string();
        if !marker.is_empty() {
            return refused(format!(
                "squad: #{p} is led from your Claude Code session {marker}: type `/squad stop` there first; nothing stopped or moved"
            ));
        }
        let mut out = self.stop_lead(p);
        if self.has(p, "lead.id") {
            return refused(format!(
                "squad: the lead did not stop, nothing else stopped or moved: {}",
                out.join("; ")
            ));
        }
        out.extend(self.stop_all(p)?);
        let c = fence::read(&self.engine.store, &format!("{p}/coordinator.json"));
        if let Some(s) = c
            .get("session")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            if !c.get("ended").is_some_and(Value::truthy) {
                let _ = self.ops.stop_session(s);
                out.push(format!("stopped the coordinator {s}"));
            }
        }
        let watcher = self.read(p, "watch.pid").trim().parse::<i64>().ok();
        if watcher.is_some_and(|pid| runs(pid, "watch", p) && term(pid)) {
            out.push("stopped the watcher".into());
        }
        let archive = self.state().join(".archive");
        let mut to = archive.join(format!("{p}-{}", local("+%F")));
        if to.exists() {
            to = archive.join(format!("{p}-{}-{}", local("+%F"), local("+%H%M%S")));
        }
        fs::create_dir_all(&archive).map_err(io)?;
        fs::rename(self.dir(p), &to).map_err(io)?;
        self.commit(
            &[format!("{STATE_DIR}/{p}")],
            &format!("squad: archive {p}"),
        );
        let shown = to
            .strip_prefix(&self.ops.root)
            .unwrap_or(&to)
            .to_string_lossy()
            .into_owned();
        json(obj(vec![
            ("project", Value::str(p)),
            ("archived", Value::str(&shown)),
            (
                "stopped",
                Value::Arr(out.iter().map(|s| Value::str(s)).collect()),
            ),
        ]))
    }

    fn channel(&self, req: ChannelRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("channel");
        }
        let instruction = req.instruction.trim();
        let exists = self.has(p, "SQUAD.md");
        if instruction.starts_with("--") {
            return refused(format!(
                "squad: channel: unknown option {}",
                instruction.split(' ').next().unwrap_or("")
            ));
        }
        if exists && instruction.is_empty() && req.responder.is_none() {
            return self.channel_settings(p);
        }
        if self.ops.actor() != "owner" {
            return refused("squad: a channel is the owner's to open: run bin/squad channel from their terminal or Cockpit");
        }
        let responder = match req.responder.as_deref() {
            None => None,
            Some("none" | "-") if exists => Some(None),
            Some(r) if slug(r, 61) && r != p && self.has(r, "SQUAD.md") => {
                if lead_repos(&self.read(r, "SQUAD.md")).is_empty() {
                    return refused(format!(
                        "squad: --responder #{r} is not a project with a lead"
                    ));
                }
                Some(Some(r))
            }
            Some(r) => {
                return refused(format!(
                    "squad: --responder: no project {r} to answer for #{p}"
                ))
            }
        };
        if exists {
            if !instruction.is_empty() {
                return refused(format!("squad: #{p} exists"));
            }
            let md = self.read(p, "SQUAD.md"); // ponytail: read before the lock; two owner edits at once keep the later one.
            let Some((head, rest)) = md.split_once("channel: free\n") else {
                return refused(format!("squad: #{p} is not a channel"));
            };
            let rest = match rest.strip_prefix("responder:") {
                Some(r) => r.split_once('\n').map_or("", |(_, tail)| tail),
                None => rest,
            };
            let line = responder
                .flatten()
                .map_or(String::new(), |r| format!("responder: {r}\n"));
            let new = format!("{head}channel: free\n{line}{rest}");
            {
                let file = format!("{p}/SQUAD.md");
                let _lock = self.engine.store.lock(&file).map_err(io)?;
                self.engine.store.write(&file, new.as_bytes()).map_err(io)?;
            }
            self.commit(&[self.rel(p, "SQUAD.md")], &format!("squad: {p} SQUAD.md"));
            return self.channel_settings(p);
        }
        if instruction.is_empty() {
            return refused("usage: bin/squad channel <name> [--responder <project>] <the channel's instruction>");
        }
        let d = self.dir(p);
        fs::create_dir_all(&d).map_err(io)?;
        let mut md = fill(CHANNEL_MD, p).replace("{instruction}", instruction);
        if let Some(Some(r)) = responder {
            md = md.replacen(
                "channel: free\n",
                &format!("channel: free\nresponder: {r}\n"),
                1,
            );
        }
        let memory =
            format!("# memory: {p}\n\nDated lines (YYYY-MM-DD: decision or pitfall), under 200.\n");
        fs::write(d.join("memory.md"), memory).map_err(io)?;
        fs::write(d.join("SQUAD.md"), md).map_err(io)?;
        let squad_md = self.rel(p, "SQUAD.md");
        self.commit(
            std::slice::from_ref(&squad_md),
            &format!("squad: {p} SQUAD.md"),
        );
        json(obj(vec![
            ("project", Value::str(p)),
            ("channel", Value::str("free")),
            ("squad_md", Value::str(&squad_md)),
        ]))
    }
}

pub const CAP: usize = 24 * 1024;
const LEAD_LINE: &str = "squad-guard: this session is the lead of";
const LEAD_MD_HEAD: &str = "LEAD.md, the owner's focus, style and priorities for this lead. It never overrides what code and hooks enforce: merging, the worker cap, hold_paths.";
const REDACTED: &str = "[secret removed]";
const NO_TARGET: &str = "(the file the change would edit)";
const NO_DIFF: &str = "(the exact change; the owner approves this text)\n";

fn proposal(title: &str, author: &str, target: &str, diff: &str) -> String {
    format!("# {title}\n\ntarget: {target}\nauthor: {author}\n\n## Что\n\n(the change, in the owner's words: what will be different)\n\n## Почему\n\n(the case it fixes: the run, the finding or the refusal, with links)\n\n## Дифф\n\n```diff\n{diff}```\n")
}
const BLOCK: [&str; 4] = [">", "|", ">-", "|-"];

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub source: &'static str,
    pub path: Option<String>,
    pub text: String,
}

// ponytail: no timeout on `git show`; a local HEAD read does not hang.
pub fn head_text(root: &Path, rel: &str) -> Option<String> {
    let o = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", &format!("HEAD:./{rel}")])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    o.status.success().then(|| universal(&o.stdout))
}

fn disk(f: &Path) -> Option<String> {
    f.is_file()
        .then(|| fs::read(f).ok())
        .flatten()
        .map(|b| universal(&b))
}

fn universal(b: &[u8]) -> String {
    String::from_utf8_lossy(b)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn skill_line(md: &str) -> Option<&str> {
    md.split('\n').find_map(|l| {
        let v = l.strip_prefix("skill:")?.trim_start_matches([' ', '\t']);
        let v = &v[..v.find(char::is_whitespace).unwrap_or(v.len())];
        (!v.is_empty()).then_some(v)
    })
}

pub fn context(root: &Path, project: &str, today: &str) -> Vec<Part> {
    let rel = format!("{STATE_DIR}/{project}");
    let md_rel = format!("{rel}/SQUAD.md");
    let mut parts = vec![Part {
        source: "lead-line",
        path: None,
        text: format!("{LEAD_LINE} {project}."),
    }];
    let md = head_text(root, &md_rel).or_else(|| disk(&root.join(&md_rel)));
    if let Some(md) = md.filter(|m| !m.is_empty()) {
        let skill = skill_line(&md).and_then(|s| root.join(s).canonicalize().ok());
        parts.push(Part {
            source: "SQUAD.md",
            path: Some(md_rel),
            text: md.clone(),
        });
        if let (Some(skill), Ok(top)) = (skill, root.canonicalize()) {
            if let (Ok(inside), Some(text)) = (skill.strip_prefix(&top), disk(&skill)) {
                if skill != top {
                    parts.push(Part {
                        source: "skill",
                        path: Some(inside.to_string_lossy().into_owned()),
                        text,
                    });
                }
            }
        }
    }
    let lead_rel = format!("{rel}/LEAD.md");
    if let Some(lead) = head_text(root, &lead_rel).filter(|t| !t.is_empty()) {
        parts.push(Part {
            source: "LEAD.md",
            path: Some(lead_rel),
            text: format!("{LEAD_MD_HEAD}\n\n{lead}"),
        });
    }
    let mem = root.join(&rel).join("memory.md");
    if let Some(raw) = disk(&mem) {
        let text = clean_memory(&raw, today);
        if text != raw {
            let tmp = mem.with_extension(format!("{}.tmp", std::process::id()));
            if fs::write(&tmp, &text).is_ok() {
                let _ = fs::rename(&tmp, &mem);
            }
        }
        parts.push(Part {
            source: "memory.md",
            path: Some(format!("{rel}/memory.md")),
            text,
        });
    }
    parts
}

pub fn capped(parts: Vec<Part>) -> Vec<Part> {
    let (mut out, mut left) = (Vec::new(), CAP);
    for p in parts {
        left = left.saturating_sub(if out.is_empty() { 0 } else { 2 });
        if left == 0 {
            break;
        }
        let text: String = p.text.chars().take(left).collect();
        left -= text.chars().count();
        out.push(Part { text, ..p });
    }
    out
}

pub fn parts_json(parts: &[Part]) -> Value {
    Value::Arr(
        parts
            .iter()
            .map(|p| {
                Value::Obj(vec![
                    ("source".into(), Value::str(p.source)),
                    (
                        "path".into(),
                        p.path.as_deref().map_or(Value::Null, Value::str),
                    ),
                    ("text".into(), Value::str(&p.text)),
                ])
            })
            .collect(),
    )
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn expired(line: &str, today: &str) -> bool {
    let l = line.strip_suffix('\n').unwrap_or(line);
    let l = l.trim_end_matches(|c| !word(c));
    let Some(cut) = l.len().checked_sub(10).filter(|i| l.is_char_boundary(*i)) else {
        return false;
    };
    let (head, date) = l.split_at(cut);
    let shape = date.bytes().enumerate().all(|(i, b)| {
        if i == 4 || i == 7 {
            b == b'-'
        } else {
            b.is_ascii_digit()
        }
    });
    let Some(before) = head.strip_suffix("until ") else {
        return false;
    };
    shape && !before.chars().next_back().is_some_and(word) && date < today
}

pub fn clean_memory(text: &str, today: &str) -> String {
    let kept: String = text
        .split_inclusive('\n')
        .filter(|l| !expired(l, today))
        .collect();
    SECRETS
        .iter()
        .fold(kept, |t, (m, after)| redact(&t, *m, *after))
}

type Matcher = fn(&str) -> Option<usize>;

#[derive(Clone, Copy)]
enum After {
    NonWord,
    NonDigit,
    Any,
}

fn redact(text: &str, m: Matcher, after: After) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut i, mut prev) = (0, None::<char>);
    while i < text.len() {
        let open = match after {
            After::NonWord => !prev.is_some_and(word),
            After::NonDigit => !prev.is_some_and(|c| c.is_ascii_digit()),
            After::Any => true,
        };
        if let Some(n) = open.then(|| m(&text[i..])).flatten() {
            out.push_str(REDACTED);
            prev = text[..i + n].chars().next_back();
            i += n;
        } else {
            let c = text[i..].chars().next().unwrap();
            out.push(c);
            prev = Some(c);
            i += c.len_utf8();
        }
    }
    out
}

fn run(s: &str, ok: impl Fn(char) -> bool) -> usize {
    s.find(|c| !ok(c)).unwrap_or(s.len())
}

fn alnum(c: char) -> bool {
    c.is_ascii_alphanumeric()
}

fn dash_word(c: char) -> bool {
    alnum(c) || c == '_' || c == '-'
}

fn prefixed(s: &str, prefixes: &[&str], ok: fn(char) -> bool, min: usize) -> Option<usize> {
    let p = prefixes.iter().find(|p| s.starts_with(**p))?;
    let n = run(&s[p.len()..], ok);
    (s[p.len()..p.len() + n].chars().count() >= min).then_some(p.len() + n)
}

fn telegram(s: &str) -> Option<usize> {
    let d = run(s, |c| c.is_ascii_digit());
    let rest = s[d..].strip_prefix(':')?;
    ((8..=10).contains(&d) && run(rest, dash_word) == 35).then_some(d + 1 + 35)
}

fn aws(s: &str) -> Option<usize> {
    let n = run(s.strip_prefix("AKIA")?, |c| {
        c.is_ascii_digit() || c.is_ascii_uppercase()
    });
    let next = s[4 + n..].chars().next();
    (n == 16 && !next.is_some_and(word)).then_some(20)
}

fn private_key(s: &str) -> Option<usize> {
    let rest = s.strip_prefix("-----BEGIN ")?;
    let n = run(rest, |c| c.is_ascii_uppercase() || c == ' ');
    (rest[..n].ends_with("PRIVATE KEY") && rest[n..].starts_with("-----")).then_some(11 + n + 5)
}

const CREDENTIAL_WORDS: [&str; 15] = [
    "password",
    "passwd",
    "secret",
    "apikey",
    "api_key",
    "api-key",
    "authtoken",
    "auth_token",
    "auth-token",
    "accesstoken",
    "access_token",
    "access-token",
    "privatekey",
    "private_key",
    "private-key",
];

fn credential(s: &str) -> Option<usize> {
    let w = CREDENTIAL_WORDS.iter().find(|w| {
        s.get(..w.len()).is_some_and(|h| h.eq_ignore_ascii_case(w))
            && !s[w.len()..].chars().next().is_some_and(word)
    })?;
    let quote = |c: char| c == '\'' || c == '"';
    let mut i = w.len();
    i += usize::from(s[i..].starts_with(quote));
    i += run(&s[i..], char::is_whitespace);
    i += s[i..].starts_with([':', '=']).then_some(1)?;
    i += run(&s[i..], char::is_whitespace);
    i += s[i..].starts_with(quote).then_some(1)?;
    let n = run(&s[i..], |c| alnum(c) || "+/_=-".contains(c));
    (n >= 16 && s[i + n..].starts_with(quote)).then_some(i + n + 1)
}

const SECRETS: [(Matcher, After); 13] = [
    (telegram, After::NonDigit),
    (|s| prefixed(s, &["sk-"], dash_word, 20), After::NonWord),
    (
        |s| prefixed(s, &["ghp_", "gho_", "ghu_", "ghs_", "ghr_"], alnum, 30),
        After::NonWord,
    ),
    (|s| prefixed(s, &["glpat-"], dash_word, 20), After::NonWord),
    (
        |s| {
            let p = ["xoxa-", "xoxb-", "xoxp-", "xoxr-", "xoxs-"];
            prefixed(s, &p, |c| alnum(c) || c == '-', 10)
        },
        After::NonWord,
    ),
    (aws, After::NonWord),
    (|s| prefixed(s, &["github_pat_"], word, 20), After::NonWord),
    (
        |s| prefixed(s, &["sk_live_", "rk_live_", "whsec_"], alnum, 16),
        After::NonWord,
    ),
    (|s| prefixed(s, &["AIza"], dash_word, 30), After::NonWord),
    (
        |s| prefixed(s, &["GOCSPX-"], |c| word(c) || c == '-', 16),
        After::NonWord,
    ),
    (|s| prefixed(s, &["npm_"], alnum, 30), After::NonWord),
    (private_key, After::Any),
    (credential, After::NonWord),
];

pub fn md_slug(slug: &str) -> Option<&'static str> {
    ["lead", "squad"].into_iter().find(|k| {
        slug.strip_prefix(*k)
            .and_then(|r| r.strip_prefix("-md-"))
            .is_some_and(|r| squad_core::slug(r, usize::MAX))
    })
}

fn range(start: usize, stop: usize) -> String {
    match stop - start {
        1 => format!("{}", start + 1),
        0 => format!("{start},0"),
        n => format!("{},{n}", start + 1),
    }
}

// ponytail: one hunk from the first to the last changed line, lines split on \n only; difflib may make several.
pub fn unified_diff(rel: &str, old: Option<&str>, new: &str) -> String {
    let new = format!("{}\n", new.trim_end_matches('\n'));
    let a: Vec<&str> = old.unwrap_or("").split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    if a == b {
        return String::new();
    }
    let p = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let s = a[p..]
        .iter()
        .rev()
        .zip(b[p..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (la, lb, start) = (a.len(), b.len(), p.saturating_sub(3));
    let (ea, eb) = (la - s + s.min(3), lb - s + s.min(3));
    let from = old.map_or("/dev/null".to_string(), |_| format!("a/{rel}"));
    let mut lines = vec![
        format!("--- {from}\n"),
        format!("+++ b/{rel}\n"),
        format!("@@ -{} +{} @@\n", range(start, ea), range(start, eb)),
    ];
    lines.extend(a[start..p].iter().map(|l| format!(" {l}")));
    lines.extend(a[p..la - s].iter().map(|l| format!("-{l}")));
    lines.extend(b[p..lb - s].iter().map(|l| format!("+{l}")));
    lines.extend(a[la - s..ea].iter().map(|l| format!(" {l}")));
    lines
        .into_iter()
        .map(|l| {
            if l.ends_with('\n') {
                l
            } else {
                format!("{l}\n\\ No newline at end of file\n")
            }
        })
        .collect()
}

pub struct Proposed {
    pub rel: String,
    pub note: Option<String>,
}

pub struct Proposal<'a> {
    pub repo: &'a str,
    pub slug: &'a str,
    pub title: &'a str,
    pub text: Option<&'a str>,
    pub date: &'a str,
    pub author: &'a str,
}

pub fn propose(root: &Path, p: &Proposal) -> Result<Proposed, String> {
    let (repo, slug) = (p.repo, p.slug);
    if !squad_core::slug(repo, 61) {
        return Err("squad: the repo is a project name, like `cockpit`".into());
    }
    if !(slug.len() >= 2 && squad_core::slug(slug, 61)) {
        return Err("squad: the slug is kebab-case, like `risk-of-docs-only`".into());
    }
    let mut diff = None;
    if let Some(kind) = md_slug(slug) {
        let name = format!("{}.md", kind.to_uppercase());
        let rel = format!("{STATE_DIR}/{repo}/{name}");
        if !root.join(format!("{STATE_DIR}/{repo}/SQUAD.md")).is_file() {
            return Err(format!(
                "squad: no project {repo}: start it with /squad {repo} or bin/squad start {repo}"
            ));
        }
        let new = p.text.unwrap_or("");
        if new.trim().is_empty() {
            return Err(format!(
                "squad: a {kind}-md proposal takes the whole new {name} text on stdin"
            ));
        }
        if new.contains("```") {
            return Err(format!(
                "squad: the {name} text holds a ``` fence, where the proposal's diff block would end"
            ));
        }
        let old = head_text(root, &rel).or_else(|| disk(&root.join(&rel)));
        let d = unified_diff(&rel, old.as_deref(), new);
        if d.is_empty() {
            return Err(format!("squad: {rel} at HEAD already says that"));
        }
        if d.contains("```") {
            return Err(format!(
                "squad: {rel} at HEAD holds a ``` fence near the change, where the proposal's diff block would end"
            ));
        }
        diff = Some((rel, d));
    }
    let rel = format!("{STATE_DIR}/{repo}/proposals/{}-{slug}.md", p.date);
    let f = root.join(&rel);
    let made = f.parent().map_or(Ok(()), fs::create_dir_all);
    made.map_err(|e| format!("squad: {rel}: {e}"))?;
    let (target, d) = diff
        .as_ref()
        .map_or((NO_TARGET, NO_DIFF), |(t, d)| (t.as_str(), d.as_str()));
    let opened = fs::OpenOptions::new().write(true).create_new(true).open(&f);
    let mut file = opened.map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("squad: {rel} exists; pick another slug"),
        _ => format!("squad: {rel}: {e}"),
    })?;
    let text = proposal(p.title, p.author, target, d);
    file.write_all(text.as_bytes())
        .map_err(|e| format!("squad: {rel}: {e}"))?;
    let note = diff.is_none().then(|| {
        format!("squad: fill target:, Что, Почему and the diff in {rel}; the owner sees it only once the diff is filled")
    });
    Ok(Proposed { rel, note })
}

fn unquote(v: &str) -> String {
    let v = v.trim();
    for q in ['"', '\''] {
        if v.len() >= 2 && v.starts_with(q) && v.ends_with(q) {
            return v[1..v.len() - 1].to_string();
        }
    }
    v.to_string()
}

fn front(text: &str) -> (Vec<(String, String)>, &str) {
    let Some((head, body)) = text.strip_prefix("---\n").and_then(|r| {
        r.split_once("\n---\n")
            .or_else(|| r.strip_suffix("\n---").map(|h| (h, "")))
    }) else {
        return (Vec::new(), text);
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for l in head.lines() {
        let more = l.starts_with([' ', '\t']);
        match (l.split_once(':'), out.last_mut()) {
            (Some((k, v)), _) if !more => out.push((k.trim().into(), v.trim().into())),
            (_, Some(last)) if more && BLOCK.contains(&last.1.as_str()) => last.1 = l.trim().into(),
            (_, Some(last)) if more => last.1 = format!("{} {}", last.1, l.trim()),
            _ => {}
        }
    }
    let fields = out.into_iter().map(|(k, v)| (k, unquote(&v))).collect();
    (fields, body)
}

fn fm_field<'a>(fm: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fm.iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .filter(|v| !v.is_empty() && !BLOCK.contains(v))
}

fn md_files(d: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(d) else { return };
    let mut es: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    es.sort();
    for e in es {
        if fs::symlink_metadata(&e).is_ok_and(|m| m.is_dir()) {
            md_files(&e, out);
        } else if e.extension().is_some_and(|x| x == "md") {
            out.push(e);
        }
    }
}

fn command(name: String, text: &str, source: &str) -> Value {
    let (fm, body) = front(text);
    let first = body
        .lines()
        .map(|l| l.trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let said = fm_field(&fm, "description").unwrap_or(first);
    Value::Obj(vec![
        ("name".into(), Value::Str(name)),
        ("description".into(), Value::str(said)),
        (
            "argument_hint".into(),
            Value::str(fm_field(&fm, "argument-hint").unwrap_or("")),
        ),
        ("source".into(), Value::str(source)),
    ])
}

// ponytail: the project's and the user's skill and command folders only; plugin commands are left out.
pub fn commands(project: &Path, user: &Path) -> Value {
    let mut out: Vec<(String, Value)> = Vec::new();
    for (d, source) in [(project, "project"), (user, "user")] {
        let mut skills: Vec<PathBuf> = fs::read_dir(d.join("skills"))
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        skills.sort();
        for dir in skills {
            let Some(text) = disk(&dir.join("SKILL.md")) else {
                continue;
            };
            let base = dir.file_name().unwrap_or_default().to_string_lossy();
            let name = fm_field(&front(&text).0, "name").map_or(base.into_owned(), String::from);
            out.push((name.clone(), command(name, &text, source)));
        }
        let mut files = Vec::new();
        md_files(&d.join("commands"), &mut files);
        for f in files {
            let Ok(rel) = f.strip_prefix(d.join("commands")) else {
                continue;
            };
            let name = rel.with_extension("").to_string_lossy().replace('/', ":");
            let text = disk(&f).unwrap_or_default();
            out.push((name.clone(), command(name, &text, source)));
        }
    }
    let mut seen = Vec::new();
    out.retain(|(n, _)| {
        let new = !seen.contains(n);
        seen.push(n.clone());
        new
    });
    Value::Arr(out.into_iter().map(|(_, v)| v).collect())
}

#[cfg(test)]
mod tests {
    use super::name_span;

    #[test]
    fn name_span_finds_the_name_after_the_heading_or_at_the_top() {
        let md = "# squad: p\n\nname:  Old\nrepos: a\n";
        assert_eq!(name_span(md).map(|(a, b)| &md[a..b]), Some("Old"));
        assert_eq!(name_span("name: X"), Some((6, 7)));
        assert_eq!(name_span("# squad: p\n\nrepos: a\nname: no\n"), None);
    }
}

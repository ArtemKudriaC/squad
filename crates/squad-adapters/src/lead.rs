use crate::board::{self, runs};
use crate::ops::SystemOps;
use crate::{
    home, term, AdapterForge, CommandLaunch, FileStore, SystemClock, SystemLoad, FORGE_TIMEOUT,
    STATE_DIR,
};
use squad_core::api::*;
use squad_core::cmds::Ops;
use squad_core::config::Machine;
use squad_core::fence;
use squad_core::json::{dumps, Value};
use squad_core::queue::{whole, Host};
use squad_core::status::{lead_repos, project_cap};
use squad_core::{iso, slug, Clock, Engine, Store};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SQUAD_MD: &str = "# squad: {p}\n\nrepos: {repos}\nskill: .claude/skills/squad-lead/SKILL.md\n\nYou are the squad lead of {p}. squad-guard puts the skill named above into every turn; it is how you work.\n";
const CHANNEL_MD: &str = "# squad: {p}\n\nchannel: free\n\n{instruction}\n";
const START: &str = "You are squad-{p}. SQUAD.md, the skill it names and memory.md in .claude/squad/{p}/ come with every turn; read them now, then wait for the owner's tasks with a Monitor on `bin/squad wait {p}`.";
const PARTNER: &str = "You are the partner of the channel #{p}. SQUAD.md in .claude/squad/{p}/ holds the channel's instruction and comes with every turn. Run `bin/squad inbox {p}`, answer each message in its thread with `bin/squad post {p} <thread> \"<reply>\"`, then wait with a Monitor on `bin/squad wait {p}`.";
const REVIVE: &str = "You are squad-{p}, back after a restart; this session holds your earlier conversation. Re-read LEAD.md and memory.md in .claude/squad/{p}/, run `bin/squad inbox {p}` and `bin/squad status {p}`, run each interrupted worker again once with `bin/squad run {p} <key>`, then wait with a Monitor on `bin/squad wait {p}`.";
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
        // ponytail: Python's revive marks dead workers interrupted at once; here the watcher's lease reap (Engine::reap) requeues them once their lease runs out.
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

    fn stop_lead(&self, p: &str) -> Vec<String> {
        let sid = self.read(p, "lead.id").trim().to_string();
        if !self.has(p, "lead.id") {
            return Vec::new();
        }
        match self.ops.stop_session(&sid) {
            Ok(()) => {
                let d = self.dir(p);
                let _ = fs::rename(d.join("lead.id"), d.join("lead.stopping"));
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

fn claude() -> String {
    std::env::var("SQUAD_CLAUDE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claude".into())
}

fn transcript_id(sid: &str) -> Option<String> {
    let projects = home()?.join(".claude/projects");
    let mut found: Vec<(f64, String)> = fs::read_dir(projects)
        .ok()?
        .flatten()
        .flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten())
        .filter_map(|f| {
            let name = f.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".jsonl")?.to_string();
            stem.starts_with(sid)
                .then(|| (board::mtime(&f.path()), stem))
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.pop().map(|(_, stem)| stem)
}

fn usage<T>(cmd: &str) -> Result<T, ApiError> {
    refused(format!("usage: bin/squad {cmd} <project> ..."))
}

impl Api for Lead {
    fn start(&self, req: StartRequest) -> Answer {
        let p = req.project.as_str();
        if !slug(p, 61) {
            return usage("start");
        }
        self.ensure_project(p, &req.repos)?;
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
        if self.ops.actor() != "owner" {
            return refused("squad: a channel is the owner's to open: run bin/squad channel from their terminal or Cockpit");
        }
        let instruction = req.instruction.trim();
        if instruction.is_empty() {
            return refused("usage: bin/squad channel <name> <the channel's instruction>");
        }
        if self.has(p, "SQUAD.md") {
            return refused(format!("squad: #{p} exists"));
        }
        let d = self.dir(p);
        fs::create_dir_all(&d).map_err(io)?;
        let md = fill(CHANNEL_MD, p).replace("{instruction}", instruction);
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

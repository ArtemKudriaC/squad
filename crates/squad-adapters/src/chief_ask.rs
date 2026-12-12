//! The chief's conversation on this machine: the read-only digest the agent is shown, the agent launch
//! (the same `SQUAD_CLAUDE` the lead uses), and the hand-off of a sent draft to `squad tell`.

use crate::board::{leads, leads_text};
use crate::desk::SystemDesk;
use crate::ops::SystemOps;
use crate::{AdapterForge, FORGE_TIMEOUT};
use squad_core::chief_talk::{neutral, plain, Attached, MAX_FILES_BYTES, MAX_FILE_BYTES};
use squad_core::cmds::Ops;
use squad_core::config::ChiefTalk;
use squad_core::feed::needs_you_text;
use squad_core::journal::first_line;
use squad_core::json::Value;
use squad_core::{Clock, Engine, Store};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const HEADS: usize = 3;

fn word<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// Status, queue, needs-you and the newest thread of each lead, as plain text.
pub fn digest<S: Store, C: Clock>(
    e: &Engine<S, C>,
    root: &Path,
    state: &Path,
) -> io::Result<String> {
    let ls = leads(e, root, state)?;
    let ops = SystemOps {
        root: root.to_path_buf(),
        state: state.to_path_buf(),
    };
    let desk = SystemDesk {
        ops: SystemOps {
            root: root.to_path_buf(),
            state: state.to_path_buf(),
        },
        forge: AdapterForge {
            root: root.to_path_buf(),
            command: None,
            timeout: FORGE_TIMEOUT,
        },
    };
    let mut out = vec![
        "status:".to_string(),
        leads_text(e, &ls),
        "queue:".to_string(),
        e.queue_text(&e.owner_queue(false, false, &desk, &ops)),
        "needs-you:".to_string(),
        needs_you_text(&e.needs_you()?),
    ];
    if let Some(Value::Arr(rows)) = ls.get("leads") {
        for p in rows.iter().map(|r| word(r, "project")) {
            let rows = e.thread_rows(p)?;
            if rows.is_empty() {
                continue;
            }
            out.push(format!("threads of {p}:"));
            for t in rows.iter().take(HEADS) {
                let last = t.get("last").cloned().unwrap_or(Value::Null);
                out.push(format!(
                    "  {} {}: {} (last, {}: {})",
                    word(t, "id"),
                    if t.get("resolved").is_some_and(Value::truthy) {
                        "resolved"
                    } else {
                        "open"
                    },
                    word(t, "title"),
                    word(&last, "actor"),
                    first_line(word(&last, "text"), 160)
                ));
            }
        }
    }
    Ok(out.join("\n"))
}

/// The agent's flags: the digest is in the prompt, so it gets no tools, no MCP servers, no skills or slash
/// commands, no settings files and no saved session. The prompt goes in on stdin.
pub const AGENT_ARGS: [&str; 12] = [
    "-p",
    "--permission-mode",
    "plan",
    "--tools",
    "",
    "--strict-mcp-config",
    "--mcp-config",
    "{\"mcpServers\":{}}",
    "--disable-slash-commands",
    "--setting-sources",
    "",
    "--no-session-persistence",
];
const DRAIN: Duration = Duration::from_secs(2);

/// One agent run in an empty folder, in its own process group. Returns what it printed.
pub fn ask_agent(prompt: &str, timeout_seconds: u32) -> Result<String, String> {
    let claude = std::env::var("SQUAD_CLAUDE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claude".into());
    let cwd = private_folder().map_err(|e| format!("squad: chief: {e}"))?;
    let ran = run_group(
        &claude,
        &cwd,
        prompt,
        Duration::from_secs(timeout_seconds.into()),
    );
    let _ = std::fs::remove_dir_all(&cwd);
    ran.map_err(|e| format!("squad: chief: {claude}: {e}"))
}

fn private_folder() -> io::Result<std::path::PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let mut bytes = [0u8; 8];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let name: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let dir = std::env::temp_dir().join(format!("squad-chief-{name}"));
    std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
    Ok(dir)
}

fn run_group(claude: &str, cwd: &Path, prompt: &str, timeout: Duration) -> Result<String, String> {
    let mut child = Command::new(claude)
        .args(AGENT_ARGS)
        .current_dir(cwd)
        .env_remove("SQUAD_ROLE")
        .env_remove("SQUAD_KEY")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| format!("did not start: {e}"))?;
    let group = |pid: u32| {
        if let Ok(pid) = i32::try_from(pid) {
            unsafe { crate::kill(-pid, 9) };
        }
    };
    let (mut stdin, mut stdout) = (child.stdin.take(), child.stdout.take());
    let text = prompt.to_string();
    std::thread::spawn(move || {
        if let Some(mut w) = stdin.take() {
            let _ = w.write_all(text.as_bytes());
        }
    });
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        if let Some(r) = stdout.as_mut() {
            let _ = r.read_to_end(&mut out);
        }
        let _ = tx.send(out);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                group(child.id());
                let _ = child.wait();
                return Err("gave no answer in time".into());
            }
        }
    };
    // a grandchild that kept the pipe open dies with the group; the read is bounded either way
    group(child.id());
    let out = rx.recv_timeout(DRAIN).map_err(|_| "left its output open")?;
    if !status.success() {
        return Err(format!("exited with {status}"));
    }
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// True when an agent runs this process (Claude Code's variables, or a `claude` ancestor): the owner sends.
pub fn caller_is_agent(root: &Path, state: &Path) -> bool {
    SystemOps {
        root: root.to_path_buf(),
        state: state.to_path_buf(),
    }
    .agent()
}

pub fn actor(root: &Path, state: &Path) -> String {
    SystemOps {
        root: root.to_path_buf(),
        state: state.to_path_buf(),
    }
    .actor()
}

pub enum Told {
    /// `tell` exited non-zero or never started: nothing reached the lead.
    Failed(String),
    /// `tell` was killed or could not be waited on: the lead may have the line.
    Unknown(String),
}

/// Sends through `squad tell`, so the draft takes the same path as the owner's own line.
pub fn tell(root: &Path, project: &str, words: &str) -> Result<(), Told> {
    let exe = std::env::current_exe().map_err(|e| Told::Failed(e.to_string()))?;
    let out = Command::new(exe)
        .args(["tell", project, words])
        .env("SQUAD_ROOT", root)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| Told::Unknown(format!("squad: chief: tell {project}: {e}")))?;
    // exit 3 means the line is queued but no lead is listening yet
    match out.status.code() {
        Some(0 | 3) => Ok(()),
        Some(_) => Err(Told::Failed(format!(
            "squad: chief: tell {project} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))),
        None => Err(Told::Unknown(format!(
            "squad: chief: tell {project} was killed ({}); the lead may have the line",
            out.status
        ))),
    }
}

/// The one heartbeat run at a time: a second `squad chief wake` finds this held and stops.
pub fn wake_lock(state: &Path) -> io::Result<Option<std::fs::File>> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    let dir = state.join("chief");
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    let f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(dir.join("wake.run.lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Called by a watch pass: when `spec.chief.wakeMinutes` is set and the last heartbeat is older, notes the start and
/// spawns `squad chief wake` detached. The pass never waits for it. Returns whether it started one.
pub fn heartbeat<S: Store, C: Clock>(e: &Engine<S, C>, root: &Path, cfg: &ChiefTalk) -> bool {
    if !cfg.enabled || cfg.wake_minutes == 0 {
        return false;
    }
    let every = f64::from(cfg.wake_minutes);
    if e.chief_check().is_err() || !e.chief_wake_claim(every).unwrap_or(false) {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    Command::new(exe)
        .args(["chief", "wake"])
        .env("SQUAD_ROOT", root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .is_ok()
}

/// Sends a claimed draft through `squad tell`; the caller has already refused an agent.
pub fn send<S: Store, C: Clock>(e: &Engine<S, C>, root: &Path, id: &str) -> Result<Value, String> {
    let draft = e.chief_claim(id).map_err(|e| e.to_string())?;
    let to = word(&draft, "project");
    match tell(root, to, word(&draft, "text")) {
        Ok(()) => Ok(draft),
        Err(Told::Failed(why)) => {
            let _ = e.chief_release(id);
            Err(why)
        }
        Err(Told::Unknown(why)) => {
            let _ = e.chief_unknown(id, &why);
            Err(format!(
                "{why}\nsquad: chief: draft {id} is now unknown and will not be sent again"
            ))
        }
    }
}

/// One agent turn (`ask` or `wake`): digest, prompt, agent, stored turn. Returns the `--json` value.
pub fn turn<S: Store, C: Clock>(
    e: &Engine<S, C>,
    root: &Path,
    kind: &str,
    question: &str,
    files: &[Attached],
    cfg: &ChiefTalk,
) -> Result<Value, String> {
    use squad_core::chief_talk::{parse_reply, prompt, HISTORY};
    e.chief_check().map_err(|e| e.to_string())?;
    let digest =
        digest(e, root, &root.join(crate::STATE_DIR)).map_err(|e| format!("squad: chief: {e}"))?;
    let text = prompt(
        &digest,
        &e.chief_notes(cfg.memory),
        &e.chief_turns(HISTORY),
        question,
        files,
    );
    let mut reply = parse_reply(&ask_agent(&text, cfg.timeout_seconds)?);
    if !cfg.memory {
        reply.remember.clear();
    }
    let stored = if kind == "wake" {
        "(heartbeat)"
    } else {
        question
    };
    e.chief_record_with(kind, stored, files, &reply)
        .map_err(|e| format!("squad: chief: {e}"))
}

pub fn attachments(paths: &[String]) -> Result<Vec<Attached>, String> {
    let (mut out, mut total) = (Vec::new(), 0);
    for path in paths {
        let name = Path::new(path)
            .file_name()
            .map_or(path.clone(), |n| n.to_string_lossy().into_owned());
        let meta = std::fs::metadata(path)
            .ok()
            .filter(std::fs::Metadata::is_file)
            .ok_or_else(|| format!("squad: chief: no file {path}"))?;
        if meta.len() > MAX_FILE_BYTES as u64 {
            return Err(format!(
                "squad: chief: {name} is over {} KB; attach the part that matters",
                MAX_FILE_BYTES / 1024
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| format!("squad: chief: {path}: {e}"))?;
        let text = String::from_utf8(bytes)
            .map_err(|_| format!("squad: chief: {name} is not text; the chief reads text only"))?;
        if text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err(format!(
                "squad: chief: {name} holds control characters; attach plain text"
            ));
        }
        let kinds = crate::secrets::secret_kinds(&neutral(&plain(&text)));
        if !kinds.is_empty() {
            return Err(format!(
                "squad: chief: {name} holds a secret ({}); attach it without the value",
                kinds.join(", ")
            ));
        }
        total += text.len();
        if total > MAX_FILES_BYTES {
            return Err(format!(
                "squad: chief: {name} takes the files over {} KB in all; attach less",
                MAX_FILES_BYTES / 1024
            ));
        }
        out.push(Attached { name, text });
    }
    Ok(out)
}

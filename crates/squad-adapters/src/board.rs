use crate::{home, pid_alive, wall_now, STATE_DIR};
use squad_core::fence;
use squad_core::journal::get_or_null;
use squad_core::json::{parse, py_str, Value};
use squad_core::queue::MACHINE_CAP;
use squad_core::result::ENDS;
use squad_core::status::{channel_name, lead_repos, project_cap, waiting};
use squad_core::{iso, Clock, Engine, Store};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

pub const LISTEN_GRACE_SEC: f64 = 60.0;
pub const AGENTS_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSCRIPT_TAIL: usize = 65536;
pub const REVIVE_JOB: &str = "squad-revive";
const LOGIN_HINT: &str = ", login expired: claude /login, then bin/squad revive";

fn liveness(v: &Value, none: &str) -> String {
    match v {
        Value::Bool(true) => "alive",
        Value::Bool(false) => "gone",
        _ => none,
    }
    .to_string()
}

fn end_of(w: &Value) -> &str {
    w.get("status").and_then(Value::as_str).unwrap_or("")
}

pub fn status_text(st: &Value) -> String {
    let head = match st.get("lead") {
        Some(ld @ Value::Obj(_)) => {
            let state = if ld.get("asleep").is_some_and(Value::truthy) {
                "asleep".to_string()
            } else {
                liveness(&get_or_null(ld, "alive"), "unknown")
            };
            let login = if ld.get("login").is_some_and(Value::truthy) {
                LOGIN_HINT
            } else {
                ""
            };
            let (sid, kind) = (get_or_null(ld, "session"), get_or_null(ld, "kind"));
            format!("lead: {} {}, {state}{login}", py_str(&sid), py_str(&kind))
        }
        _ => "lead: none".to_string(),
    };
    let workers = match st.get("workers") {
        Some(Value::Arr(ws)) => ws.as_slice(),
        _ => &[],
    };
    let line = |w: &Value| {
        let why = ["mr_url", "reason"]
            .iter()
            .find_map(|k| w.get(k).filter(|v| v.truthy()))
            .map_or(String::new(), py_str);
        let (key, status) = (get_or_null(w, "key"), get_or_null(w, "status"));
        let label = match w.get("outcome_label").and_then(Value::as_str) {
            Some(l) => format!(" [{l}]"),
            None => String::new(),
        };
        format!("{}: {}{label} {why}", py_str(&key), py_str(&status))
            .trim_end()
            .to_string()
    };
    let mut rows: Vec<String> = workers
        .iter()
        .filter(|w| !ENDS.contains(&end_of(w)))
        .map(line)
        .collect();
    for end in ENDS {
        let group: Vec<String> = workers
            .iter()
            .filter(|w| end_of(w) == end)
            .map(line)
            .collect();
        if !group.is_empty() {
            rows.push(format!("{end}:"));
            rows.extend(group);
        }
    }
    let body = if rows.is_empty() {
        "no workers".to_string()
    } else {
        rows.join("\n")
    };
    format!("{head}\n{body}")
}

pub fn mtime(f: &Path) -> f64 {
    fs::metadata(f)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |d| d.as_secs_f64())
}

pub fn listening(state: &Path, p: &str) -> bool {
    let d = state.join(p);
    if d.join("lead.asleep").is_file() {
        return false;
    }
    let grace = std::env::var("SQUAD_LISTEN_GRACE_SEC")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .unwrap_or(LISTEN_GRACE_SEC);
    if wall_now() - mtime(&d.join("listen.last")) < grace {
        return true;
    }
    let Some(pid) = fs::read_to_string(d.join("listen.pid"))
        .ok()
        .and_then(|t| t.trim().parse::<i64>().ok())
    else {
        return false;
    };
    runs(pid, "wait", p)
}

pub fn runs(pid: i64, verb: &str, p: &str) -> bool {
    let out = Command::new("ps")
        .args(["-o", "command=", "-p", &pid.to_string()])
        .output();
    let cmd = out.map_or(String::new(), |o| {
        String::from_utf8_lossy(&o.stdout).into_owned()
    });
    let want = format!("squad {verb} {p}");
    cmd.match_indices(&want).any(|(i, _)| {
        cmd[i + want.len()..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
    })
}

fn persistent() -> bool {
    let dir = std::env::var_os("LAUNCH_AGENTS_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join("Library").join("LaunchAgents")));
    let unit = format!(".{REVIVE_JOB}.plist");
    let names = dir
        .and_then(|d| fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten();
    names
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .any(|n| n.starts_with("local.") && n.ends_with(&unit))
}

fn run_with_timeout(mut cmd: Command, timeout: Duration) -> Option<Vec<u8>> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        stdout.read_to_end(&mut out).map(|_| out)
    });
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    reader.join().ok()?.ok()
}

/// Why workers cannot sign in: `claude auth status --json` answered `loggedIn: false`. None when it says logged in,
/// or when claude is missing or gives nothing readable (the worker's own start reports that).
pub fn signed_out(root: &Path) -> Option<String> {
    let exe = std::env::var("SQUAD_CLAUDE")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claude".into());
    let mut cmd = Command::new(exe);
    cmd.args(["auth", "status", "--json"])
        .current_dir(root)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let out = run_with_timeout(cmd, AGENTS_TIMEOUT)?;
    let status = parse(&String::from_utf8_lossy(&out)).ok()?;
    (status.get("loggedIn") == Some(&Value::Bool(false)))
        .then(|| "claude is not logged in on this machine; run `claude /login`".to_string())
}

pub fn agents(root: &Path) -> Option<Vec<Value>> {
    let exe = std::env::var("SQUAD_CLAUDE").unwrap_or_else(|_| "claude".into());
    let mut cmd = Command::new(exe);
    cmd.args(["agents", "--json"])
        .current_dir(root)
        .stdin(Stdio::null());
    let out = run_with_timeout(cmd, AGENTS_TIMEOUT)?;
    match parse(&String::from_utf8_lossy(&out)) {
        Ok(Value::Arr(a)) => Some(a),
        _ => None,
    }
}

fn logged_out(sid: &str) -> bool {
    let Some(projects) = home().map(|h| h.join(".claude").join("projects")) else {
        return false;
    };
    let mut found: Vec<(f64, PathBuf)> = fs::read_dir(projects)
        .into_iter()
        .flatten()
        .flatten()
        .flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten())
        .map(|f| f.path())
        .filter(|f| {
            let name = f
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned());
            name.starts_with(sid) && name.ends_with(".jsonl")
        })
        .map(|f| (mtime(&f), f))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let Some((_, last)) = found.last() else {
        return false;
    };
    let mut tail = Vec::new();
    if let Ok(mut f) = fs::File::open(last) {
        let end = f.metadata().map_or(0, |m| m.len());
        let from = end.saturating_sub(TRANSCRIPT_TAIL as u64);
        let _ = f.seek(SeekFrom::Start(from)).and(f.read_to_end(&mut tail));
    }
    let text = String::from_utf8_lossy(&tail);
    let line = text.trim().lines().last().unwrap_or("");
    parse(line)
        .is_ok_and(|v| v.get("error").and_then(Value::as_str) == Some("authentication_failed"))
}

pub fn lead_of<S: Store, C: Clock>(
    e: &Engine<S, C>,
    p: &str,
    listed: &Option<Vec<Value>>,
) -> Value {
    let (sid, kind) = e.lead_ref(p);
    if sid.is_empty() {
        return Value::Null;
    }
    let mut lead = Value::Obj(vec![
        ("session".into(), Value::str(&sid)),
        ("kind".into(), Value::str(kind)),
    ]);
    let Some(listed) = listed else {
        for k in ["pid", "status", "alive", "login", "since"] {
            lead.set(k, Value::Null);
        }
        return lead;
    };
    let a = listed
        .iter()
        .find(|x| {
            ["id", "sessionId"]
                .iter()
                .any(|k| x.get(k).and_then(Value::as_str) == Some(sid.as_str()))
        })
        .cloned()
        .unwrap_or(Value::Obj(Vec::new()));
    let pid = a
        .get("pid")
        .filter(|v| squad_core::journal::is_int(v))
        .and_then(Value::as_f64);
    let up = a.truthy() && pid.is_some_and(|p| pid_alive(p as i64));
    let login = up
        && logged_out(
            a.get("sessionId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&sid),
        );
    if let Some(k) = a.get("kind") {
        lead.set("kind", k.clone());
    }
    lead.set("pid", get_or_null(&a, "pid"));
    lead.set("status", get_or_null(&a, "status"));
    lead.set("alive", Value::Bool(up && !login));
    lead.set("login", Value::Bool(login));
    let since = a
        .get("startedAt")
        .filter(|v| v.truthy())
        .and_then(Value::as_f64);
    lead.set(
        "since",
        since.map_or(Value::Null, |ms| Value::str(&iso(ms / 1000.0))),
    );
    let blocked = a.get("state").and_then(Value::as_str) == Some("blocked");
    lead.set(
        "waiting",
        if blocked {
            get_or_null(&a, "waitingFor")
        } else {
            Value::Null
        },
    );
    lead
}

type Leads = RefCell<HashMap<String, Value>>;

fn lead_once<S: Store, C: Clock>(
    e: &Engine<S, C>,
    p: &str,
    listed: &Option<Vec<Value>>,
    known: &Leads,
) -> Value {
    if let Some(lead) = known.borrow().get(p) {
        return lead.clone();
    }
    let lead = lead_of(e, p, listed);
    known.borrow_mut().insert(p.to_string(), lead.clone());
    lead
}

pub fn lead_with_asleep<S: Store, C: Clock>(e: &Engine<S, C>, p: &str, root: &Path) -> Value {
    if e.lead_ref(p).0.is_empty() {
        return Value::Null;
    }
    asleep_lead(e, p, &agents(root), &Leads::default())
}

fn asleep_lead<S: Store, C: Clock>(
    e: &Engine<S, C>,
    p: &str,
    listed: &Option<Vec<Value>>,
    known: &Leads,
) -> Value {
    if e.lead_ref(p).0.is_empty() {
        return Value::Null;
    }
    let mut lead = lead_once(e, p, listed, known);
    lead.set("asleep", Value::Bool(e.exists(&format!("{p}/lead.asleep"))));
    lead
}

pub fn machine_cap() -> i64 {
    crate::load_machine(&crate::machine_file().0, false)
        .ok()
        .and_then(|m| m.workers_max)
        .map_or(MACHINE_CAP.0, |(n, _)| n.into())
}

pub fn leads<S: Store, C: Clock>(e: &Engine<S, C>, root: &Path, state: &Path) -> io::Result<Value> {
    leads_with(e, state, &agents(root), &Leads::default())
}

fn leads_with<S: Store, C: Clock>(
    e: &Engine<S, C>,
    state: &Path,
    listed: &Option<Vec<Value>>,
    known: &Leads,
) -> io::Result<Value> {
    let revive = persistent();
    let mut out = Vec::new();
    let mut inbox = Vec::new();
    let mut used = 0;
    for p in e.store.list("")? {
        let ws = e.workers(&p)?;
        let running = ws
            .iter()
            .filter(|w| w.get("status").and_then(Value::as_str) == Some("running"));
        let running = running.count() as i64;
        used += running;
        if !e.exists(&format!("{p}/SQUAD.md")) {
            continue;
        }
        let ld = lead_once(e, &p, listed, known);
        let mut row = Value::Obj(vec![("project".into(), Value::str(&p))]);
        for k in ["session", "kind", "alive", "since"] {
            row.set(k, get_or_null(&ld, k));
        }
        row.set("asleep", Value::Bool(e.exists(&format!("{p}/lead.asleep"))));
        let watch = e.text_of(&format!("{p}/watch.pid"));
        let watchdog =
            e.exists(&format!("{p}/watch.pid")) && watch.trim().parse::<i64>().is_ok_and(pid_alive);
        row.set("watchdog", Value::Bool(watchdog));
        row.set("workers_running", Value::int(running));
        row.set("waiting_on_owner", Value::int(waiting(&ws)));
        let lead_md = format!("{STATE_DIR}/{p}/LEAD.md");
        // ponytail: LEAD.md is read from disk, not as committed at HEAD; an uncommitted edit shows.
        let on_disk = e.exists(&format!("{p}/LEAD.md"));
        row.set(
            "lead_md",
            if on_disk {
                Value::str(&lead_md)
            } else {
                Value::Null
            },
        );
        if let Some(now) = e.now_line(&p) {
            row.set("now", now);
        }
        row.set("listening", Value::Bool(listening(state, &p)));
        row.set("persistent", Value::Bool(revive));
        let squad_md = e.text_of(&format!("{p}/SQUAD.md"));
        let kind = if lead_repos(&squad_md).is_empty() {
            "free"
        } else {
            "project"
        };
        row.set("channel", Value::str(kind));
        row.set("name", channel_name(&squad_md));
        let c = fence::read(&e.store, &format!("{p}/coordinator.json"));
        let open = c.get("session").is_some_and(Value::truthy)
            && !c.get("ended").is_some_and(Value::truthy);
        row.set(
            "coordinator",
            if open {
                get_or_null(&c, "session")
            } else {
                Value::Null
            },
        );
        let rows = e.thread_rows(&p)?;
        let unread: i64 = rows
            .iter()
            .filter_map(|t| t.get("unread").and_then(Value::as_f64))
            .sum::<f64>() as i64;
        row.set("unread", Value::int(unread));
        let model = fence::read(&e.store, &format!("{p}/model.json"));
        for k in ["model", "effort", "runner"] {
            row.set(k, get_or_null(&model, k));
        }
        out.push(row);
        inbox.extend(e.inbox_items(&p)?);
    }
    let last_ts = |i: &Value| {
        i.get("last")
            .and_then(|l| l.get("ts"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    inbox.sort_by_key(|i| std::cmp::Reverse(last_ts(i)));
    let cap = machine_cap();
    let machine = Value::Obj(vec![
        ("used".into(), Value::int(used)),
        ("max".into(), Value::int(cap)),
        ("free".into(), Value::int((cap - used).max(0))),
    ]);
    Ok(Value::Obj(vec![
        ("version".into(), Value::int(1)),
        ("generated_at".into(), Value::str(&iso(e.clock.now()))),
        ("machine".into(), machine),
        ("leads".into(), Value::Arr(out)),
        ("inbox".into(), Value::Arr(inbox)),
    ]))
}

/// `squad snapshot`: everything an app paints on start, in one read. `leads` and `inbox` are `squad status --json`'s,
/// `asks` is `squad needs-you --json`'s, and each project carries its `squad status <p> --json`, its cards, its queue
/// in start order and its thread heads.
pub fn snapshot<S: Store, C: Clock>(
    e: &Engine<S, C>,
    root: &Path,
    state: &Path,
    forge: &dyn squad_core::queue::Forge,
) -> io::Result<Value> {
    // One `agents` listing serves every lead: it starts a process, and a snapshot covers every project.
    let listed = agents(root);
    let known = Leads::default();
    let mut all = leads_with(e, state, &listed, &known)?;
    all.set("asks", e.needs_you()?);
    let mut projects = Vec::new();
    for p in e.store.list("")? {
        if !squad_core::slug(&p, 61) || !e.project_initialized(&p) {
            continue;
        }
        let status = e.status(&p, forge, asleep_lead(e, &p, &listed, &known))?;
        let lead_thread = e.lead_thread_peek(&p).map_or(Value::Null, Value::Str);
        projects.push(Value::Obj(vec![
            ("project".into(), Value::str(&p)),
            ("lead_thread".into(), lead_thread),
            ("status".into(), status),
            ("cards".into(), Value::Arr(e.cards_list(&p))),
            ("queue".into(), Value::Arr(e.queue_in_order(&p))),
        ]));
    }
    all.set("projects", Value::Arr(projects));
    Ok(all)
}

pub fn leads_text<S: Store, C: Clock>(e: &Engine<S, C>, ls: &Value) -> String {
    let m = ls.get("machine").cloned().unwrap_or(Value::Null);
    let n = |v: &Value, k: &str| v.get(k).map_or(String::new(), py_str);
    let mut lines = vec![format!(
        "workers: {} of {} on this machine, {} free",
        n(&m, "used"),
        n(&m, "max"),
        n(&m, "free")
    )];
    if let Some(Value::Arr(rows)) = ls.get("leads") {
        for x in rows {
            let p = x.get("project").and_then(Value::as_str).unwrap_or("");
            let state = if x.get("asleep").is_some_and(Value::truthy) {
                "asleep".to_string()
            } else {
                liveness(&get_or_null(x, "alive"), "none")
            };
            lines.push(format!(
                "{p}: {} of {} workers, lead {state}",
                n(x, "workers_running"),
                project_cap(e, p)
            ));
        }
    }
    lines.join("\n")
}

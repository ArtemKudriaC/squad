use squad_core::config::{
    check_paths, parse_chief_rules, parse_machine, ChiefRule, ConfigError, Machine, Pipeline,
};
use squad_core::json::{dumps, parse, Value};
use squad_core::ports::{Review, WorkerLiveness};
use squad_core::queue::{Forge, Launch, Load, MrStates};
use squad_core::{slug, Clock, Engine, Store};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub mod agent;
pub mod board;
pub mod builtin;
pub mod cache;
pub mod card_prompt;
pub mod chief_ask;
pub mod denied;
pub mod desk;
pub mod doctor;
pub mod evidence;
pub mod forge;
pub mod forward;
pub mod gaps;
pub mod harness;
pub mod history;
pub mod intake;
pub mod jail;
mod jail_mac;
pub mod lead;
pub mod live;
pub mod ops;
pub mod remote;
pub mod review;
pub mod secrets;
pub mod services;
pub mod setup;
pub mod ship;
pub mod strict;
pub mod telemetry;
pub mod update;
pub mod yaml;

pub const STATE_DIR: &str = ".claude/squad";

pub fn machine_file() -> (PathBuf, bool) {
    match std::env::var_os("SQUAD_MACHINE").filter(|f| !f.is_empty()) {
        Some(f) => (PathBuf::from(f), true),
        None => (
            home()
                .unwrap_or_default()
                .join(".config/squad/machine.yaml"),
            false,
        ),
    }
}

pub fn chief_rules_file() -> PathBuf {
    match std::env::var_os("SQUAD_CHIEF_RULES").filter(|f| !f.is_empty()) {
        Some(f) => PathBuf::from(f),
        None => home()
            .unwrap_or_default()
            .join(".config/squad/chief-rules.yaml"),
    }
}

pub fn load_chief_rules(path: &Path) -> Result<Vec<ChiefRule>, ConfigError> {
    let file = path.display().to_string();
    match fs::read_to_string(path) {
        Ok(t) => parse_chief_rules(&t).map_err(|e| e.in_file(file)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(ConfigError {
            file,
            line: 0,
            msg: e.to_string(),
        }),
    }
}

pub fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

pub fn load_machine(path: &Path, required: bool) -> Result<Machine, ConfigError> {
    let file = path.display().to_string();
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !required => return Ok(Machine::default()),
        Err(e) => {
            return Err(ConfigError {
                file,
                line: 0,
                msg: e.to_string(),
            })
        }
    };
    let m = Machine {
        file: file.clone(),
        ..parse_machine(&text).map_err(|e| e.in_file(file))?
    };
    let base = path.parent().unwrap_or(Path::new("."));
    check_paths(&m, base, home().as_deref())?;
    Ok(m)
}

pub struct FileStore {
    pub root: PathBuf,
}

impl FileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FileStore { root: root.into() }
    }

    fn sibling(&self, path: &str, suffix: &str) -> io::Result<(PathBuf, PathBuf)> {
        let f = self.root.join(path);
        let dir = f.parent().unwrap_or(Path::new(".")).to_path_buf();
        if private(path) {
            self.private_dirs(path)?;
        } else {
            fs::create_dir_all(&dir)?;
        }
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        let other = dir.join(format!("{name}{suffix}"));
        Ok((f, other))
    }
}

fn private(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some("chief") || parts.next() == Some("reviews")
}

fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

impl FileStore {
    fn private_dirs(&self, path: &str) -> io::Result<()> {
        let f = self.root.join(path);
        let dir = f.parent().unwrap_or(Path::new("."));
        if path.starts_with("chief/") {
            private_dir(&self.root.join("chief"))?;
        }
        private_dir(dir)
    }
}

fn open_new(path: &Path, private: bool) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(true);
    if private {
        o.mode(0o600);
    }
    o.open(path)
}

impl Store for FileStore {
    type Lock = File;

    fn lock(&self, path: &str) -> io::Result<File> {
        let (_, lock) = self.sibling(path, ".lock")?;
        let f = OpenOptions::new().append(true).create(true).open(lock)?;
        f.lock()?;
        Ok(f)
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        fs::read(self.root.join(path))
    }

    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let (f, tmp) = self.sibling(path, &format!(".{}.tmp", std::process::id()))?;
        let mut out = open_new(&tmp, private(path))?;
        out.write_all(bytes)?;
        out.sync_all()?;
        fs::rename(&tmp, &f)
    }

    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        let f = self.root.join(path);
        if !f.is_file() {
            return Ok(None);
        }
        let stem = f.file_stem().unwrap_or_default().to_string_lossy();
        let taken = f.with_file_name(format!("{stem}.taken-{}", std::process::id()));
        if fs::rename(&f, &taken).is_err() {
            return Ok(None);
        }
        match fs::read(&taken) {
            Ok(bytes) => {
                let _ = fs::remove_file(&taken);
                Ok(Some(bytes))
            }
            Err(e) => {
                let _ = fs::rename(&taken, &f);
                Err(e)
            }
        }
    }

    fn is_dir(&self, path: &str) -> bool {
        self.root.join(path).is_dir()
    }

    fn append(&self, path: &str, add: &mut dyn FnMut(&[u8]) -> Vec<u8>) -> io::Result<()> {
        let f = self.sibling(path, "")?.0;
        let mut o = OpenOptions::new();
        o.read(true).append(true).create(true);
        if private(path) {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut fh = o.open(f)?;
        fh.lock()?;
        let mut have = Vec::new();
        fh.read_to_end(&mut have)?;
        let more = add(&have);
        if !more.is_empty() {
            fh.write_all(&more)?;
            fh.sync_all()?;
        }
        Ok(())
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        let d = match fs::read_dir(self.root.join(dir)) {
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Ok(Vec::new())
            }
            d => d?,
        };
        let mut names = d
            .map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<io::Result<Vec<String>>>()?;
        names.sort();
        Ok(names)
    }
}

pub struct SystemClock;

pub const FROZEN_MONO: f64 = 1000.0;

fn squad_now() -> Option<f64> {
    std::env::var("SQUAD_NOW")
        .ok()
        .and_then(|s| squad_core::epoch(&s))
}

pub fn wall_now() -> f64 {
    squad_now().unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    })
}

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        wall_now()
    }

    fn stamp(&self, t: f64) -> String {
        let mut tm = Tm::default();
        let secs = t as i64;
        let done = unsafe {
            tzset();
            !localtime_r(&secs, &mut tm).is_null()
        };
        if !done {
            return squad_core::iso(t).replace(['-', ':', 'Z'], "");
        }
        format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}",
            tm.year + 1900,
            tm.mon + 1,
            tm.mday,
            tm.hour,
            tm.min,
            tm.sec
        )
    }

    fn mono(&self) -> Option<f64> {
        if squad_now().is_some() {
            return Some(FROZEN_MONO);
        }
        let mut ts = Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        (unsafe { clock_gettime(MONO_CLOCK, &mut ts) } == 0)
            .then(|| ts.tv_sec as f64 + ts.tv_nsec as f64 / 1e9)
    }
}

#[repr(C)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[cfg(target_os = "macos")]
const MONO_CLOCK: i32 = 8;
#[cfg(not(target_os = "macos"))]
const MONO_CLOCK: i32 = 1;

#[repr(C)]
#[derive(Default)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
    gmtoff: i64,
    zone: usize,
}

extern "C" {
    fn clock_gettime(id: i32, ts: *mut Timespec) -> i32;
    fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    fn tzset();
}

pub fn lease_hook_output(p: &str, key: &str, words: &str) -> String {
    lease_hook_output_by(&ClaudeCode::from_env(), p, key, words)
}

pub fn lease_hook_output_by(live: &dyn WorkerLiveness, p: &str, key: &str, words: &str) -> String {
    live.lease_note(&format!("{STATE_DIR}/{p}/cards/{key}.md"), words)
}

pub struct ClaudeCode {
    pub home: PathBuf,
}

impl ClaudeCode {
    pub fn from_env() -> Self {
        ClaudeCode {
            home: home().unwrap_or_default(),
        }
    }

    fn projects(&self) -> Vec<PathBuf> {
        if self.home.as_os_str().is_empty() {
            return Vec::new();
        }
        fs::read_dir(self.home.join(".claude/projects"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|d| d.path())
            .collect()
    }
}

impl WorkerLiveness for ClaudeCode {
    fn lease_note(&self, card: &str, words: &str) -> String {
        let context = format!(
            "squad: words were added to your card {card} since your last step, and your \
             contract is not frozen yet: re-read the card and follow them.\n{words}"
        );
        let inner = Value::Obj(vec![
            ("hookEventName".into(), Value::str("PostToolUse")),
            ("additionalContext".into(), Value::Str(context)),
        ]);
        dumps(
            &Value::Obj(vec![("hookSpecificOutput".into(), inner)]),
            None,
        )
    }

    fn transcript_since(&self, session: &str, since: f64) -> bool {
        self.projects().iter().any(|dir| {
            let subs = fs::read_dir(dir.join(session).join("subagents"))
                .map(|r| r.flatten().map(|e| e.path()).collect::<Vec<_>>())
                .unwrap_or_default();
            newer(&dir.join(format!("{session}.jsonl")), since)
                || subs.iter().any(|f| newer(f, since))
        })
    }

    fn transcript_bytes(&self, session: &str) -> u64 {
        self.projects()
            .iter()
            .map(|d| file_size(&d.join(format!("{session}.jsonl"))))
            .sum()
    }
}

fn newer(f: &Path, since: f64) -> bool {
    fs::metadata(f)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .is_some_and(|d| d.as_secs_f64() > since)
}

pub fn file_size(f: &Path) -> u64 {
    fs::metadata(f)
        .ok()
        .filter(|m| m.is_file())
        .map_or(0, |m| m.len())
}

pub struct SystemLoad;

impl Load for SystemLoad {
    fn load1(&self) -> Option<f64> {
        let text = fs::read_to_string("/proc/loadavg").ok().or_else(|| {
            let out = Command::new("sysctl")
                .args(["-n", "vm.loadavg"])
                .output()
                .ok()?;
            Some(String::from_utf8_lossy(&out.stdout).into_owned())
        })?;
        text.split_whitespace()
            .find(|w| *w != "{")
            .and_then(|w| w.parse().ok())
    }

    fn cpus(&self) -> usize {
        std::thread::available_parallelism().map_or(1, |n| n.get())
    }
}

pub fn worker_command(
    root: &Path,
    state: &Path,
    programs: &Path,
    p: &str,
    key: &str,
    argv: &[String],
) -> Result<(Command, String), String> {
    let root_s = root.to_string_lossy();
    let card = state.join(p).join("cards").join(format!("{key}.md"));
    let card = card.to_string_lossy();
    let squad = std::env::current_exe().unwrap_or_default();
    let squad = squad.to_string_lossy();
    let argv: Vec<String> = argv
        .iter()
        .map(|a| {
            a.replace("{root}", &root_s)
                .replace("{card}", &card)
                .replace("{project}", p)
                .replace("{key}", key)
                .replace("{squad}", &squad)
        })
        .collect();
    let Some(prog) = argv.first() else {
        return Err("an empty worker command".into());
    };
    let exe = if prog.contains('/') {
        programs.join(prog)
    } else {
        PathBuf::from(prog)
    };
    let log = state.join(p).join("logs").join(format!("{key}.worker.log"));
    let open = || -> io::Result<File> {
        fs::create_dir_all(log.parent().unwrap_or(Path::new(".")))?;
        let old_name = log.with_file_name(format!("{key}.drain.log"));
        if !log.exists() && fs::symlink_metadata(&old_name).is_ok_and(|m| m.is_file()) {
            fs::rename(&old_name, &log)?;
        }
        let _ = std::os::unix::fs::symlink(format!("{key}.worker.log"), old_name);
        OpenOptions::new().append(true).create(true).open(&log)
    };
    let (out, err) = match open().and_then(|f| Ok((f.try_clone()?, f))) {
        Ok(pair) => pair,
        Err(e) => return Err(format!("{}: {e}", log.display())),
    };
    let mut cmd = Command::new(exe);
    cmd.args(&argv[1..])
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .process_group(0);
    Ok((cmd, prog.clone()))
}

pub struct CommandLaunch {
    pub root: PathBuf,
    pub state: PathBuf,
}

impl Launch for CommandLaunch {
    fn card(&self, p: &str, key: &str) -> String {
        let card = self.state.join(p).join("cards").join(format!("{key}.md"));
        card.to_string_lossy().into_owned()
    }

    fn start(
        &self,
        p: &str,
        key: &str,
        argv: &[String],
        env: &[(String, String)],
    ) -> Result<u32, String> {
        let (mut cmd, prog) = worker_command(&self.root, &self.state, &self.root, p, key, argv)?;
        let mut child = cmd
            .envs(env.iter().map(|(k, v)| (k, v)))
            .spawn()
            .map_err(|e| format!("{prog}: {e}"))?;
        let pid = child.id();
        std::thread::spawn(move || child.wait());
        Ok(pid)
    }

    fn alive(&self, pid: i64) -> bool {
        pid_alive(pid)
    }

    fn kill(&self, pid: i64) {
        if let Ok(pid @ 1..) = i32::try_from(pid) {
            unsafe { kill(-pid, SIGTERM) };
        }
    }

    fn working(&self, w: &Value, since: f64) -> bool {
        self.working_with(&ClaudeCode::from_env(), w, since)
    }

    fn busy(&self, w: &Value) -> bool {
        let pid = w.get("pid").and_then(Value::as_f64).map(|p| p as i64);
        pid.filter(|p| *p > 0).is_some_and(has_a_live_child)
    }

    fn signed_out(&self) -> Option<String> {
        crate::board::signed_out(&self.root)
    }
}

fn has_a_live_child(pid: i64) -> bool {
    Command::new("/bin/ps")
        .args(["-A", "-o", "pid=,ppid=,stat="])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|out| live_child(&String::from_utf8_lossy(&out.stdout), pid))
}

pub fn live_child(ps: &str, pid: i64) -> bool {
    let rows: Vec<(i64, i64, bool)> = ps
        .lines()
        .filter_map(|r| match r.split_whitespace().collect::<Vec<_>>()[..] {
            [p, pp, stat] => Some((p.parse().ok()?, pp.parse().ok()?, stat.starts_with('Z'))),
            _ => None,
        })
        .collect();
    let mut below = vec![pid];
    let mut i = 0;
    while let Some(&parent) = below.get(i) {
        for &(child, _, zombie) in rows.iter().filter(|r| r.1 == parent) {
            if !zombie {
                return true;
            }
            if !below.contains(&child) {
                below.push(child);
            }
        }
        i += 1;
    }
    false
}

impl CommandLaunch {
    pub fn working_with(&self, live: &dyn WorkerLiveness, w: &Value, since: f64) -> bool {
        self.busy(w) || grew(live, &self.root, w, since)
    }
}

fn grew(live: &dyn WorkerLiveness, root: &Path, w: &Value, since: f64) -> bool {
    let log = w
        .get("log")
        .and_then(Value::as_str)
        .filter(|l| !l.is_empty());
    if log.is_some_and(|l| newer(&root.join(l), since)) {
        return true;
    }
    w.get("session")
        .and_then(Value::as_str)
        .filter(|s| slug_id(s))
        .is_some_and(|s| live.transcript_since(s, since))
}

fn slug_id(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

const EPERM: i32 = 1;
const SIGTERM: i32 = 15;

const WNOHANG: i32 = 1;

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn waitpid(pid: i32, status: *mut i32, options: i32) -> i32;
}

pub fn term(pid: i64) -> bool {
    matches!(i32::try_from(pid), Ok(pid @ 1..) if unsafe { kill(pid, SIGTERM) } == 0)
}

pub fn pid_alive(pid: i64) -> bool {
    let Ok(pid) = i32::try_from(pid) else {
        return false;
    };
    if pid <= 0 {
        return false;
    }
    let mut status = 0;
    match unsafe { waitpid(pid, &mut status, WNOHANG) } {
        0 => return true,
        n if n == pid => return false,
        _ => {}
    }
    (unsafe { kill(pid, 0) } == 0 || io::Error::last_os_error().raw_os_error() == Some(EPERM))
        && !zombie(pid)
}

fn zombie(pid: i32) -> bool {
    Command::new("/bin/ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim_start()
                .starts_with('Z')
        })
}

pub fn reap_children() {
    let mut status = 0;
    while unsafe { waitpid(-1, &mut status, WNOHANG) } > 0 {}
}

pub const PASS_TIMEOUT: Duration = Duration::from_secs(120);

pub fn pass_command(
    argv: &[String],
    root: &Path,
    project: &str,
    timeout: Duration,
) -> Option<String> {
    let at = root.to_string_lossy();
    let mut words = argv
        .iter()
        .map(|w| w.replace("{root}", &at).replace("{project}", project));
    let mut cmd = Command::new(words.next()?);
    cmd.args(words)
        .current_dir(root)
        .stdin(Stdio::null())
        .process_group(0);
    let _ = io::stdout().flush();
    if let Ok(out) = std::os::fd::AsFd::as_fd(&io::stdout()).try_clone_to_owned() {
        if let Ok(err) = out.try_clone() {
            cmd.stdout(out).stderr(err);
        }
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Some(format!("pass command: {e}")),
    };
    let deadline = Instant::now().checked_add(timeout);
    let stop = |child: &mut std::process::Child| {
        if let Ok(pid) = i32::try_from(child.id()) {
            unsafe { kill(-pid, 9) };
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return None,
            Ok(Some(st)) => {
                return Some(match st.code() {
                    Some(n) => format!("pass command: exit {n}"),
                    None => format!("pass command: {st}"),
                })
            }
            Ok(None) if deadline.is_none_or(|d| Instant::now() < d) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Err(e) => {
                stop(&mut child);
                return Some(format!("pass command: {e}"));
            }
            Ok(None) => {
                stop(&mut child);
                return Some(format!(
                    "pass command: timed out after {} s",
                    timeout.as_secs_f64()
                ));
            }
        }
    }
}

pub const FORGE_TIMEOUT: Duration = Duration::from_secs(30);

pub fn forge_command<S: Store, C: Clock>(engine: &Engine<S, C>, p: &str) -> Option<String> {
    std::env::var("SQUAD_FORGE_COMMAND")
        .ok()
        .or_else(|| Some(engine.pipeline(p).forge.join(" ")).filter(|c| !c.is_empty()))
}

pub struct AdapterForge {
    pub root: PathBuf,
    pub command: Option<String>,
    pub timeout: Duration,
}

impl AdapterForge {
    fn ask(
        &self,
        repo: Option<&str>,
        op: &str,
        more: Vec<(&str, Value)>,
    ) -> Option<(Option<i32>, Value)> {
        let cmd = self
            .command
            .as_deref()
            .filter(|_| repo.is_none_or(|r| slug(r, 61)))?;
        let mut argv = cmd.split_whitespace();
        let mut ask = vec![
            ("contract".into(), Value::str("squad.adapter/v1")),
            ("role".into(), Value::str("Forge")),
            ("op".into(), Value::str(op)),
        ];
        if let Some(repo) = repo {
            let cwd = self.root.parent().unwrap_or(&self.root).join(repo);
            ask.push(("cwd".into(), Value::str(&cwd.to_string_lossy())));
        }
        ask.extend(more.into_iter().map(|(k, v)| (k.to_string(), v)));
        let ask = Value::Obj(ask);
        let mut child = Command::new(argv.next()?)
            .args(argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let _ = child.stdin.take()?.write_all(dumps(&ask, None).as_bytes());
        let mut stdout = child.stdout.take()?;
        let reader = std::thread::spawn(move || {
            let mut out = String::new();
            stdout.read_to_string(&mut out).map(|_| out)
        });
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break st,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        };
        let out = reader.join().ok()?.ok()?;
        Some((status.code(), parse(&out).unwrap_or(Value::Null)))
    }
}

impl AdapterForge {
    pub fn repo_dir(&self, repo: &str) -> PathBuf {
        self.root.parent().unwrap_or(&self.root).join(repo)
    }

    pub fn call(&self, op: &str, fields: Vec<(&str, Value)>) -> Option<(Option<i32>, Value)> {
        self.ask(None, op, fields)
    }

    pub fn answer(&self, op: &str, repo: &str, url: &str) -> Option<Value> {
        match self.ask(Some(repo), op, vec![("url", Value::str(url))])? {
            (Some(0), answer) => Some(answer),
            _ => None,
        }
    }
}

fn rate_limit_reset(answer: &Value) -> Option<f64> {
    answer
        .get("error")
        .and_then(Value::as_str)
        .filter(|e| *e == "rate-limit")?;
    answer.get("reset").and_then(Value::as_f64)
}

const UNKNOWN_OP: i32 = 2;

impl Forge for AdapterForge {
    fn mr_state(&self, repo: &str, url: &str) -> Option<String> {
        match self.ask(Some(repo), "mr-state", vec![("url", Value::str(url))])? {
            (Some(0), answer) => answer.get("state")?.as_str().map(String::from),
            _ => None,
        }
    }

    fn mr_review(&self, repo: &str, url: &str) -> Option<Review> {
        // ponytail: gh or glab from the repo folder answers only when no adapter command is set or it knows no
        // `mr-review` (exit 2); any other adapter answer is no review.
        match self.ask(Some(repo), "mr-review", vec![("url", Value::str(url))]) {
            Some((Some(0), answer)) => Some(Review::from_value(&answer)),
            Some((Some(UNKNOWN_OP), _)) | None if slug(repo, 61) => {
                forge::review_of(&self.repo_dir(repo), url).ok()
            }
            _ => None,
        }
    }

    fn mr_states(&self, asks: &[(String, String)], limit: usize) -> MrStates {
        let mut out = MrStates::default();
        let asks: Vec<&(String, String)> = asks.iter().filter(|(r, _)| slug(r, 61)).collect();
        if self.command.is_none() || asks.is_empty() || limit == 0 {
            return out;
        }
        let urls = Value::Arr(asks.iter().map(|(_, u)| Value::str(u)).collect());
        let answer = match self.ask(None, "mr-states", vec![("urls", urls)]) {
            Some((Some(UNKNOWN_OP), _)) => {
                for (repo, url) in asks.into_iter().take(limit) {
                    out.sent += 1;
                    let Some((code, answer)) =
                        self.ask(Some(repo), "mr-state", vec![("url", Value::str(url))])
                    else {
                        continue;
                    };
                    if let Some(reset) = rate_limit_reset(&answer) {
                        out.reset = Some(reset);
                        break;
                    }
                    if let (Some(0), Some(s)) = (code, answer.get("state").and_then(Value::as_str))
                    {
                        out.states.push((url.clone(), s.to_string()));
                    }
                }
                return out;
            }
            Some((_, answer)) => answer,
            None => Value::Null,
        };
        out.sent = 1;
        out.reset = rate_limit_reset(&answer);
        if let Some(Value::Obj(m)) = answer.get("states") {
            out.states = m
                .iter()
                .filter_map(|(u, s)| s.as_str().map(|s| (u.clone(), s.to_string())))
                .collect();
        }
        out
    }

    fn shipped_mr(&self, task_id: &str) -> Option<String> {
        self.shipped_mr_in(&Pipeline::default().runs, task_id)
    }

    fn shipped_mr_in(&self, runs: &str, task_id: &str) -> Option<String> {
        self.run_file_in(runs, task_id, "SHIPPED.json")
            .get("mr_url")?
            .as_str()
            .filter(|u| !u.is_empty())
            .map(String::from)
    }

    fn run_file(&self, task_id: &str, file: &str) -> Value {
        self.run_file_in(&Pipeline::default().runs, task_id, file)
    }

    fn run_text(&self, task_id: &str, file: &str) -> String {
        self.run_text_in(&Pipeline::default().runs, task_id, file)
    }

    fn run_has(&self, task_id: &str, file: &str) -> bool {
        self.run_has_in(&Pipeline::default().runs, task_id, file)
    }

    fn run_file_in(&self, runs: &str, task_id: &str, file: &str) -> Value {
        let f = self.root.join(runs).join(task_id).join(file);
        match fs::read_to_string(f).map(|t| parse(&t)) {
            Ok(Ok(v @ Value::Obj(_))) if slug(task_id, 120) => v,
            _ => Value::Obj(Vec::new()),
        }
    }

    fn run_text_in(&self, runs: &str, task_id: &str, file: &str) -> String {
        let f = self.root.join(runs).join(task_id).join(file);
        match fs::read(f) {
            Ok(b) if slug(task_id, 120) => String::from_utf8_lossy(&b).into_owned(),
            _ => String::new(),
        }
    }

    fn run_has_in(&self, runs: &str, task_id: &str, file: &str) -> bool {
        slug(task_id, 120) && self.root.join(runs).join(task_id).join(file).is_file()
    }
}

pub struct Held<'a>(pub &'a FileStore);

impl Store for Held<'_> {
    type Lock = ();
    fn lock(&self, _: &str) -> io::Result<()> {
        Ok(())
    }
    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.0.read(path)
    }
    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.0.write(path, bytes)
    }
    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        self.0.take(path)
    }
    fn is_dir(&self, path: &str) -> bool {
        self.0.is_dir(path)
    }
    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        self.0.list(dir)
    }
}

pub fn forge_for(root: &Path, command: Option<String>) -> Box<dyn Forge> {
    Box::new(AdapterForge {
        root: root.to_path_buf(),
        command,
        timeout: FORGE_TIMEOUT,
    })
}

pub struct CommandNotifier {
    pub argv: Vec<String>,
}

// ponytail: no timeout on the notify command; a hung one holds only the chief, never a lead.
impl squad_core::ports::Notifier for CommandNotifier {
    fn reply(&self, _to: &squad_core::model::Source, text: &str) -> Result<(), String> {
        let Some((cmd, args)) = self.argv.split_first() else {
            println!("{text}");
            return Ok(());
        };
        let inline = args.iter().any(|a| a.contains("{text}"));
        let mut child = Command::new(cmd)
            .args(args.iter().map(|a| a.replace("{text}", text)))
            .stdin(if inline {
                Stdio::null()
            } else {
                Stdio::piped()
            })
            .spawn()
            .map_err(|e| format!("{cmd}: {e}"))?;
        let wrote = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(text.as_bytes()),
            None => Ok(()),
        };
        match child.wait() {
            Ok(s) if s.success() => wrote.map_err(|e| format!("{cmd}: {e}")),
            Ok(s) => Err(format!("{cmd} exited {}", s.code().unwrap_or(-1))),
            Err(e) => Err(format!("{cmd}: {e}")),
        }
    }
}

pub fn chief_lock(state: &Path) -> io::Result<Option<File>> {
    fs::create_dir_all(state)?;
    let f = OpenOptions::new()
        .append(true)
        .create(true)
        .open(state.join("chief.run.lock"))?;
    match f.try_lock() {
        Ok(()) => Ok(Some(f)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_is_local_time_in_the_inbox_name_form() {
        let s = Clock::stamp(&SystemClock, 1_764_806_400.0);
        assert_eq!(s.len(), 15, "{s}");
        assert_eq!(&s[8..9], "T");
        assert!(
            s.chars().filter(|c| c.is_ascii_digit()).count() == 14,
            "{s}"
        );
        assert!(s.starts_with("2025120"), "{s}");
    }
}

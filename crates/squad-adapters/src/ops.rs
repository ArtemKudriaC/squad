use crate::board::{listening, mtime};
use crate::{file_size, home, pid_alive, wall_now, ClaudeCode, FileStore};
use squad_core::cmds::{fix_closed, green_row, judging_sha, red_row, unjudged, upto_sha, Ops, ASK};
use squad_core::fence::{self, Want};
use squad_core::iso;
use squad_core::json::{dumps, parse, py_str, Value};
use squad_core::ports::WorkerLiveness;
use std::collections::hash_map::RandomState;
use std::env;
use std::fs::{self, OpenOptions};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;

const AGENT_ENV: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
];
const ASK_DENY: [&str; 7] = [
    "Bash",
    "Edit",
    "Write",
    "MultiEdit",
    "NotebookEdit",
    "Agent",
    "Task",
];
const GLOB: [char; 4] = ['*', '?', '[', '{'];

static CALLER: OnceLock<bool> = OnceLock::new();

pub fn judge_caller_as(agent: bool) {
    let _ = CALLER.set(agent);
}

pub struct SystemOps {
    pub root: PathBuf,
    pub state: PathBuf,
}

extern "C" {
    fn setsid() -> i32;
}

fn var(k: &str) -> String {
    env::var(k).unwrap_or_default()
}

fn session_id(s: &str) -> bool {
    (1..=80).contains(&s.chars().count())
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

fn read_json(f: &Path) -> Value {
    match fs::read_to_string(f).map(|t| parse(&t)) {
        Ok(Ok(v @ Value::Obj(_))) => v,
        _ => Value::Obj(Vec::new()),
    }
}

fn git(d: &Path, args: &[&str]) -> Option<Output> {
    Command::new("git")
        .arg("-C")
        .arg(d)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .ok()
}

fn out_text(o: &Option<Output>) -> String {
    o.as_ref()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn ok(o: &Option<Output>) -> bool {
    o.as_ref().is_some_and(|o| o.status.success())
}

pub const RECORDS: [&str; 7] = [
    "metrics/**",
    "runs/**",
    "reports/**",
    "queue/**",
    ".claude/squad/**",
    "llm-wiki/**",
    "*.md",
];

fn changed_since(d: &Path, a: &str, b: &str) -> Option<Vec<String>> {
    let hex = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_hexdigit());
    if !hex(a) || !hex(b) || !ok(&git(d, &["merge-base", "--is-ancestor", a, b])) {
        return None;
    }
    let o = git(d, &["diff", "--name-only", "--no-renames", "-z", a, b])
        .filter(|o| o.status.success())?;
    Some(
        String::from_utf8_lossy(&o.stdout)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(String::from)
            .collect(),
    )
}

fn hex12(salt: &str) -> String {
    format!(
        "{:012x}",
        RandomState::new().hash_one((salt, wall_now().to_bits())) & 0xffff_ffff_ffff
    )
}

fn session_record(state: &Path, sid: &str) -> Option<(String, &'static str)> {
    let job = Path::new(&var("CLAUDE_JOB_DIR"))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if !session_id(sid) && job.is_empty() {
        return None;
    }
    let mine = |s: &str| s == job || !sid.is_empty() && sid.starts_with(s);
    let mut dirs: Vec<PathBuf> = fs::read_dir(state)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    for d in dirs {
        let p = d.file_name()?.to_string_lossy().into_owned();
        for name in ["lead.id", "lead.stopping", "lead-session"] {
            let s = fs::read_to_string(d.join(name)).unwrap_or_default();
            let s = s.trim();
            if !s.is_empty() && (sid == s || name != "lead-session" && mine(s)) {
                return Some((p, "lead"));
            }
        }
        let c = read_json(&d.join("coordinator.json"));
        let session = c.get("session").and_then(Value::as_str).unwrap_or("");
        if !session.is_empty() && !c.get("ended").is_some_and(Value::truthy) && mine(session) {
            return Some((p, "coordinator"));
        }
    }
    None
}

impl SystemOps {
    pub fn watcher_of(&self, p: &str, exe: &Path) -> Option<u32> {
        let pidf = self.state.join(p).join("watch.pid");
        let had = fs::read_to_string(&pidf)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok());
        if had.is_some_and(pid_alive) {
            return None;
        }
        let log = self.state.join(p).join("logs/watch.log");
        let out = fs::create_dir_all(log.parent().unwrap_or(&self.state))
            .and_then(|()| OpenOptions::new().append(true).create(true).open(&log))
            .and_then(|f| Ok((f.try_clone()?, f)));
        let (out, err) = match out {
            Ok((o, e)) => (Stdio::from(o), Stdio::from(e)),
            Err(_) => (Stdio::null(), Stdio::null()),
        };
        let mut cmd = Command::new(exe);
        let forge =
            env::var("SQUAD_FORGE_COMMAND").unwrap_or_else(|_| "bin/corrections adapter".into());
        cmd.args(["watch", p, "--loop"])
            .current_dir(&self.root)
            .env("SQUAD_FORGE_COMMAND", forge)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        // Under `cargo test` (.cargo/config.toml sets SQUAD_WATCH_TIED) the watcher ends with the process that ran
        // this squad, the test binary: a detached loop per test world piled up by the dozen otherwise.
        if env::var_os("SQUAD_WATCH_TIED").is_some() {
            cmd.env(
                "SQUAD_WATCH_UNTIL_PID",
                std::os::unix::process::parent_id().to_string(),
            );
        }
        unsafe {
            cmd.pre_exec(|| match setsid() {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let mut child = cmd.spawn().ok()?;
        let pid = child.id();
        if fs::write(pidf, format!("{pid}\n")).is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::spawn(move || child.wait());
        Some(pid)
    }

    fn repo_dir(&self, repo: &str) -> PathBuf {
        let pf = self.root.join("repos").join(repo).join("PATH");
        let first = fs::read_to_string(pf).unwrap_or_default();
        let rel = first.split('\n').next().unwrap_or("").trim().to_string();
        let rel = if rel.is_empty() {
            repo.to_string()
        } else {
            rel
        };
        self.root.parent().unwrap_or(&self.root).join(rel)
    }

    fn health_rows(&self, repo: &str) -> Vec<Value> {
        let f = self
            .root
            .join("runs/.main-health")
            .join(format!("{repo}.jsonl"));
        let text = String::from_utf8_lossy(&fs::read(f).unwrap_or_default()).into_owned();
        text.lines().filter_map(|l| parse(l).ok()).collect()
    }

    fn current_sha(&self, repo: &str) -> Option<String> {
        let d = self.repo_dir(repo);
        if !d.is_dir() {
            return None;
        }
        let head = out_text(&git(
            &d,
            &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
        ));
        let branch = if head.is_empty() {
            ["origin/main", "origin/master"]
                .into_iter()
                .find(|r| ok(&git(&d, &["rev-parse", "-q", "--verify", r])))
                .unwrap_or("origin/main")
                .to_string()
        } else {
            head
        };
        let sha = out_text(&git(
            &d,
            &[
                "rev-parse",
                "-q",
                "--verify",
                &format!("{branch}^{{commit}}"),
            ],
        ));
        (!sha.is_empty()).then_some(sha)
    }

    fn fetched_sha(&self, repo: &str) -> Result<Option<String>, String> {
        let d = self.repo_dir(repo);
        let remote = d.is_dir() && ok(&git(&d, &["remote", "get-url", "origin"]));
        // ponytail: one fetch per queued card per tick; cache it per tick if a repo queues many cards.
        if remote && !ok(&git(&d, &["fetch", "-q", "origin"])) {
            return Err("fetch failed".into());
        }
        Ok(self.current_sha(repo))
    }

    fn spawn_quiet(&self, mut cmd: Command, log: &Path) -> io::Result<u32> {
        fs::create_dir_all(log.parent().unwrap_or(Path::new(".")))?;
        let out = OpenOptions::new().append(true).create(true).open(log)?;
        let err = out.try_clone()?;
        let mut child = cmd
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .process_group(0)
            .spawn()?;
        let pid = child.id();
        std::thread::spawn(move || child.wait());
        Ok(pid)
    }

    pub(crate) fn adapter(
        &self,
        runner: &str,
        role: &str,
        op: &str,
        args: Vec<(String, Value)>,
    ) -> Option<Value> {
        if runner.is_empty() {
            return None;
        }
        let mut ask = vec![
            ("contract".to_string(), Value::str("squad.adapter/v1")),
            ("role".to_string(), Value::str(role)),
            ("op".to_string(), Value::str(op)),
        ];
        ask.extend(args);
        let mut child = Command::new(self.root.join(runner))
            .arg("adapter")
            .current_dir(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        child
            .stdin
            .take()?
            .write_all(dumps(&Value::Obj(ask), None).as_bytes())
            .ok()?;
        let out = child.wait_with_output().ok()?;
        out.status
            .success()
            .then(|| parse(&String::from_utf8_lossy(&out.stdout)).ok())
            .flatten()
    }
}

impl Ops for SystemOps {
    fn wake(&self) -> squad_core::config::Wake {
        let (file, _) = crate::machine_file();
        fs::read_to_string(file)
            .ok()
            .and_then(|t| squad_core::config::parse_wake(&t).ok())
            .unwrap_or_default()
    }

    fn push(&self, argv: &[String], text: &str) -> Result<(), String> {
        let owner = squad_core::model::Source {
            adapter: "owner".into(),
            external_id: "owner".into(),
            link: None,
        };
        squad_core::ports::Notifier::reply(
            &crate::CommandNotifier {
                argv: argv.to_vec(),
            },
            &owner,
            text,
        )
    }

    fn coordinator(&self, p: &str, argv: &[String], prompt: &str) -> Result<i64, String> {
        let logs = self.state.join(p).join("logs");
        fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
        let argv = crate::lead::coordinator_argv(argv, prompt);
        let env = [("SQUAD_PROJECT", p), ("SQUAD_ROLE", "coordinator")];
        crate::lead::launch(&self.root, &argv, &env, &logs.join("coordinator.err"))
            .map_err(|e| e.to_string())?
            .and_then(|pid| pid.parse().map_err(|_| format!("no pid: {pid}")))
    }

    fn actor(&self) -> String {
        if !self.agent() {
            return "owner".into();
        }
        if !var("SQUAD_KEY").is_empty() {
            return format!("worker-{}", var("SQUAD_KEY"));
        }
        let sid = var("CLAUDE_CODE_SESSION_ID");
        if !var("CLAUDE_JOB_DIR").is_empty() {
            // ponytail: no wait for a lead that is still starting; its session record may be missing for a few seconds.
            if let Some((p, role)) = session_record(&self.state, &sid) {
                return format!("{role}-{p}");
            }
        } else if !var("SQUAD_PROJECT").is_empty() {
            let role = if var("SQUAD_ROLE") == "coordinator" {
                "coordinator"
            } else {
                "lead"
            };
            return format!("{role}-{}", var("SQUAD_PROJECT"));
        }
        if session_id(&sid) {
            format!("desktop-{}", sid.chars().take(8).collect::<String>())
        } else {
            "desktop".into()
        }
    }

    fn agent(&self) -> bool {
        if let Some(agent) = CALLER.get() {
            return *agent;
        }
        if AGENT_ENV.iter().any(|k| !var(k).is_empty()) {
            return true;
        }
        let mut pid = std::process::id().to_string();
        for _ in 0..64 {
            let Ok(o) = Command::new("/bin/ps")
                .args(["-o", "ppid=", "-o", "comm=", "-p", &pid])
                .output()
            else {
                return true;
            };
            let line = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let Some((ppid, comm)) = line.split_once(char::is_whitespace) else {
                return true;
            };
            if !ppid.bytes().all(|c| c.is_ascii_digit()) || ppid.is_empty() {
                return true;
            }
            let comm = comm.trim();
            let base = comm.rsplit('/').next().unwrap_or(comm);
            if base == "claude" || comm.starts_with("claude ") || comm.contains("/claude/versions/")
            {
                return true;
            }
            if ppid.parse::<i64>().unwrap_or(0) <= 1 {
                return false;
            }
            pid = ppid.to_string();
        }
        true
    }

    fn pid(&self) -> u32 {
        var("SQUAD_PID")
            .trim()
            .parse()
            .unwrap_or_else(|_| std::process::id())
    }

    fn alive(&self, pid: i64) -> bool {
        pid_alive(pid)
    }

    fn main_red(&self, repo: &str) -> Option<Value> {
        self.main_red_in(repo, Some(&[]))
    }

    fn main_red_in(&self, repo: &str, records: Option<&[String]>) -> Option<Value> {
        let records =
            records.map_or_else(|| RECORDS.map(String::from).to_vec(), <[String]>::to_vec);
        let rows = self.health_rows(repo);
        if rows.is_empty() {
            return None;
        }
        let closed = |r: &Value| {
            let (p, card) = (
                py_str(r.get("project").unwrap_or(&Value::Null)),
                py_str(r.get("card").unwrap_or(&Value::Null)),
            );
            let named = r.get("project").is_some_and(Value::truthy)
                && r.get("card").is_some_and(Value::truthy);
            let w = read_json(
                &self
                    .state
                    .join(p)
                    .join("workers")
                    .join(format!("{card}.json")),
            );
            named && fix_closed(w.get("status").and_then(Value::as_str).unwrap_or(""))
        };
        let sha = match self.fetched_sha(repo) {
            Ok(sha) => sha,
            Err(why) => return Some(Value::Obj(vec![("unknown".into(), Value::Str(why))])),
        };
        let d = self.repo_dir(repo);
        let sha = judging_sha(&rows, sha.as_deref(), &records, |a, b| {
            changed_since(&d, a, b)
        });
        red_row(upto_sha(&rows, sha), sha, closed).or_else(|| unjudged(&rows, sha))
    }

    fn drift(
        &self,
        repo: &str,
        base: &str,
        touches: &[(String, String)],
    ) -> Result<Option<String>, String> {
        let d = self.repo_dir(repo);
        let remote = out_text(&git(&d, &["ls-remote", "--symref", "origin", "HEAD"]));
        let named = remote.lines().find_map(|l| {
            let rest = l.strip_prefix("ref: refs/heads/")?;
            let (br, tail) = rest.split_once(char::is_whitespace)?;
            (tail.trim_start() == "HEAD" || tail.trim_start().starts_with("HEAD"))
                .then(|| br.to_string())
        });
        let br = named.unwrap_or_else(|| {
            let head = out_text(&git(
                &d,
                &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
            ));
            match head.strip_prefix("origin/").unwrap_or(&head) {
                "" => "main".to_string(),
                b => b.to_string(),
            }
        });
        git(&d, &["fetch", "-q", "origin", &br]);
        if !ok(&git(&d, &["cat-file", "-e", &format!("{base}^{{commit}}")])) {
            return Err(format!("base: {base} is not a commit in {repo}; name one from git -C ../{repo} log origin/{br}"));
        }
        let paths: Vec<String> = touches
            .iter()
            .map(|(g, _)| {
                if g.contains(GLOB) {
                    format!(":(glob){g}")
                } else {
                    g.clone()
                }
            })
            .collect();
        let range = format!("{base}..origin/{br}");
        let mut args = vec!["diff", "--shortstat", range.as_str(), "--"];
        args.extend(paths.iter().map(String::as_str));
        let stat = git(&d, &args);
        if !ok(&stat) {
            let err = stat
                .as_ref()
                .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string())
                .unwrap_or_default();
            let err: String = err.chars().take(200).collect();
            return Err(format!(
                "base: no origin/{br} in {repo} to compare {base} with ({err})"
            ));
        }
        let changed = out_text(&stat);
        if changed.is_empty() {
            return Ok(None);
        }
        let head = out_text(&git(&d, &["rev-parse", &format!("origin/{br}")]));
        let short = |s: &str| s.chars().take(12).collect::<String>();
        let (b, h) = (short(base), short(&head));
        Ok(Some(format!(
            "drift: origin/{br} changed its paths since base {b}: {changed}; read git -C ../{repo} diff {b}..{h}, \
             fix the card, set base: to {h} and run it again"
        )))
    }

    fn transcript(&self, session: &str) -> bool {
        let Some(projects) = home().map(|h| h.join(".claude/projects")) else {
            return false;
        };
        let dirs = fs::read_dir(projects).into_iter().flatten().flatten();
        dirs.flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten())
            .any(|f| {
                let name = f.file_name().to_string_lossy().into_owned();
                name.starts_with(session) && name.ends_with(".jsonl")
            })
    }

    fn watcher(&self, p: &str) -> Option<u32> {
        self.watcher_of(p, &env::current_exe().ok()?)
    }

    fn listening(&self, p: &str) -> bool {
        listening(&self.state, p)
    }

    fn root_file(&self, rel: &str) -> Option<(Vec<u8>, f64)> {
        let f = self.root.join(rel);
        f.is_file()
            .then(|| fs::read(&f).ok().map(|b| (b, mtime(&f))))
            .flatten()
    }

    fn root_append(&self, rel: &str, row: &Value) -> io::Result<()> {
        let f = self.root.join(rel);
        fs::create_dir_all(f.parent().unwrap_or(&self.root))?;
        let mut out = OpenOptions::new().append(true).create(true).open(f)?;
        out.write_all(format!("{}\n", dumps(row, None)).as_bytes())
    }

    fn main_health(&self, p: &str, repos: &[String]) {
        let pidf = self.state.join(p).join("main-health.pid");
        let had = fs::read_to_string(&pidf)
            .ok()
            .and_then(|t| t.trim().parse::<i64>().ok());
        if had.is_some_and(pid_alive) {
            return;
        }
        let prog = match var("SQUAD_MAIN_HEALTH") {
            s if s.is_empty() => self.root.join("bin/main-health"),
            s => PathBuf::from(s),
        };
        let mut cmd = Command::new(prog);
        cmd.arg("--root")
            .arg(&self.root)
            .args(["--project", p])
            .args(repos);
        let log = self.state.join(p).join("logs/main-health.log");
        if let Ok(pid) = self.spawn_quiet(cmd, &log) {
            let _ = fs::write(pidf, format!("{pid}\n"));
        }
    }

    fn progress(&self, w: &Value) -> u64 {
        let session = w
            .get("session")
            .map(py_str)
            .unwrap_or_else(|| "None".into());
        let mine = ClaudeCode::from_env().transcript_bytes(&session);
        let log = w.get("log").and_then(Value::as_str).unwrap_or("");
        let rework = if log.is_empty() {
            0
        } else {
            file_size(&self.root.join(log))
        };
        mine + rework
    }

    fn ask(&self, p: &str, key: &str, w: &Value, runner: &str) -> String {
        let rel = self.shown(&format!("{p}/logs/{key}-ask.log"));
        let field = |k: &str| w.get(k).cloned().unwrap_or(Value::Null);
        let claude = match var("SQUAD_CLAUDE") {
            s if s.is_empty() => "claude".to_string(),
            s => s,
        };
        let args = vec![
            ("worker_role".to_string(), Value::str("ask")),
            ("root".to_string(), Value::str(&self.root.to_string_lossy())),
            ("project".to_string(), Value::str(p)),
            ("key".to_string(), Value::str(key)),
            ("repo".to_string(), field("repo")),
            (
                "deny".to_string(),
                Value::Arr(ASK_DENY.iter().map(|d| Value::str(d)).collect()),
            ),
            ("claude".to_string(), Value::Str(claude)),
            ("session".to_string(), field("session")),
            ("prompt".to_string(), Value::str(ASK)),
            ("sim_udid".to_string(), field("sim_udid")),
        ];
        // ponytail: an adapter that fails asks nothing; the watch pass goes on past the error.
        let Some(prep) = self.adapter(runner, "AgentRunner", "prepare-worker", args) else {
            return rel;
        };
        let argv: Vec<String> = match prep.get("argv") {
            Some(Value::Arr(a)) => a.iter().map(py_str).collect(),
            _ => return rel,
        };
        let Some((prog, rest)) = argv.split_first() else {
            return rel;
        };
        let mut cmd = Command::new(prog);
        cmd.args(rest);
        let diff = prep.get("env").cloned().unwrap_or(Value::Null);
        if let Some(Value::Obj(set)) = diff.get("set") {
            for (k, v) in set {
                cmd.env(k, py_str(v));
            }
        }
        if let Some(Value::Arr(unset)) = diff.get("unset") {
            for k in unset {
                cmd.env_remove(py_str(k));
            }
        }
        let log = self.root.join(&rel);
        let opened = fs::create_dir_all(log.parent().unwrap_or(&self.root))
            .and_then(|_| fs::File::create(&log))
            .and_then(|out| Ok((out, fs::File::create(log.with_extension("err"))?)));
        if let Ok((out, err)) = opened {
            if let Ok(mut child) = cmd
                .current_dir(&self.root)
                .stdin(Stdio::null())
                .stdout(out)
                .stderr(err)
                .process_group(0)
                .spawn()
            {
                std::thread::spawn(move || child.wait());
            }
        }
        rel
    }

    fn ship_held(&self, p: &str, runner: &str) -> Vec<String> {
        if runner.is_empty() {
            return Vec::new();
        }
        let store = FileStore::new(&self.state);
        let mut names: Vec<String> = fs::read_dir(self.state.join(p).join("workers"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".json"))
            .collect();
        names.sort();
        let mut out = Vec::new();
        for name in names {
            let wf = format!("{p}/workers/{name}");
            let w = fence::read(&store, &wf);
            let s = |k: &str| w.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            let truthy = |k: &str| w.get(k).is_some_and(Value::truthy);
            if s("status") != "waits_owner"
                || !truthy("waits_main")
                || truthy("mr_url")
                || !truthy("task_id")
            {
                continue;
            }
            let (repo, task) = (s("repo"), s("task_id"));
            let rows = self.health_rows(&repo);
            if rows.is_empty() {
                continue;
            }
            let Ok(sha) = self.fetched_sha(&repo) else {
                continue;
            };
            if !green_row(upto_sha(&rows, sha.as_deref()), sha.as_deref()) {
                continue;
            }
            let key = match s("key") {
                k if k.is_empty() => name.trim_end_matches(".json").to_string(),
                k => k,
            };
            let dispatch = hex12(&key);
            let attempt = w.get("attempt").and_then(Value::as_f64).unwrap_or(0.0) as i64 + 1;
            let mut next = w.clone();
            next.set("dispatch", Value::str(&dispatch));
            next.set("attempt", Value::int(attempt));
            next.set(
                "retry_of",
                w.get("dispatch").cloned().unwrap_or(Value::Null),
            );
            let was = w.get("dispatch").cloned().unwrap_or(Value::Null);
            let expect = [
                ("dispatch", Want::Is(was)),
                ("status", Want::Is(Value::str("waits_owner"))),
            ];
            if fence::put(&store, &wf, next, &expect).is_err() {
                continue;
            }
            let r = Command::new(self.root.join(runner))
                .arg("--then-ship")
                .arg(&self.root)
                .args([repo.as_str(), task.as_str(), "--"])
                .current_dir(&self.root)
                .stdin(Stdio::null())
                .envs([
                    ("SQUAD_PROJECT", p.to_string()),
                    ("SQUAD_KEY", key.clone()),
                    ("SQUAD_DISPATCH", dispatch.clone()),
                    ("SQUAD_ATTEMPT", attempt.to_string()),
                ])
                .output();
            let shipped = read_json(&self.root.join("runs").join(&task).join("SHIPPED.json"));
            let mut cur = fence::read(&store, &wf);
            if let Value::Obj(m) = &mut cur {
                m.retain(|(k, _)| k != "waits_main" && k != "rework");
            }
            let mine = [("dispatch", Want::Is(Value::str(&dispatch)))];
            let url = shipped.get("mr_url").filter(|u| u.truthy()).map(py_str);
            let line = if let Some(url) = url {
                let merged = shipped
                    .get("merge")
                    .map(py_str)
                    .unwrap_or_default()
                    .starts_with("merged");
                cur.set(
                    "status",
                    Value::str(if merged { "done" } else { "waits_owner" }),
                );
                cur.set("mr_url", Value::str(&url));
                cur.set(
                    "risk",
                    shipped
                        .get("risk")
                        .and_then(|r| r.get("level"))
                        .cloned()
                        .unwrap_or(Value::Null),
                );
                cur.set(
                    "proof",
                    shipped.get("proof").cloned().unwrap_or(Value::Null),
                );
                cur.set(
                    "reason",
                    Value::Str(format!("main is green again: {task} shipped as {url}")),
                );
                format!("{key}: main is green again, shipped {task} ({url})")
            } else {
                let why = match &r {
                    Ok(o) => {
                        let so = String::from_utf8_lossy(&o.stdout).trim().to_string();
                        let said = if so.is_empty() {
                            String::from_utf8_lossy(&o.stderr).trim().to_string()
                        } else {
                            so
                        };
                        let tail: String = said
                            .chars()
                            .rev()
                            .take(300)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .collect();
                        if tail.is_empty() {
                            format!("exit {}", o.status.code().unwrap_or(-1))
                        } else {
                            tail
                        }
                    }
                    Err(e) => e.to_string(),
                };
                cur.set("status", Value::str("stopped"));
                cur.set("finished", Value::str(&iso(wall_now())));
                cur.set(
                    "reason",
                    Value::Str(format!(
                        "main is green again, but {task} did not ship: {why}"
                    )),
                );
                format!("{key}: main is green again, but {task} did not ship")
            };
            if fence::put(&store, &wf, cur, &mine).is_ok() {
                out.push(line);
            }
        }
        out
    }

    fn shown(&self, state_path: &str) -> String {
        let rel = self.state.strip_prefix(&self.root).unwrap_or(&self.state);
        rel.join(state_path).to_string_lossy().into_owned()
    }

    fn not_listening(&self, p: &str) -> String {
        format!(
            "the lead is not listening: open its session (claude attach squad-{p}, or the /squad session); the task \
             waits in inbox/"
        )
    }

    fn stop_session(&self, session: &str) -> Result<(), String> {
        let claude = match var("SQUAD_CLAUDE") {
            s if s.is_empty() => "claude".to_string(),
            s => s,
        };
        let r = Command::new(claude)
            .args(["stop", session])
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("claude stop: {e}"))?;
        if r.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&r.stderr).trim().to_string();
        let said = if err.is_empty() {
            String::from_utf8_lossy(&r.stdout).trim().to_string()
        } else {
            err
        };
        Err(format!("claude stop: {said}"))
    }

    fn outside_size(&self, path: &str) -> Option<u64> {
        fs::metadata(path)
            .ok()
            .filter(fs::Metadata::is_file)
            .map(|m| m.len())
    }

    fn outside_bytes(&self, path: &str) -> io::Result<Vec<u8>> {
        fs::read(path)
    }

    fn hex4(&self) -> String {
        let mut b = [0u8; 2];
        let read =
            fs::File::open("/dev/urandom").and_then(|mut f| io::Read::read_exact(&mut f, &mut b));
        if read.is_err() {
            b = (RandomState::new().hash_one(self.pid()) as u16).to_be_bytes();
        }
        format!("{:02x}{:02x}", b[0], b[1])
    }

    fn secrets(&self, body: &str) -> Vec<String> {
        crate::secrets::secret_kinds(body)
            .into_iter()
            .map(String::from)
            .collect()
    }

    fn local_files(&self, said: &str) -> Vec<String> {
        crate::secrets::local_files(said)
    }

    fn head_ref(&self) -> String {
        ".claude/skills/squad-lead/SKILL.md section 3a".into()
    }

    fn changed(&self, worktree: &str) -> Option<bool> {
        let d = self.root.join(worktree);
        let own_checkout = !worktree.is_empty() && d.join(".git").exists();
        if !own_checkout {
            return None;
        }
        let o = git(&d, &["status", "--porcelain"]);
        ok(&o).then(|| !out_text(&o).is_empty())
    }

    fn request_add(&self, task: &str, said: &str) -> io::Result<()> {
        let run = self.root.join("runs").join(task);
        if task.contains('/') || task.starts_with('.') || !run.is_dir() {
            return Ok(());
        }
        let req = run.join("REQUEST.md");
        let had = fs::metadata(&req).map(|m| m.len()).unwrap_or(0);
        let mut out = OpenOptions::new().append(true).create(true).open(req)?;
        let gap = if had > 0 { "\n" } else { "" };
        out.write_all(format!("{gap}{said}\n").as_bytes())
    }
}

#[cfg(test)]
mod main_judged {
    use super::*;

    fn run(d: &Path, args: &[&str]) -> String {
        let o = Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(d)
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}");
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    struct App {
        root: PathBuf,
        repo: PathBuf,
    }

    impl App {
        fn new(name: &str) -> App {
            let root =
                env::temp_dir().join(format!("squad-main-judged-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("repos/app")).unwrap();
            let rel = format!("{}/repo-app", root.file_name().unwrap().to_string_lossy());
            fs::write(root.join("repos/app/PATH"), format!("{rel}\n")).unwrap();
            let repo = root.join("repo-app");
            fs::create_dir_all(&repo).unwrap();
            run(&repo, &["init", "-q"]);
            App { root, repo }
        }

        fn commit(&self, path: &str) -> String {
            let f = self.repo.join(path);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(
                &f,
                format!("{}\n", fs::read_to_string(&f).unwrap_or_default()),
            )
            .unwrap();
            run(&self.repo, &["add", "-A"]);
            run(&self.repo, &["commit", "-q", "-m", path]);
            let sha = run(&self.repo, &["rev-parse", "HEAD"]);
            run(
                &self.repo,
                &["update-ref", "refs/remotes/origin/main", &sha],
            );
            sha
        }

        fn rows(&self, rows: &[(&str, bool)]) {
            let d = self.root.join("runs/.main-health");
            fs::create_dir_all(&d).unwrap();
            let text: String = rows
                .iter()
                .map(|(sha, red)| {
                    format!("{{\"repo\": \"app\", \"sha\": \"{sha}\", \"red\": {red}}}\n")
                })
                .collect();
            fs::write(d.join("app.jsonl"), text).unwrap();
        }

        fn held(&self) -> String {
            let ops = SystemOps {
                root: self.root.clone(),
                state: self.root.join(".claude/squad"),
            };
            match ops.main_red_in("app", None) {
                None => "start".into(),
                Some(r) if r.get("unjudged").is_some() => {
                    format!("unjudged {}", py_str(r.get("sha").unwrap()))
                }
                Some(r) => format!("red {}", py_str(r.get("sha").unwrap())),
            }
        }
    }

    #[test]
    fn main_judged_records_only_since_a_green_row_start_the_card() {
        let app = App::new("green");
        let a = app.commit("src/app.rs");
        app.commit("metrics/tasks.jsonl");
        app.commit(".claude/squad/app/queue.json");
        app.rows(&[(&a, false)]);
        assert_eq!(app.held(), "start");
    }

    #[test]
    fn main_judged_a_code_file_since_the_row_waits_for_its_own_row() {
        let app = App::new("code");
        let a = app.commit("src/app.rs");
        app.commit("metrics/tasks.jsonl");
        let b = app.commit("src/app.rs");
        app.rows(&[(&a, false)]);
        assert_eq!(app.held(), format!("unjudged {b}"));
    }

    #[test]
    fn main_judged_an_empty_commit_since_the_row_waits_for_its_own_row() {
        let app = App::new("empty");
        let a = app.commit("src/app.rs");
        run(&app.repo, &["commit", "-q", "--allow-empty", "-m", "empty"]);
        let b = run(&app.repo, &["rev-parse", "HEAD"]);
        run(&app.repo, &["update-ref", "refs/remotes/origin/main", &b]);
        app.rows(&[(&a, false)]);
        assert_eq!(app.held(), format!("unjudged {b}"));
    }

    #[test]
    fn main_judged_records_only_since_a_red_row_stay_red_at_it() {
        let app = App::new("red");
        let a = app.commit("src/app.rs");
        app.commit("runs/app-1/STATE.md");
        app.rows(&[(&a, true)]);
        assert_eq!(app.held(), format!("red {a}"));
    }

    #[test]
    fn main_judged_an_unrelated_or_unknown_row_sha_waits_as_today() {
        let app = App::new("unrelated");
        let a = app.commit("src/app.rs");
        let tree = run(&app.repo, &["rev-parse", "HEAD^{tree}"]);
        let lone = run(&app.repo, &["commit-tree", &tree, "-m", "lone"]);
        let b = app.commit("metrics/tasks.jsonl");
        app.rows(&[(&lone, false)]);
        assert_eq!(app.held(), format!("unjudged {b}"));
        app.rows(&[("0000000000000000000000000000000000000000", false)]);
        assert_eq!(app.held(), format!("unjudged {b}"));
        app.rows(&[("--all", false)]);
        assert_eq!(app.held(), format!("unjudged {b}"));
        let later = app.commit("metrics/more.jsonl");
        run(&app.repo, &["update-ref", "refs/remotes/origin/main", &b]);
        app.rows(&[(&a, false), (&later, false)]);
        assert_eq!(app.held(), format!("unjudged {b}"));
    }
}

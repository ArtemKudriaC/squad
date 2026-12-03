use squad_core::json::{dumps, parse, Value};
use squad_core::queue::{Forge, Launch, Load};
use squad_core::{slug, Clock, Store};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const STATE_DIR: &str = ".claude/squad";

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
        fs::create_dir_all(&dir)?;
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        let other = dir.join(format!("{name}{suffix}"));
        Ok((f, other))
    }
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
        let mut out = File::create(&tmp)?;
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

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    }
}

pub fn lease_hook_output(p: &str, key: &str, words: &str) -> String {
    let context = format!(
        "squad: words were added to your card {STATE_DIR}/{p}/cards/{key}.md since your last step, and your \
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

pub struct CommandLaunch {
    pub state: PathBuf,
    pub command: Option<String>,
}

impl Launch for CommandLaunch {
    fn start(&self, p: &str, key: &str) -> Result<(), String> {
        let Some(cmd) = self.command.as_deref().filter(|c| !c.trim().is_empty()) else {
            return Err("no worker command; set SQUAD_WORKER_COMMAND".into());
        };
        let mut argv = cmd.split_whitespace();
        let card = self.state.join(p).join("cards").join(format!("{key}.md"));
        let mut child = Command::new(argv.next().unwrap_or_default())
            .args(argv)
            .arg(card)
            .arg(key)
            .env("SQUAD_PROJECT", p)
            .env("SQUAD_KEY", key)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map_err(|e| format!("{cmd}: {e}"))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

pub const FORGE_TIMEOUT: Duration = Duration::from_secs(30);

pub struct AdapterForge {
    pub root: PathBuf,
    pub command: Option<String>,
    pub timeout: Duration,
}

impl Forge for AdapterForge {
    fn mr_state(&self, repo: &str, url: &str) -> Option<String> {
        let cmd = self.command.as_deref().filter(|_| slug(repo, 61))?;
        let mut argv = cmd.split_whitespace();
        let cwd = self.root.parent().unwrap_or(&self.root).join(repo);
        let ask = Value::Obj(vec![
            ("contract".into(), Value::str("squad.adapter/v1")),
            ("role".into(), Value::str("Forge")),
            ("op".into(), Value::str("mr-state")),
            ("cwd".into(), Value::str(&cwd.to_string_lossy())),
            ("url".into(), Value::str(url)),
        ]);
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
        if !status.success() {
            return None;
        }
        let answer = parse(&out).ok()?;
        answer.get("state")?.as_str().map(String::from)
    }

    fn shipped_mr(&self, task_id: &str) -> Option<String> {
        if !slug(task_id, 120) {
            return None;
        }
        let f = self.root.join("runs").join(task_id).join("SHIPPED.json");
        let v = parse(&fs::read_to_string(f).ok()?).ok()?;
        v.get("mr_url")?
            .as_str()
            .filter(|u| !u.is_empty())
            .map(String::from)
    }
}

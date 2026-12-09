use squad_core::config::{Machine, Schedule, AT_START};
use squad_core::json::{dumps, parse, Value};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Launchd,
    Systemd,
}

impl Kind {
    pub fn from_env() -> Result<Kind, String> {
        match std::env::var("SQUAD_SERVICE_MANAGER").as_deref() {
            Ok("launchd") => Ok(Kind::Launchd),
            Ok("systemd") => Ok(Kind::Systemd),
            Ok(other) if !other.is_empty() => Err(format!(
                "squad: SQUAD_SERVICE_MANAGER is {other:?}, not launchd or systemd"
            )),
            _ if cfg!(target_os = "macos") => Ok(Kind::Launchd),
            _ => Ok(Kind::Systemd),
        }
    }

    fn program(self) -> &'static str {
        match self {
            Kind::Launchd => "launchctl",
            Kind::Systemd => "systemctl",
        }
    }
}

pub struct Units {
    pub kind: Kind,
    pub home: PathBuf,
    pub base: PathBuf,
    pub path_env: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Unit {
    pub name: String,
    pub when: String,
    pub id: String,
    pub files: Vec<(PathBuf, String)>,
    pub log: Option<PathBuf>,
}

impl Units {
    pub fn resolve(&self, from: &Path, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => from.join(path),
        }
    }

    pub fn record_file(&self) -> PathBuf {
        self.home.join(".config/squad/installed.json")
    }

    pub fn units(&self, m: &Machine) -> Vec<Unit> {
        m.schedules.iter().map(|s| self.unit(m, s)).collect()
    }

    fn unit(&self, m: &Machine, s: &Schedule) -> Unit {
        let dir = match m.projects.iter().find(|p| p.name == s.project) {
            Some(p) => self.resolve(&self.base, &p.path),
            None => self.home.clone(),
        };
        let path_env = match m.path.is_empty() {
            true => &self.path_env,
            false => &m.path,
        };
        let mut argv = s.command.clone();
        argv[0] = match argv[0].contains('/') {
            true => self.resolve(&dir, &argv[0]).display().to_string(),
            false => std::env::split_paths(path_env)
                .map(|d| d.join(&argv[0]))
                .find(|f| f.is_file())
                .map_or_else(|| argv[0].clone(), |f| f.display().to_string()),
        };
        let log = (!s.log.is_empty()).then(|| self.resolve(&dir, &s.log));
        let prefix = if s.project.is_empty() {
            "squad"
        } else {
            &s.project
        };
        let start = AT_START.contains(&s.at.as_str());
        let when = match s.every.is_empty() {
            true => format!("at {}", s.at),
            false => format!("every {}", s.every),
        };
        let dir = dir.display().to_string();
        let (id, files, log) = match self.kind {
            Kind::Launchd => {
                let id = format!("local.{prefix}.{}", s.name);
                let log = log.unwrap_or_else(|| {
                    self.home.join(format!("Library/Logs/squad/{}.log", s.name))
                });
                let file = self.home.join(format!("Library/LaunchAgents/{id}.plist"));
                let text = plist(&id, &argv, &dir, path_env, s, start, &log);
                (id, vec![(file, text)], Some(log))
            }
            Kind::Systemd => {
                let base = format!("{prefix}-{}", s.name);
                let at = |ext: &str| self.home.join(format!(".config/systemd/user/{base}.{ext}"));
                let exec: Vec<String> = argv.iter().map(|a| unit_word(a)).collect();
                let mut service = format!(
                    "[Unit]\nDescription=squad {}\n\n[Service]\nType=oneshot\nWorkingDirectory={}\nEnvironment={}\nExecStart={}\n",
                    s.name,
                    unit_escape(&dir),
                    quote_word(&unit_escape(&format!("PATH={path_env}"))),
                    exec.join(" "),
                );
                if let Some(log) = &log {
                    let log = unit_escape(&log.display().to_string());
                    service +=
                        &format!("StandardOutput=append:{log}\nStandardError=append:{log}\n");
                }
                if start {
                    service += "RemainAfterExit=yes\n\n[Install]\nWantedBy=default.target\n";
                    let files = vec![(at("service"), service)];
                    (format!("{base}.service"), files, log)
                } else {
                    let trigger = match s.every.is_empty() {
                        true => format!("OnCalendar=*-*-* {}:00\nPersistent=true", s.at),
                        // The first run one interval after the timer starts, as launchd does without RunAtLoad: a login or a
                        // reboot never fires every `every` job at once.
                        false => format!("OnActiveSec={0}\nOnUnitActiveSec={0}", s.every),
                    };
                    let timer = format!(
                        "[Unit]\nDescription=squad {}\n\n[Timer]\n{trigger}\n\n[Install]\nWantedBy=timers.target\n",
                        s.name
                    );
                    let files = vec![(at("service"), service), (at("timer"), timer)];
                    (format!("{base}.timer"), files, log)
                }
            }
        };
        Unit {
            name: s.name.clone(),
            when,
            id,
            files,
            log,
        }
    }
}

fn plist(
    id: &str,
    argv: &[String],
    dir: &str,
    path_env: &str,
    s: &Schedule,
    start: bool,
    log: &Path,
) -> String {
    let x = |t: &str| {
        t.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let mut o = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n",
    );
    o += &format!("\t<key>Label</key>\n\t<string>{}</string>\n", x(id));
    o += "\t<key>ProgramArguments</key>\n\t<array>\n";
    argv.iter()
        .for_each(|a| o += &format!("\t\t<string>{}</string>\n", x(a)));
    o += "\t</array>\n";
    o += &format!(
        "\t<key>WorkingDirectory</key>\n\t<string>{}</string>\n",
        x(dir)
    );
    o += &format!(
        "\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key>\n\t\t<string>{}</string>\n\t</dict>\n",
        x(path_env)
    );
    if let Some(secs) = seconds(&s.every) {
        o += &format!("\t<key>StartInterval</key>\n\t<integer>{secs}</integer>\n");
    }
    if let Some((h, m)) = s.at.split_once(':') {
        o += &format!(
            "\t<key>StartCalendarInterval</key>\n\t<dict>\n\t\t<key>Hour</key>\n\t\t<integer>{}</integer>\n\t\t<key>Minute</key>\n\t\t<integer>{}</integer>\n\t</dict>\n",
            h.parse::<u8>().unwrap_or(0),
            m.parse::<u8>().unwrap_or(0)
        );
    }
    // Only an `at: login`/`boot` job runs at load. An `every` job waits one interval: a reboot or login that
    // started every interval job at once piled up on a busy machine (ai-core shutdown stall, 2026-12-09).
    if start {
        o += "\t<key>RunAtLoad</key>\n\t<true/>\n";
    }
    let log = x(&log.display().to_string());
    o += &format!("\t<key>StandardOutPath</key>\n\t<string>{log}</string>\n");
    o += &format!("\t<key>StandardErrorPath</key>\n\t<string>{log}</string>\n");
    o + "</dict>\n</plist>\n"
}

pub fn seconds(every: &str) -> Option<u64> {
    let (n, unit) = every.split_at_checked(every.len().checked_sub(1)?)?;
    let mult = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3600,
        "d" => 86400,
        _ => return None,
    };
    Some(n.parse::<u64>().ok()? * mult)
}

fn unit_escape(t: &str) -> String {
    t.replace('%', "%%")
}

fn unit_word(t: &str) -> String {
    quote_word(&unit_escape(t).replace('$', "$$"))
}

fn quote_word(t: &str) -> String {
    let plain = !t.is_empty() && !t.chars().any(|c| c.is_whitespace() || "\"'\\;".contains(c));
    match plain {
        true => t.to_string(),
        false => format!("\"{}\"", t.replace('\\', "\\\\").replace('"', "\\\"")),
    }
}

#[derive(Debug)]
pub struct Step {
    pub op: char,
    pub want: Option<Unit>,
    pub had: Option<Unit>,
}

impl Step {
    pub fn line(&self) -> String {
        let (name, when) = match (&self.want, &self.had) {
            (Some(w), Some(h)) if w.when != h.when => {
                (&w.name, format!("{} -> {}", h.when, w.when))
            }
            (Some(u), _) | (None, Some(u)) => (&u.name, u.when.clone()),
            (None, None) => unreachable!("plan makes no step without a unit"),
        };
        let what = if self.want.is_some() {
            "replaces"
        } else {
            "removes"
        };
        match self.op {
            '!' => format!("! {name} {when}: installed outside squad; apply --force {what} it"),
            op => format!("{op} {name} {when}"),
        }
    }
}

pub fn read_record(file: &Path) -> Result<Vec<Unit>, String> {
    let text = match fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("squad: {}: {e}", file.display())),
    };
    let bad = || format!("squad: {}: not a squad install record", file.display());
    let v = parse(&text).map_err(|_| bad())?;
    let Some(Value::Arr(units)) = v.get("units") else {
        return Err(bad());
    };
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(String::from);
    units
        .iter()
        .map(|u| {
            let Some(Value::Arr(files)) = u.get("files") else {
                return None;
            };
            let files = files
                .iter()
                .map(|f| Some((PathBuf::from(s(f, "path")?), s(f, "text")?)))
                .collect::<Option<_>>()?;
            Some(Unit {
                name: s(u, "name")?,
                when: s(u, "when")?,
                id: s(u, "id")?,
                files,
                log: None,
            })
        })
        .collect::<Option<_>>()
        .ok_or_else(bad)
}

fn write_record(file: &Path, units: &[Unit]) -> Result<(), String> {
    let units = units.iter().map(|u| {
        let files = u.files.iter().map(|(p, t)| {
            Value::Obj(vec![
                ("path".into(), Value::str(&p.display().to_string())),
                ("text".into(), Value::str(t)),
            ])
        });
        Value::Obj(vec![
            ("name".into(), Value::str(&u.name)),
            ("when".into(), Value::str(&u.when)),
            ("id".into(), Value::str(&u.id)),
            ("files".into(), Value::Arr(files.collect())),
        ])
    });
    let v = Value::Obj(vec![("units".into(), Value::Arr(units.collect()))]);
    let err = |e: std::io::Error| format!("{}: {e}", file.display());
    fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(err)?;
    fs::write(file, dumps(&v, Some(1)) + "\n").map_err(err)
}

fn foreign(path: &Path, ours: &[&str]) -> bool {
    match fs::read_to_string(path) {
        Ok(disk) => !ours.contains(&disk.as_str()),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

pub fn plan(want: &[Unit], had: &[Unit]) -> Vec<Step> {
    let mut steps = Vec::new();
    for w in want {
        let h = had.iter().find(|h| h.name == w.name);
        let hand = w.files.iter().any(|(p, text)| {
            let rec = h.and_then(|h| h.files.iter().find(|(f, _)| f == p));
            foreign(p, &[text, rec.map_or(text, |(_, t)| t)])
        });
        let op = match h {
            _ if hand => '!',
            None => '+',
            Some(h)
                if h.id != w.id
                    || h.files != w.files
                    || w.files.iter().any(|(p, _)| !p.exists()) =>
            {
                '~'
            }
            Some(_) => continue,
        };
        steps.push(Step {
            op,
            want: Some(w.clone()),
            had: h.cloned(),
        });
    }
    for h in had
        .iter()
        .filter(|h| !want.iter().any(|w| w.name == h.name))
    {
        let hand = h.files.iter().any(|(p, t)| foreign(p, &[t]));
        steps.push(Step {
            op: if hand { '!' } else { '-' },
            want: None,
            had: Some(h.clone()),
        });
    }
    steps
}

pub trait ServiceManager {
    fn load(&self, u: &Unit) -> Result<(), String>;
    fn unload(&self, id: &str) -> Result<(), String>;
    fn reload(&self) -> Result<(), String>;
}

#[derive(Debug, Default)]
pub struct Probe {
    pub loaded: bool,
    pub last_exit: Option<i64>,
    pub last_run: Option<f64>,
}

pub struct Ctl {
    pub kind: Kind,
    pub program: String,
    pub uid: u32,
}

impl Ctl {
    pub fn from_env(kind: Kind, home: &Path) -> Result<Ctl, String> {
        let uid = fs::metadata(home)
            .map_err(|e| format!("squad: {}: {e}", home.display()))?
            .uid();
        let program = match std::env::var("SQUAD_SERVICE_COMMAND") {
            Ok(p) if !p.is_empty() => p,
            _ if [std::env::temp_dir(), "/tmp".into()]
                .iter()
                .any(|t| home.starts_with(t)) =>
            {
                return Err(format!(
                    "squad: HOME {} is in the temp directory, so this is a test; set SQUAD_SERVICE_COMMAND to a fake {}",
                    home.display(),
                    kind.program()
                ))
            }
            _ => kind.program().into(),
        };
        Ok(Ctl { kind, program, uid })
    }

    fn ask(&self, args: &[&str]) -> Result<(bool, String), String> {
        let cmd = format!("{} {}", self.program, args.join(" "));
        let out = Command::new(&self.program)
            .args(args)
            .output()
            .map_err(|e| format!("{cmd}: {e}"))?;
        if out.status.success() {
            return Ok((true, String::from_utf8_lossy(&out.stdout).into_owned()));
        }
        let err = String::from_utf8_lossy(&out.stderr);
        let why = format!("{cmd}: {} {}", out.status, err.trim());
        Ok((false, why.trim_end().to_string()))
    }

    fn run(&self, args: &[&str]) -> Result<(), String> {
        match self.ask(args)? {
            (true, _) => Ok(()),
            (false, why) => Err(why),
        }
    }

    fn show(&self, unit: &str, props: &[&str]) -> Result<String, String> {
        let mut args = vec!["--user", "show", unit, "--timestamp=unix"];
        props.iter().for_each(|p| args.extend(["-p", p]));
        match self.ask(&args)? {
            (true, text) => Ok(text),
            (false, why) => Err(why),
        }
    }

    pub fn probe(&self, u: &Unit) -> Result<Probe, String> {
        let value = |text: &str, key: &str, sep: &str| {
            let v = text
                .lines()
                .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix(sep));
            v.map(str::to_string)
        };
        let number = |v: Option<String>| {
            let v = v?;
            let end = v
                .find(|c: char| !c.is_ascii_digit() && c != '-')
                .unwrap_or(v.len());
            v[..end].parse::<i64>().ok()
        };
        match self.kind {
            Kind::Launchd => match self.ask(&["print", &format!("gui/{}/{}", self.uid, u.id)])? {
                (true, text) => Ok(Probe {
                    loaded: true,
                    last_exit: number(value(&text, "last exit code", " = ")),
                    last_run: None,
                }),
                (false, _) => Ok(Probe::default()),
            },
            Kind::Systemd => {
                let unit = self.show(&u.id, &["UnitFileState", "ActiveState"])?;
                let is = |k: &str, want: &str| value(&unit, k, "=").as_deref() == Some(want);
                let timer = u.id.strip_suffix(".timer");
                let loaded = is("UnitFileState", "enabled")
                    && (timer.is_none() || is("ActiveState", "active"));
                if !loaded {
                    return Ok(Probe::default());
                }
                let service = timer.map_or_else(|| u.id.clone(), |b| format!("{b}.service"));
                let s = self.show(&service, &["ExecMainStatus", "ExecMainStartTimestamp"])?;
                let last_run =
                    value(&s, "ExecMainStartTimestamp", "=@").and_then(|t| t.parse().ok());
                Ok(Probe {
                    loaded,
                    last_exit: last_run.and(number(value(&s, "ExecMainStatus", "="))),
                    last_run,
                })
            }
        }
    }

    pub fn load_hint(&self, u: &Unit) -> String {
        match self.kind {
            Kind::Launchd => format!(
                "launchctl bootstrap gui/{} {}",
                self.uid,
                u.files[0].0.display()
            ),
            Kind::Systemd => format!("systemctl --user enable --now {}", u.id),
        }
    }

    fn user(&self, args: &[&str]) -> Result<(), String> {
        self.run(&[&["--user"], args].concat())
    }
}

impl ServiceManager for Ctl {
    fn load(&self, u: &Unit) -> Result<(), String> {
        match self.kind {
            Kind::Launchd => {
                let _ = self.unload(&u.id);
                let file = u.files[0].0.display().to_string();
                let args = ["bootstrap", &format!("gui/{}", self.uid), &file];
                // ponytail: bootout returns before launchd lets go of the label; three tries a second apart, not a poll.
                let mut done = self.run(&args);
                for _ in 0..2 {
                    if done.is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    done = self.run(&args);
                }
                done
            }
            Kind::Systemd => {
                self.user(&["daemon-reload"])?;
                self.user(&["enable", &u.id])?;
                self.user(&["restart", &u.id])
            }
        }
    }

    fn unload(&self, id: &str) -> Result<(), String> {
        match self.kind {
            Kind::Launchd => self.run(&["bootout", &format!("gui/{}/{id}", self.uid)]),
            Kind::Systemd => self.user(&["disable", "--now", id]),
        }
    }

    fn reload(&self) -> Result<(), String> {
        match self.kind {
            Kind::Launchd => Ok(()),
            Kind::Systemd => self.user(&["daemon-reload"]),
        }
    }
}

pub fn apply(
    steps: &[Step],
    had: &[Unit],
    force: bool,
    mgr: &dyn ServiceManager,
    record: &Path,
) -> (Vec<String>, Vec<String>) {
    let (mut done, mut errors, mut rec) = (Vec::new(), Vec::new(), had.to_vec());
    let mut removed = false;
    for st in steps {
        if st.op == '!' && !force {
            errors.push(format!("squad: {}", st.line()));
            continue;
        }
        let result = match (&st.want, &st.had) {
            (Some(u), old) => install(u, old.as_ref(), mgr, &mut removed),
            (None, Some(h)) => {
                removed = true;
                let _ = mgr.unload(&h.id);
                h.files
                    .iter()
                    .filter(|(p, _)| p.exists())
                    .try_for_each(|(p, _)| fs::remove_file(p))
                    .map_err(|e| format!("{}: {e}", h.name))
            }
            (None, None) => Ok(()),
        };
        match result {
            Ok(()) => {
                let name = st.want.as_ref().or(st.had.as_ref()).map(|u| &u.name);
                rec.retain(|u| Some(&u.name) != name);
                rec.extend(st.want.clone());
                if let Err(e) = write_record(record, &rec) {
                    errors.push(format!("squad: {e}"));
                    break;
                }
                done.push(st.line());
            }
            Err(e) => errors.push(format!("squad: {e}")),
        }
    }
    if removed {
        if let Err(e) = mgr.reload() {
            errors.push(format!("squad: {e}"));
        }
    }
    (done, errors)
}

fn install(
    u: &Unit,
    old: Option<&Unit>,
    mgr: &dyn ServiceManager,
    removed: &mut bool,
) -> Result<(), String> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {}: {e}", u.name, p.display());
    if let Some(old) = old.filter(|o| o.id != u.id) {
        let _ = mgr.unload(&old.id);
    }
    for (p, _) in old.map_or(&[][..], |o| &o.files[..]) {
        if !u.files.iter().any(|(f, _)| f == p) && p.exists() {
            fs::remove_file(p).map_err(|e| io(p, e))?;
            *removed = true;
        }
    }
    let dirs = u.files.iter().filter_map(|(p, _)| p.parent());
    for dir in dirs.chain(u.log.as_deref().and_then(Path::parent)) {
        fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    for (p, text) in &u.files {
        fs::write(p, text).map_err(|e| io(p, e))?;
    }
    mgr.load(u)
}

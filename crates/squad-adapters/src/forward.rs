use crate::chief_ask::caller_is_agent;
use crate::remote::{allowed, valid_name, Allowed};
use crate::{home, machine_file};
use squad_core::config::{parse_machine, remote_user_ok, Remote};
use squad_core::json::{dumps, Value};
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const LOCAL: [&str; 11] = [
    "update",
    "setup",
    "doctor",
    "pair",
    "devices",
    "remote",
    "remote-serve",
    "--version",
    "--help",
    "-h",
    "help",
];
const REMOTE_COMMAND: &str = "squad-remote";
const DEFAULT_IDENTITY: &str = "~/.config/squad/device_ed25519";
const SOCKET_DIR_MAX: usize = 46;

enum Body {
    None,
    Stdin,
    Bytes(Vec<u8>),
}

fn refuse(why: impl std::fmt::Display) -> ExitCode {
    eprintln!("{why}");
    ExitCode::from(1)
}

pub fn settings() -> Result<Remote, String> {
    let (path, _) = machine_file();
    let Ok(text) = fs::read_to_string(&path) else {
        return Ok(Remote::default());
    };
    let keyed = text.lines().any(|l| {
        let t = l.trim_start();
        t.len() < l.len()
            && t.split_once(':')
                .is_some_and(|(k, _)| k.trim().trim_matches(['"', '\'']) == "remote")
    });
    if !keyed {
        return Ok(Remote::default());
    }
    parse_machine(&text)
        .map(|m| m.remote)
        .map_err(|e| e.in_file(path.display().to_string()).to_string())
}

pub fn identity(r: &Remote) -> Result<PathBuf, String> {
    let t = if r.identity.is_empty() {
        DEFAULT_IDENTITY
    } else {
        &r.identity
    };
    match t.strip_prefix("~/") {
        Some(rest) => home()
            .map(|h| h.join(rest))
            .ok_or_else(|| "squad: HOME is not set".to_string()),
        None => Ok(PathBuf::from(t)),
    }
}

fn user(r: &Remote) -> Result<String, String> {
    if !r.user.is_empty() {
        return Ok(r.user.clone());
    }
    let named = std::env::var("USER").ok().filter(|u| !u.is_empty());
    let name = named.or_else(|| {
        let out = Command::new("/usr/bin/id").arg("-un").output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    });
    name.filter(|n| remote_user_ok(n))
        .ok_or_else(|| "squad: cannot tell the local user name; set spec.remote.user".to_string())
}

fn control_path() -> Option<String> {
    let dir = home()?.join(".config/squad/ssh");
    let text = dir.to_str().filter(|t| t.len() <= SOCKET_DIR_MAX)?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .ok()?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).ok()?;
    Some(format!("{text}/%C"))
}

fn plan(entry: &Allowed, argv: &[String]) -> Result<(Vec<String>, Body), String> {
    let mut out = Vec::new();
    let mut body = Body::None;
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        let hit = entry.paths.iter().find_map(|(flag, stdin_ok)| {
            if arg == flag {
                Some((*flag, *stdin_ok, argv.get(i + 1).map(String::as_str), 2))
            } else {
                let value = arg.strip_prefix(flag)?.strip_prefix('=')?;
                Some((*flag, *stdin_ok, Some(value), 1))
            }
        });
        let Some((flag, stdin_ok, value, used)) = hit else {
            out.push(arg.clone());
            i += 1;
            continue;
        };
        let Some(value) = value else {
            return Err(format!("squad: {flag} needs a value"));
        };
        if !stdin_ok {
            return Err(format!(
                "squad: {flag} names a file on this machine, which a remote squad cannot read; run it on the server or use squad --local"
            ));
        }
        if !matches!(body, Body::None) {
            return Err(format!("squad: {flag} is given twice"));
        }
        body = match value {
            "-" => Body::Stdin,
            path => Body::Bytes(fs::read(path).map_err(|e| format!("squad: {flag} {path}: {e}"))?),
        };
        out.push(flag.to_string());
        out.push("-".into());
        i += used;
    }
    Ok((out, body))
}

fn header(argv: &[String], agent: bool) -> String {
    let list = argv.iter().map(|a| Value::str(a)).collect();
    let v = Value::Obj(vec![
        ("v".into(), Value::int(1)),
        ("argv".into(), Value::Arr(list)),
        ("agent".into(), Value::Bool(agent)),
    ]);
    format!("{}\n", dumps(&v, None))
}

fn ssh(r: &Remote, argv: &[String], body: Body, agent: bool) -> Result<ExitCode, String> {
    let key = identity(r)?;
    let target = format!("{}@{}", user(r)?, r.host);
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "IdentitiesOnly=yes",
        "-i",
    ])
    .arg(&key);
    if let Some(path) = control_path() {
        cmd.args(["-o", "ControlMaster=auto", "-o", "ControlPersist=5m"]);
        cmd.arg("-o").arg(format!("ControlPath={path}"));
    }
    if let Some(port) = r.port {
        cmd.arg("-p").arg(port.to_string());
    }
    cmd.args(["--", &target, REMOTE_COMMAND]);
    let mut child = cmd
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("squad: cannot run ssh: {e}"))?;
    if let Some(mut pipe) = child.stdin.take() {
        let head = header(argv, agent);
        std::thread::spawn(move || {
            let _ = pipe.write_all(head.as_bytes());
            let _ = match body {
                Body::None => Ok(()),
                Body::Bytes(b) => pipe.write_all(&b),
                Body::Stdin => io::copy(&mut io::stdin().lock(), &mut pipe).map(|_| ()),
            };
        });
    }
    let status = child.wait().map_err(|e| format!("squad: ssh: {e}"))?;
    match status.code() {
        Some(255) => {
            eprintln!(
                "squad: could not reach {} over ssh; use squad --local <command> to work on this machine",
                r.host
            );
            Ok(ExitCode::from(255))
        }
        Some(code) => Ok(ExitCode::from(code as u8)),
        None => Err(format!("squad: ssh to {} was stopped by a signal", r.host)),
    }
}

pub fn route(a: Vec<String>) -> Result<Vec<String>, ExitCode> {
    if a.first().map(String::as_str) == Some("--local") {
        return Ok(a[1..].to_vec());
    }
    let Some(word) = a.first().filter(|w| !LOCAL.contains(&w.as_str())) else {
        return Ok(a);
    };
    let remote = settings().map_err(refuse)?;
    if remote.host.is_empty() {
        return Ok(a);
    }
    let Some(entry) = allowed(&a) else {
        return Err(refuse(format!(
            "squad: {word} runs on the server; this machine forwards to {}. Run it there, or use squad --local {word} to run it here",
            remote.host
        )));
    };
    let (argv, body) = plan(entry, &a).map_err(refuse)?;
    let agent = caller_is_agent(Path::new(""), Path::new(""));
    Err(ssh(&remote, &argv, body, agent).unwrap_or_else(refuse))
}

fn keygen(args: &[&str]) -> Result<String, String> {
    let out = Command::new("ssh-keygen")
        .args(args)
        .output()
        .map_err(|e| format!("squad: pair: cannot run ssh-keygen: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("squad: pair: ssh-keygen failed: {}", why.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn public_key(key: &Path) -> Result<String, String> {
    let name = key.display().to_string();
    let mut pub_path = key.as_os_str().to_owned();
    pub_path.push(".pub");
    let line = match fs::read_to_string(&pub_path) {
        Ok(t) => t,
        Err(_) => keygen(&["-y", "-f", &name])?,
    };
    let mut words = line.split_whitespace();
    match (words.next(), words.next()) {
        (Some("ssh-ed25519"), Some(b64)) => Ok(format!("ssh-ed25519 {b64}")),
        _ => Err(format!("squad: pair: {name} is not an ed25519 key")),
    }
}

fn pair_key(r: &Remote) -> Result<String, String> {
    let key = identity(r)?;
    if !key.exists() {
        if let Some(dir) = key.parent().filter(|d| !d.is_dir()) {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|e| format!("squad: pair: {}: {e}", dir.display()))?;
        }
        let name = key.display().to_string();
        keygen(&["-t", "ed25519", "-N", "", "-C", "", "-f", &name])?;
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("squad: pair: {name}: {e}"))?;
    }
    public_key(&key)
}

pub fn pair(a: &[String]) -> ExitCode {
    let json = a.len() == 3 && a[2] == "--json";
    if a.len() != 2 && !json {
        eprintln!("usage: squad pair <name> [--json]");
        return ExitCode::from(2);
    }
    if caller_is_agent(Path::new(""), Path::new("")) {
        return refuse("squad: pair: only the owner pairs a device; an agent may not");
    }
    let name = &a[1];
    if !valid_name(name) {
        return refuse("squad: pair: the name is 1 to 32 characters of a-z, 0-9 and -");
    }
    let key = match settings().and_then(|r| pair_key(&r)) {
        Ok(k) => k,
        Err(e) => return refuse(e),
    };
    let command = format!("squad devices add {name} {key}");
    if json {
        let v = Value::Obj(vec![
            ("name".into(), Value::str(name)),
            ("publicKey".into(), Value::str(&key)),
            ("command".into(), Value::str(&command)),
        ]);
        println!("{}", dumps(&v, None));
    } else {
        println!("{command}");
    }
    ExitCode::SUCCESS
}

pub fn status(a: &[String]) -> ExitCode {
    let json = a.len() == 2 && a[1] == "--json";
    if a.len() != 1 && !json {
        eprintln!("usage: squad remote [--json]");
        return ExitCode::from(2);
    }
    let r = match settings() {
        Ok(r) => r,
        Err(e) => return refuse(e),
    };
    let key = match identity(&r) {
        Ok(k) => k,
        Err(e) => return refuse(e),
    };
    let on = !r.host.is_empty();
    let paired = key.exists();
    let who = user(&r).ok().filter(|_| on);
    if json {
        let text = |t: Option<&str>| t.map_or(Value::Null, Value::str);
        let v = Value::Obj(vec![
            ("remote".into(), Value::Bool(on)),
            ("host".into(), text(Some(r.host.as_str()).filter(|_| on))),
            ("user".into(), text(who.as_deref())),
            (
                "port".into(),
                r.port.map_or(Value::Null, |p| Value::int(i64::from(p))),
            ),
            ("identity".into(), Value::str(&key.display().to_string())),
            ("paired".into(), Value::Bool(paired)),
        ]);
        println!("{}", dumps(&v, None));
    } else if on {
        let state = if paired { "present" } else { "missing" };
        println!("remote: on, {}@{}", who.as_deref().unwrap_or("?"), r.host);
        println!("device key: {state} ({})", key.display());
    } else {
        println!("remote: off");
    }
    ExitCode::SUCCESS
}

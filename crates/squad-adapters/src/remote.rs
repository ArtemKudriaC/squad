use crate::chief_ask::caller_is_agent;
use crate::ops::judge_caller_as;
use crate::{home, machine_file, wall_now, STATE_DIR};
use squad_core::config::parse_machine;
use squad_core::iso;
use squad_core::json::{dumps, parse, Value};
use std::fmt::Display;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub struct Allowed {
    pub words: &'static [&'static str],
    pub paths: &'static [(&'static str, bool)],
}

const fn plain(words: &'static [&'static str]) -> Allowed {
    Allowed { words, paths: &[] }
}

pub const ALLOWED: &[Allowed] = &[
    plain(&["status"]),
    plain(&["snapshot"]),
    plain(&["lead-chat"]),
    plain(&["needs-you"]),
    plain(&["show"]),
    plain(&["sources"]),
    plain(&["config"]),
    plain(&["commands"]),
    plain(&["inbox"]),
    plain(&["history"]),
    plain(&["lead-live"]),
    plain(&["queue"]),
    plain(&["answer"]),
    plain(&["ask"]),
    plain(&["tell"]),
    plain(&["now"]),
    plain(&["decide"]),
    plain(&["undo"]),
    Allowed {
        words: &["card"],
        paths: &[("--body-file", true)],
    },
    Allowed {
        words: &["post"],
        paths: &[("--attach", false)],
    },
    plain(&["read"]),
    plain(&["unread"]),
    plain(&["react"]),
    plain(&["resolve"]),
    plain(&["settle"]),
    plain(&["snooze"]),
    plain(&["schedule"]),
    plain(&["channel"]),
    plain(&["rename"]),
    plain(&["archive"]),
    plain(&["unarchive"]),
    plain(&["start"]),
    plain(&["stop"]),
    plain(&["model"]),
    Allowed {
        words: &["chief", "ask"],
        paths: &[("--attach", false)],
    },
    plain(&["chief", "send"]),
    plain(&["chief", "goals"]),
    plain(&["chief", "memory"]),
    plain(&["chief", "status"]),
    plain(&["chief", "history"]),
];

const TAG: &str = "squad-device:";
const HEADER_MAX: u64 = 1 << 20;

pub fn allowed(argv: &[String]) -> Option<&'static Allowed> {
    ALLOWED.iter().find(|e| {
        argv.len() >= e.words.len() && e.words.iter().zip(argv).all(|(w, a)| *w == a.as_str())
    })
}

pub fn local_path_flag(entry: &Allowed, argv: &[String]) -> Option<&'static str> {
    entry.paths.iter().find_map(|(flag, stdin_ok)| {
        let sent = |v: Option<&str>| v == Some("-") && *stdin_ok;
        let named = argv.iter().enumerate().any(|(i, a)| {
            (a == flag && !sent(argv.get(i + 1).map(String::as_str)))
                || a.strip_prefix(flag)
                    .and_then(|rest| rest.strip_prefix('='))
                    .is_some_and(|v| !sent(Some(v)))
        });
        named.then_some(*flag)
    })
}

pub(crate) fn valid_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn key_field(words: &str) -> Result<&str, String> {
    if words.chars().any(char::is_control) {
        return Err("the key has a control character or a line break".into());
    }
    let mut it = words.split(' ').filter(|w| !w.is_empty());
    if it.next() != Some("ssh-ed25519") {
        return Err("the key must start with ssh-ed25519".into());
    }
    let Some(field) = it.next() else {
        return Err("the key has no base64 field after ssh-ed25519".into());
    };
    let base64 = field
        .bytes()
        .all(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/');
    if !base64 || !(20..=120).contains(&field.len()) {
        return Err("the key field must be 20 to 120 base64 characters".into());
    }
    Ok(field)
}

fn tagged(line: &[u8]) -> Option<&str> {
    let token = line
        .trim_ascii_end()
        .rsplit(|b| *b == b' ' || *b == b'\t')
        .next()?;
    let name = std::str::from_utf8(token).ok()?.strip_prefix(TAG)?;
    let needle = format!("remote-serve --device {name}\" ");
    let ours = line.starts_with(b"restrict,command=\"")
        && line.windows(needle.len()).any(|w| w == needle.as_bytes());
    (valid_name(name) && ours).then_some(name)
}

fn ssh_dir() -> Result<PathBuf, String> {
    home()
        .map(|h| h.join(".ssh"))
        .ok_or_else(|| "squad: HOME is not set".to_string())
}

fn calls_dir() -> Option<PathBuf> {
    home().map(|h| h.join(".config/squad/devices"))
}

fn rewrite(change: impl FnOnce(&mut Vec<Vec<u8>>) -> Result<(), String>) -> Result<(), String> {
    let dir = ssh_dir()?;
    let failed = |e: io::Error| format!("squad: {}: {e}", dir.display());
    if !dir.is_dir() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .map_err(failed)?;
    }
    let lock = OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(dir.join("authorized_keys.lock"))
        .map_err(failed)?;
    lock.lock().map_err(failed)?;
    let mut file = dir.join("authorized_keys");
    if fs::symlink_metadata(&file).is_ok_and(|m| m.is_symlink()) {
        file = fs::canonicalize(&file).map_err(failed)?;
    }
    let bytes = match fs::read(&file) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(failed(e)),
    };
    let mut lines: Vec<Vec<u8>> = bytes
        .split_inclusive(|b| *b == b'\n')
        .map(<[u8]>::to_vec)
        .collect();
    change(&mut lines)?;
    let tmp = file
        .parent()
        .unwrap_or(&dir)
        .join(format!(".authorized_keys.{}.tmp", std::process::id()));
    let written = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(&lines.concat())?;
            f.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, &file));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.map_err(failed)
}

fn command_path() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("squad: the binary's path: {e}"))?;
    let exe = exe
        .to_str()
        .filter(|p| {
            p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "/._+-".contains(c))
        })
        .ok_or_else(|| {
            format!(
                "the binary's path {} has a character outside A-Z a-z 0-9 / . _ + -, which the forced command cannot carry",
                exe.display()
            )
        })?;
    Ok(exe.to_string())
}

pub fn add(name: &str, key: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err("the name is 1 to 32 characters of a-z, 0-9 and -".into());
    }
    let field = key_field(key)?;
    let line = format!(
        "restrict,command=\"{} remote-serve --device {name}\" ssh-ed25519 {field} {TAG}{name}\n",
        command_path()?
    );
    rewrite(|lines| {
        let at = lines.iter().position(|l| tagged(l) == Some(name));
        lines.retain(|l| tagged(l) != Some(name));
        if at.is_none() {
            if let Some(last) = lines.last_mut().filter(|l| !l.ends_with(b"\n")) {
                last.push(b'\n');
            }
        }
        lines.insert(at.unwrap_or(lines.len()), line.into_bytes());
        Ok(())
    })
}

pub fn remove(name: &str) -> Result<(), String> {
    if !valid_name(name) {
        return Err("the name is 1 to 32 characters of a-z, 0-9 and -".into());
    }
    rewrite(|lines| {
        let before = lines.len();
        lines.retain(|l| tagged(l) != Some(name));
        if lines.len() == before {
            return Err(format!("no device named {name}"));
        }
        Ok(())
    })?;
    if let Some(dir) = calls_dir() {
        let _ = fs::remove_file(dir.join(name));
    }
    Ok(())
}

pub struct Device {
    pub name: String,
    pub last_call: Option<String>,
}

pub fn names() -> Result<Vec<String>, String> {
    let file = ssh_dir()?.join("authorized_keys");
    let bytes = match fs::read(&file) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("squad: {}: {e}", file.display())),
    };
    let mut out: Vec<String> = Vec::new();
    for name in bytes.split(|b| *b == b'\n').filter_map(tagged) {
        if !out.iter().any(|n| n == name) {
            out.push(name.to_string());
        }
    }
    Ok(out)
}

pub fn list() -> Result<Vec<Device>, String> {
    let dir = calls_dir();
    Ok(names()?
        .into_iter()
        .map(|name| {
            let last_call = dir
                .as_ref()
                .and_then(|d| fs::read_to_string(d.join(&name)).ok())
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
            Device { name, last_call }
        })
        .collect())
}

fn note_call(name: &str) {
    let Some(dir) = calls_dir() else { return };
    let _ = fs::create_dir_all(&dir)
        .and_then(|()| fs::write(dir.join(name), format!("{}\n", iso(wall_now()))));
}

fn refuse(why: impl Display) -> ExitCode {
    eprintln!("{why}");
    ExitCode::from(1)
}

fn usage() -> ExitCode {
    eprintln!("usage: squad devices [--json] | squad devices add <name> <public key> | squad devices rm <name>");
    ExitCode::from(2)
}

fn show(json: bool) -> ExitCode {
    let devices = match list() {
        Ok(d) => d,
        Err(e) => return refuse(e),
    };
    if json {
        let rows = devices.iter().map(|d| {
            Value::Obj(vec![
                ("name".into(), Value::str(&d.name)),
                (
                    "lastCall".into(),
                    d.last_call.as_deref().map_or(Value::Null, Value::str),
                ),
            ])
        });
        let out = Value::Obj(vec![("devices".into(), Value::Arr(rows.collect()))]);
        println!("{}", dumps(&out, None));
    } else if devices.is_empty() {
        println!("no devices paired");
    }
    if !json {
        for d in &devices {
            println!(
                "{}\tlast call {}",
                d.name,
                d.last_call.as_deref().unwrap_or("never")
            );
        }
    }
    ExitCode::SUCCESS
}

pub fn devices(a: &[String]) -> ExitCode {
    let sub = a.get(1).map(String::as_str);
    let owner_only = |what: &str| {
        caller_is_agent(Path::new(""), Path::new("")).then(|| {
            refuse(format!(
                "squad: devices {}: only the owner {what}; an agent may not",
                sub.unwrap_or_default()
            ))
        })
    };
    match (sub, a.len()) {
        (None, 1) => show(false),
        (Some("--json"), 2) => show(true),
        (Some("add"), 4..) => {
            owner_only("pairs a device").unwrap_or_else(|| match add(&a[2], &a[3..].join(" ")) {
                Ok(()) => {
                    println!("device {} paired", a[2]);
                    ExitCode::SUCCESS
                }
                Err(e) => refuse(format!("squad: devices add: {e}")),
            })
        }
        (Some("rm"), 3) => owner_only("removes a device").unwrap_or_else(|| match remove(&a[2]) {
            Ok(()) => {
                println!("device {} removed", a[2]);
                ExitCode::SUCCESS
            }
            Err(e) => refuse(format!("squad: devices rm: {e}")),
        }),
        _ => usage(),
    }
}

fn read_header() -> Result<Vec<u8>, String> {
    let mut line = Vec::new();
    let stdin = io::stdin();
    let mut lock = stdin.lock();
    let n = (&mut lock)
        .take(HEADER_MAX)
        .read_until(b'\n', &mut line)
        .map_err(|e| format!("stdin: {e}"))?;
    if n == 0 {
        return Err("no request on stdin".into());
    }
    if line.pop() != Some(b'\n') {
        return Err("the header line does not end in a newline".into());
    }
    Ok(line)
}

fn parse_request(line: &[u8]) -> Result<(Vec<String>, bool), String> {
    let text = std::str::from_utf8(line).map_err(|_| "the header is not UTF-8")?;
    let v = parse(text.trim_end_matches('\r')).map_err(|_| "the header is not JSON")?;
    let Value::Obj(fields) = &v else {
        return Err("the header is not a JSON object".into());
    };
    if let Some((k, _)) = fields
        .iter()
        .find(|(k, _)| !["v", "argv", "agent"].contains(&k.as_str()))
    {
        return Err(format!("the header has an unknown field {k:?}"));
    }
    if v.get("v") != Some(&Value::int(1)) {
        return Err("the header version v is not 1".into());
    }
    let Some(Value::Bool(agent)) = v.get("agent") else {
        return Err("the header field agent is not true or false".into());
    };
    let Some(Value::Arr(items)) = v.get("argv") else {
        return Err("the header field argv is not a list".into());
    };
    let argv: Option<Vec<String>> = items
        .iter()
        .map(|i| i.as_str().filter(|s| !s.contains('\0')).map(String::from))
        .collect();
    let argv = argv.ok_or("the header field argv holds something other than text")?;
    if argv.is_empty() {
        return Err("the header field argv is empty".into());
    }
    Ok((argv, *agent))
}

fn path_with(first: &str, old: &str) -> String {
    match old.is_empty() {
        true => first.to_string(),
        false => format!("{first}:{old}"),
    }
}

fn enter_project(argv: &[String]) -> Result<(), String> {
    let pinned = std::env::var_os("SQUAD_ROOT").is_some_and(|r| !r.is_empty());
    let file = machine_file().0;
    let Ok(text) = fs::read_to_string(&file) else {
        return Ok(());
    };
    let m = match parse_machine(&text) {
        Ok(m) => m,
        Err(_) if pinned => return Ok(()),
        Err(e) => return Err(e.in_file(file.display().to_string()).to_string()),
    };
    if !m.path.is_empty() {
        let old = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", path_with(&m.path, &old));
    }
    if pinned {
        return Ok(());
    }
    let named = argv[1..]
        .iter()
        .find_map(|a| m.projects.iter().find(|p| &p.name == a));
    let Some(p) = named.or(m.projects.first()) else {
        return Ok(());
    };
    let dir = match p.path.strip_prefix("~/") {
        Some(rest) => home().unwrap_or_default().join(rest),
        None => file.parent().unwrap_or(Path::new("")).join(&p.path),
    };
    std::env::set_current_dir(&dir).map_err(|e| {
        format!(
            "{}: project {}: path {}: {e}",
            file.display(),
            p.name,
            p.path
        )
    })?;
    let here = std::env::current_dir().unwrap_or(dir);
    if let Some(root) = here.ancestors().find(|d| d.join(STATE_DIR).is_dir()) {
        std::env::set_var("SQUAD_ROOT", root);
    }
    Ok(())
}

pub fn serve(device: &str, run: impl FnOnce(Vec<String>) -> ExitCode) -> ExitCode {
    let stop = |why: String| refuse(format!("squad: remote-serve: {why}"));
    match names() {
        Ok(n) if valid_name(device) && n.iter().any(|d| d == device) => {}
        Ok(_) => return stop(format!("no device named {device}")),
        Err(e) => return stop(e),
    }
    if io::stdin().is_terminal() {
        return stop("stdin is a terminal; send a request".into());
    }
    let (argv, agent) = match read_header().and_then(|l| parse_request(&l)) {
        Ok(r) => r,
        Err(e) => return stop(e),
    };
    let Some(entry) = allowed(&argv) else {
        return stop(format!("{} is not allowed remotely", argv[0]));
    };
    if let Some(flag) = local_path_flag(entry, &argv) {
        return stop(format!(
            "{flag} names a local path; send - and the text on stdin"
        ));
    }
    let local_agent = caller_is_agent(Path::new(""), Path::new(""));
    if let Err(e) = enter_project(&argv) {
        return stop(e);
    }
    note_call(device);
    judge_caller_as(agent || local_agent);
    run(argv)
}

#[cfg(test)]
mod tests {
    use super::path_with;

    #[test]
    fn the_machine_path_goes_in_front_of_the_old_one() {
        assert_eq!(path_with("/a:/b", "/usr/bin"), "/a:/b:/usr/bin");
        assert_eq!(path_with("/a", ""), "/a");
    }
}

use crate::jail::{real, resolve, Scope};
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const LAUNCHD_AGENTS: &str = r"^/private/(tmp|var/run)/com\.apple\.launchd\.[^/]+/Listeners$";
const OFF: &str = "start squad outside it, or set spec.worker.jail: off in squad.yaml";

pub(crate) fn usable(tool: PathBuf) -> Result<Option<PathBuf>, String> {
    let o = Command::new(&tool)
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("the worker jail could not start {}: {e}", tool.display()))?;
    let err = String::from_utf8_lossy(&o.stderr);
    match o.status.code() {
        Some(0) => Ok(Some(tool)),
        Some(71) if err.contains("sandbox_apply") => Err(format!(
            "the worker jail could not start: squad runs inside another sandbox, where sandbox-exec cannot start its own; {OFF}"
        )),
        _ => Err(format!(
            "the worker jail could not start {}: {}; {OFF}",
            tool.display(),
            Some(err.trim())
                .filter(|e| !e.is_empty())
                .map_or_else(|| o.status.to_string(), String::from)
        )),
    }
}

fn quote(p: &Path) -> String {
    let s = p.to_string_lossy();
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

fn rule(head: &str, filters: impl IntoIterator<Item = String>) -> Option<String> {
    let f: Vec<String> = filters.into_iter().collect();
    (!f.is_empty()).then(|| format!("({head} {})", f.join(" ")))
}

fn under<'a>(ps: impl IntoIterator<Item = &'a PathBuf>) -> Vec<String> {
    ps.into_iter()
        .map(|p| format!("(subpath {})", quote(p)))
        .collect()
}

pub(crate) fn profile(s: &Scope) -> String {
    let r = resolve(s, Path::new("/tmp"));
    let own_tmp = Some(real(&env::temp_dir())).filter(|t| t.starts_with("/private/var/folders"));
    let tmp: Vec<PathBuf> = [PathBuf::from("/dev"), real(Path::new("/tmp"))]
        .into_iter()
        .chain(own_tmp)
        .collect();
    let hide: Vec<PathBuf> = r.hide.iter().map(|p| real(p)).collect();
    let sockets = under(&hide)
        .into_iter()
        .map(|p| format!("(remote unix-socket {p})"));
    let launchd = format!("(remote unix-socket (path-regex #\"{LAUNCHD_AGENTS}\"))");
    let rules = [
        Some("(version 1)".to_string()),
        Some("(allow default)".into()),
        Some("(deny file-write*)".into()),
        rule("allow file-write*", under(&tmp)),
        rule("deny file-write*", under([&r.home, &r.project])),
        rule(
            "allow file-write*",
            under([&r.run].into_iter().chain(&r.writable)),
        ),
        rule("deny file-read* file-write*", under(&hide)),
        rule(
            "deny network-outbound",
            [launchd].into_iter().chain(sockets),
        ),
    ];
    rules.into_iter().flatten().collect::<Vec<_>>().join("\n") + "\n"
}

pub(crate) fn args(tool: &Path, s: &Scope) -> Vec<String> {
    let mut out = vec![
        tool.to_string_lossy().into_owned(),
        "-p".into(),
        profile(s),
        "/usr/bin/env".into(),
    ];
    for k in ["SSH_AUTH_SOCK", "SSH_AGENT_PID"] {
        out.extend(["-u".into(), k.into()]);
    }
    out
}

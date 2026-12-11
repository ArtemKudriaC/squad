//! `squad update`: install the newest squad from its git repository with cargo.
//!
//! The latest commit comes from `git ls-remote -- <source> HEAD`; the installed one from cargo's own record,
//! `$CARGO_HOME/.crates2.json`. Equal commits mean nothing to do. Otherwise `cargo install --git=<source> --locked
//! --force squad-cli` builds and replaces the binary. `CARGO_NET_GIT_FETCH_WITH_CLI=true` makes cargo fetch with the
//! system git, so a private repository works with the same ssh key or credential helper `git clone` uses.

use crate::home;
use std::fs;
use std::os::fd::AsFd;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The repository `squad update` installs from, unless `--source` or `SQUAD_UPDATE_SOURCE` names another.
pub const SOURCE: &str = env!("CARGO_PKG_REPOSITORY");

/// The addresses to try for the default source: https first, then the same GitHub repository over ssh, so a
/// private repository works with either a credential helper or an ssh key.
pub fn defaults() -> Vec<String> {
    let mut out = vec![SOURCE.to_string()];
    if let Some(path) = SOURCE.strip_prefix("https://github.com/") {
        out.push(format!("git@github.com:{path}.git"));
    }
    out
}

fn cargo_home() -> Option<PathBuf> {
    std::env::var_os("CARGO_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".cargo")))
}

/// The commit of the squad-cli cargo installed from git, or None (not installed, or installed from a path).
pub fn installed() -> Option<String> {
    let text = fs::read_to_string(cargo_home()?.join(".crates2.json")).ok()?;
    // A key looks like "squad-cli 0.1.0 (git+https://host/repo#<sha>)".
    let at = text.find("\"squad-cli ")?;
    let key = &text[at + 1..];
    let key = &key[..key.find('"')?];
    let (_, sha) = key.strip_suffix(')')?.rsplit_once('#')?;
    (sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit())).then(|| sha.to_string())
}

pub fn check_source(s: &str) -> Result<(), String> {
    let plain = !s.is_empty()
        && !s.starts_with('-')
        && !s.chars().any(|c| c.is_whitespace() || c.is_control());
    let url = |rest: &str| !rest.is_empty() && !rest.starts_with('/');
    let scp = s.strip_prefix("git@").is_some_and(|r| {
        r.split_once(':').is_some_and(|(host, path)| {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
                && !path.is_empty()
                && !path.starts_with('-')
                && !path.contains(['#', '?'])
        })
    });
    let ok = plain
        && (s.strip_prefix("https://").is_some_and(url)
            || s.strip_prefix("ssh://").is_some_and(url)
            || scp);
    if ok {
        Ok(())
    } else {
        Err("the source must be an https:// or ssh:// address or git@host:path".into())
    }
}

pub fn latest(source: &str) -> Result<String, String> {
    check_source(source)?;
    let out = Command::new("git")
        .args(["ls-remote", "--", source, "HEAD"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout);
    match text.split_whitespace().next() {
        Some(sha) if out.status.success() && sha.chars().all(|c| c.is_ascii_hexdigit()) => {
            Ok(sha.to_string())
        }
        _ => Err(format!(
            "{}git ls-remote {source} HEAD found no commit",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .map(|l| format!("{l}\n"))
                .collect::<String>()
        )),
    }
}

fn cargo_url(source: &str) -> String {
    match source.strip_prefix("git@").and_then(|r| r.split_once(':')) {
        Some((host, path)) => format!("ssh://git@{host}/{}", path.trim_start_matches('/')),
        None => source.to_string(),
    }
}

/// Build and install squad-cli from `source`. cargo's output goes to stderr, so stdout stays one result.
pub fn install(source: &str) -> Result<(), String> {
    check_source(source)?;
    let err = std::io::stderr()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|e| e.to_string())?;
    let status = Command::new("cargo")
        .args([
            "install",
            &format!("--git={}", cargo_url(source)),
            "--locked",
            "--force",
            "squad-cli",
        ])
        .env("CARGO_NET_GIT_FETCH_WITH_CLI", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::from(err))
        .status()
        .map_err(|e| format!("cannot run cargo (install Rust from https://rustup.rs): {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("cargo install failed ({status})"))
    }
}

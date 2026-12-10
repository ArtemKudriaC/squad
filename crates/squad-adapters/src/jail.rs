use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub const NO_BWRAP: &str =
    "the worker jail needs bwrap (bubblewrap), on PATH or in /usr/bin: install it, \
or set spec.worker.jail: off in squad.yaml to run the agent without a jail";

const SYSTEM_DIRS: [&str; 3] = ["/usr/local/bin", "/usr/bin", "/bin"];
const CREDENTIAL_DIRS: [&str; 8] = [
    ".ssh",
    ".aws",
    ".config/gh",
    ".config/glab-cli",
    ".kube",
    ".gnupg",
    ".config/gcloud",
    ".azure",
];
const CREDENTIAL_FILES: [&str; 2] = [".netrc", ".git-credentials"];
const XDG_AGENT_SOCKETS: [&str; 4] = [
    "ssh-agent.socket",
    "gnupg/S.gpg-agent.ssh",
    "keyring/ssh",
    "gcr/ssh",
];

pub struct Scope<'a> {
    pub home: &'a Path,
    pub project: &'a Path,
    pub runs: &'a Path,
    pub run: &'a Path,
    pub writable: &'a [PathBuf],
    pub hidden: &'a [PathBuf],
}

pub fn search_dirs() -> Vec<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    env::split_paths(&path)
        .chain(SYSTEM_DIRS.map(PathBuf::from))
        .collect()
}

pub fn tool(on: bool, linux: bool, dirs: &[PathBuf]) -> Result<Option<PathBuf>, String> {
    if !on || !linux {
        return Ok(None);
    }
    let run = |p: &PathBuf| {
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    };
    match dirs.iter().map(|d| d.join("bwrap")).find(run) {
        Some(b) => Ok(Some(b)),
        None => Err(NO_BWRAP.to_string()),
    }
}

pub fn args(bwrap: &Path, s: &Scope) -> Vec<String> {
    let mut out: Vec<String> = vec![bwrap.to_string_lossy().into_owned()];
    let add = |out: &mut Vec<String>, flag: &str, from: &Path, to: &Path| {
        if to.is_absolute() && fs::symlink_metadata(to).is_ok() {
            out.extend([
                flag.into(),
                from.to_string_lossy().into(),
                to.to_string_lossy().into(),
            ]);
        }
    };
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let (home, project, runs, run) = (real(s.home), real(s.project), real(s.runs), real(s.run));
    let tmp = Path::new("/tmp");
    add(&mut out, "--ro-bind", Path::new("/"), Path::new("/"));
    add(&mut out, "--dev-bind", Path::new("/dev"), Path::new("/dev"));
    add(&mut out, "--bind", tmp, tmp);
    add(&mut out, "--ro-bind", &home, &home);
    add(&mut out, "--ro-bind", &project, &project);
    let others = fs::read_dir(&runs)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| *p != run);
    let mut hide: Vec<PathBuf> = others.collect();
    add(&mut out, "--bind", &run, &run);
    for w in s.writable.iter().map(|w| real(w)) {
        add(&mut out, "--bind", &w, &w);
    }
    hide.extend(
        CREDENTIAL_DIRS
            .iter()
            .chain(&CREDENTIAL_FILES)
            .map(|c| home.join(c)),
    );
    let xdg = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
    hide.extend(
        xdg.iter()
            .flat_map(|x| XDG_AGENT_SOCKETS.map(|k| x.join(k))),
    );
    hide.extend(env::var_os("SSH_AUTH_SOCK").map(PathBuf::from));
    let agents = fs::read_dir(tmp).into_iter().flatten().flatten();
    hide.extend(agents.map(|e| e.path()).filter(|p| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("ssh-"))
    }));
    hide.extend(s.hidden.iter().map(|h| real(h)));
    for p in hide.into_iter().filter(|p| p.is_absolute()) {
        match fs::metadata(&p) {
            Ok(m) if m.is_dir() => {
                let p = p.to_string_lossy().into_owned();
                out.extend(["--tmpfs".into(), p.clone(), "--remount-ro".into(), p]);
            }
            Ok(_) => add(&mut out, "--ro-bind", Path::new("/dev/null"), &p),
            Err(_) => {}
        }
    }
    for k in ["SSH_AUTH_SOCK", "SSH_AGENT_PID"] {
        out.extend(["--unsetenv".into(), k.into()]);
    }
    out.extend(["--die-with-parent".into(), "--".into()]);
    out
}

pub fn tracked(dir: &Path, globs: &[String]) -> Result<Vec<PathBuf>, String> {
    if globs.is_empty() {
        return Ok(Vec::new());
    }
    let specs = globs.iter().map(|g| format!(":(glob){g}"));
    let o = Command::new("git")
        .args(["ls-files", "-z", "--"])
        .args(specs)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git ls-files: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "git ls-files in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&o.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout)
        .split('\0')
        .filter(|f| !f.is_empty())
        .map(PathBuf::from)
        .collect())
}

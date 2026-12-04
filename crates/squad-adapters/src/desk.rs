use crate::ops::SystemOps;
use crate::AdapterForge;
use squad_core::json::{py_str, Value};
use squad_core::owner::{mr_number, Desk, Resume};
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

pub struct SystemDesk {
    pub ops: SystemOps,
    pub forge: AdapterForge,
}

fn gitlab(url: &str) -> bool {
    url.contains("/-/merge_requests/")
}

fn on_path(prog: &str) -> bool {
    if prog.contains('/') {
        return Path::new(prog).is_file();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).any(|d| d.join(prog).is_file())
}

impl SystemDesk {
    // ponytail: no 120 s timeout on a forge command (Python's forge_run has one); a hung gh or glab hangs decide.
    fn forge_run(&self, repo: &str, argv: &[&str]) -> Result<(), String> {
        let mut cmd = Command::new(argv[0]);
        cmd.args(&argv[1..]);
        let dir = self.forge.repo_dir(repo);
        if dir.is_dir() {
            cmd.current_dir(dir);
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        let both = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        let both: Vec<char> = both.trim().chars().collect();
        let tail: String = both[both.len().saturating_sub(400)..].iter().collect();
        out.status.success().then_some(()).ok_or(tail)
    }

    fn git(&self, args: &[&str], stdin: &str) -> (bool, String, String) {
        let child = Command::new("git")
            .arg("-C")
            .arg(&self.ops.root)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut child) = child else {
            return (false, String::new(), "git did not start".into());
        };
        if let Some(mut i) = child.stdin.take() {
            let _ = io::Write::write_all(&mut i, stdin.as_bytes());
        }
        match child.wait_with_output() {
            Ok(o) => (
                o.status.success(),
                String::from_utf8_lossy(&o.stdout).into_owned(),
                String::from_utf8_lossy(&o.stderr).into_owned(),
            ),
            Err(e) => (false, String::new(), e.to_string()),
        }
    }
}

impl Desk for SystemDesk {
    fn runs(&self) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(self.ops.root.join("runs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn mr_infos(&self, asks: &[(String, String)]) -> Vec<Option<Value>> {
        std::thread::scope(|sc| {
            let jobs: Vec<_> = asks
                .iter()
                .map(|(repo, url)| sc.spawn(move || self.forge.answer("mr-info", repo, url)))
                .collect();
            jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
        })
    }

    fn description(&self, repo: &str, url: &str) -> Option<String> {
        let answer = self.forge.answer("mr-description", repo, url)?;
        answer.get("description")?.as_str().map(String::from)
    }

    fn ready(&self, repo: &str, url: &str) -> Result<(), String> {
        match gitlab(url) {
            true => self.forge_run(repo, &["glab", "mr", "update", &mr_number(url), "--ready"]),
            false => self.forge_run(repo, &["gh", "pr", "ready", url]),
        }
    }

    fn merge(&self, repo: &str, url: &str) -> Result<(), String> {
        match gitlab(url) {
            true => self.forge_run(repo, &["glab", "mr", "merge", url, "--squash", "--yes"]),
            false => self.forge_run(
                repo,
                &["gh", "pr", "merge", url, "--rebase", "--delete-branch"],
            ),
        }
    }

    fn close(&self, repo: &str, url: &str, reason: &str) -> Result<(), String> {
        if !gitlab(url) {
            return self.forge_run(repo, &["gh", "pr", "close", url, "--comment", reason]);
        }
        let n = mr_number(url);
        self.forge_run(repo, &["glab", "mr", "close", &n])?;
        let _ = self.forge_run(repo, &["glab", "mr", "note", &n, "-m", reason]);
        Ok(())
    }

    fn write(&self, rel: &str, text: &str) -> io::Result<()> {
        let f = self.ops.root.join(rel);
        fs::create_dir_all(f.parent().unwrap_or(&self.ops.root))?;
        fs::write(f, text)
    }

    fn resume(&self, r: &Resume) -> Result<u32, String> {
        let claude = match std::env::var("SQUAD_CLAUDE") {
            Ok(c) if !c.is_empty() => c,
            _ => "claude".into(),
        };
        if !on_path(&claude) {
            return Err(format!("no {claude} to resume the session with"));
        }
        let args = vec![
            ("worker_role".to_string(), Value::str("rework")),
            (
                "root".to_string(),
                Value::str(&self.ops.root.to_string_lossy()),
            ),
            ("project".to_string(), Value::str(&r.project)),
            ("repo".to_string(), Value::str(&r.project)),
            ("task_id".to_string(), Value::str(&r.task_id)),
            ("claude".to_string(), Value::Str(claude)),
            ("session".to_string(), Value::str(&r.session)),
            ("prompt".to_string(), Value::str(&r.prompt)),
        ];
        let prep = self
            .ops
            .adapter(&r.runner, "AgentRunner", "prepare-worker", args)
            .ok_or("AgentRunner prepare-worker failed")?;
        let argv: Vec<String> = match prep.get("argv") {
            Some(Value::Arr(a)) if !a.is_empty() => a.iter().map(py_str).collect(),
            _ => return Err("AgentRunner prepare-worker gave no argv".into()),
        };
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]).envs(r.env.iter().cloned());
        let diff = prep.get("env").cloned().unwrap_or(Value::Null);
        if let Some(Value::Obj(set)) = diff.get("set") {
            cmd.envs(set.iter().map(|(k, v)| (k, py_str(v))));
        }
        if let Some(Value::Arr(unset)) = diff.get("unset") {
            unset.iter().for_each(|k| {
                cmd.env_remove(py_str(k));
            });
        }
        let log = self.ops.root.join(&r.log);
        let err = |e: io::Error| e.to_string();
        fs::create_dir_all(log.parent().unwrap_or(&self.ops.root)).map_err(err)?;
        let out = fs::File::create(&log).map_err(err)?;
        let child = cmd
            .current_dir(&self.ops.root)
            .stdin(Stdio::null())
            .stderr(out.try_clone().map_err(err)?)
            .stdout(out)
            .process_group(0)
            .spawn()
            .map_err(err)?;
        let pid = child.id();
        std::thread::spawn(move || {
            let mut child = child;
            child.wait()
        });
        Ok(pid)
    }

    fn apply_patch(&self, rel: &str, diff: &str, message: &str) -> (String, String) {
        let failed = |m: String| ("failed".to_string(), m);
        let (_, numstat, _) = self.git(&["apply", "--numstat", "-"], diff);
        let files: Vec<&str> = numstat
            .lines()
            .filter_map(|l| l.rsplit('\t').next())
            .collect();
        if files != [rel] {
            let named = match files.is_empty() {
                true => "nothing git apply reads".to_string(),
                false => files.join(", "),
            };
            return failed(format!("the diff may change only {rel}; it names {named}"));
        }
        let (ok, _, err) = self.git(&["apply", "-"], diff);
        if !ok {
            return failed(format!(
                "the diff no longer applies to {rel}, which changed since the proposal: {}",
                err.trim()
            ));
        }
        let (mut ok, mut out, mut err) = self.git(&["add", "--", rel], "");
        if ok {
            (ok, out, err) = self.git(&["commit", "-q", "-m", message, "--", rel], "");
        }
        if !ok {
            self.git(&["reset", "-q", "--", rel], "");
            self.git(&["apply", "-R", "-"], diff);
            let why = if err.trim().is_empty() { out } else { err };
            return failed(format!(
                "git commit failed, so {rel} is back as it was: {}",
                why.trim()
            ));
        }
        let (_, head, _) = self.git(&["rev-parse", "--short", "HEAD"], "");
        (
            "applied".into(),
            format!("{rel} committed as {}", head.trim()),
        )
    }

    fn home_repo(&self) -> String {
        let name = self.ops.root.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    fn session(&self) -> String {
        std::env::var("CLAUDE_CODE_SESSION_ID").unwrap_or_default()
    }
}

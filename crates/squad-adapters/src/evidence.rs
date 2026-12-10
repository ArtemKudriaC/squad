use crate::{wall_now, FileStore, SystemClock, STATE_DIR};
use squad_core::config::{self, VerifyStep, STEP_TIMEOUT_S};
use squad_core::json::{dumps, py_float, Value};
use squad_core::{iso, Engine};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

pub const TIMED_OUT: i32 = 124;
pub const DID_NOT_START: i32 = 127;

struct Ran {
    exit: i32,
    timed_out: bool,
    secs: f64,
}

pub fn run(root: &Path, p: &str, task: &str, repo: Option<&str>) -> ExitCode {
    match bundle(root, p, task, repo) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("squad evidence: {p}/{task}: {why}");
            ExitCode::from(1)
        }
    }
}

fn bundle(root: &Path, p: &str, task: &str, repo: Option<&str>) -> Result<String, String> {
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: crate::yaml::node,
    };
    let repo = match repo {
        Some(r) => r.to_string(),
        None => match engine.config(p).map_err(|e| e.to_string())?.repos[..] {
            [ref only] => only.clone(),
            _ => return Err("name the repo with --repo: spec.repos lists none or several".into()),
        },
    };
    if repo.is_empty() || repo.contains('/') || repo.starts_with('.') {
        return Err(format!("repo {repo:?} is not a plain name"));
    }
    let file = root
        .join(STATE_DIR)
        .join(p)
        .join("repos")
        .join(format!("{repo}.yaml"));
    let text = fs::read_to_string(&file).map_err(|e| {
        format!(
            "no {}: its `verify:` list names the repo's checks ({e})",
            file.display()
        )
    })?;
    let steps = config::verify_steps(crate::yaml::node, &text)
        .map_err(|e| e.in_file(file.display().to_string()).to_string())?;
    if steps.is_empty() {
        return Err(format!("{} lists no `verify:` steps", file.display()));
    }

    let run = root.join(engine.pipeline(p).runs).join(task);
    let wt = run.join("worktree");
    if !wt.join(".git").exists() {
        return Err(format!("no worktree at {}", wt.display()));
    }
    let main = match git(root, &["rev-parse", "--verify", "-q", "origin/HEAD"]) {
        Ok(sha) => sha,
        Err(_) => git(root, &["rev-parse", "HEAD"])?,
    };
    let base = git(&wt, &["merge-base", "HEAD", &main])?;
    let head = git(&wt, &["rev-parse", "HEAD"])?;
    let porcelain = git(&wt, &["status", "--porcelain"])?;
    let diff_stat = git(&wt, &["diff", "--stat", &base])?;
    let changed = format!(
        "{}\n{}",
        git(&wt, &["diff", "--name-only", &base])?,
        git(&wt, &["ls-files", "--others", "--exclude-standard"])?
    );
    let state = fs::read_to_string(run.join("STATE.md"))
        .unwrap_or_default()
        .replace("\r\n", "\n");
    for old in ["evidence.json", "EVIDENCE.md"] {
        match fs::remove_file(run.join(old)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(format!("{old}: {e}"))
            }
            _ => {}
        }
    }
    let logs = run.join("verify");
    fs::create_dir_all(&logs).map_err(|e| format!("{}: {e}", logs.display()))?;

    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for s in &steps {
        let log = format!("verify/{}.log", s.name);
        let r = step(&s.run, &wt, &run.join(&log), s.timeout_s)?;
        lines.push(format!(
            "- {}: {} · log `{log}`",
            s.name,
            said(&r, s.timeout_s)
        ));
        rows.push(step_json(s, &r, &log));
    }
    let mut out = vec![
        ("repo".to_string(), Value::str(&repo)),
        ("task_id".into(), Value::str(task)),
        ("generated".into(), Value::str(&iso(wall_now()))),
        ("generator".into(), Value::str("squad evidence")),
        ("worktree".into(), Value::str(&wt.to_string_lossy())),
        (
            "tested_sha".into(),
            Value::Obj(vec![
                ("base".into(), Value::str(&base)),
                ("head".into(), Value::str(&head)),
            ]),
        ),
        (
            "done_condition".into(),
            Value::str(section(&state, "done_condition").trim()),
        ),
        ("steps".into(), Value::Arr(rows)),
        (
            "changed".into(),
            Value::Arr(
                changed
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(Value::str)
                    .collect(),
            ),
        ),
        ("diff_stat".into(), Value::str(&diff_stat)),
        ("porcelain".into(), Value::str(&porcelain)),
    ];
    let check = section(&state, "check");
    let field = |k: &str| {
        check
            .lines()
            .find_map(|l| l.strip_prefix(k).map(str::trim))
            .filter(|v| !v.is_empty())
    };
    let check_line = match field("command:") {
        Some(cmd) => {
            let files: Vec<&str> = field("files:")
                .unwrap_or("")
                .split([',', ' ', '\t'])
                .filter(|f| !f.is_empty())
                .collect();
            let (value, line) = check_run(cmd, &files, &wt, &run, &base)?;
            out.push(("check".into(), value));
            line
        }
        None => "- none: STATE.md has no `## check` with a `command:` line".into(),
    };

    let json = run.join("evidence.json");
    fs::write(&json, dumps(&Value::Obj(out), Some(1)) + "\n")
        .map_err(|e| format!("{}: {e}", json.display()))?;
    let md = format!(
        "# Evidence: {task}\n\ngenerated {} by `squad evidence` · repo `{repo}` · base `{base}` · worktree `{}`\n\n\
         ## Verify\n\nsource: `{}`\n\n{}\n\n## Check\n\n{check_line}\n",
        iso(wall_now()),
        wt.display(),
        file.display(),
        lines.join("\n"),
    );
    fs::write(run.join("EVIDENCE.md"), md).map_err(|e| format!("EVIDENCE.md: {e}"))?;
    Ok(format!("{} written", json.display()))
}

fn check_run(
    cmd: &str,
    files: &[&str],
    wt: &Path,
    run: &Path,
    base: &str,
) -> Result<(Value, String), String> {
    let logs = run.join("check");
    fs::create_dir_all(&logs).map_err(|e| format!("{}: {e}", logs.display()))?;
    let tree = step(cmd, wt, &logs.join("tree.log"), STEP_TIMEOUT_S)?;
    let scratch = run.join("base");
    let scratch_s = scratch.to_string_lossy().into_owned();
    let drop_scratch = || {
        let _ = git(wt, &["worktree", "remove", "--force", &scratch_s]);
        let _ = fs::remove_dir_all(&scratch);
        let _ = git(wt, &["worktree", "prune"]);
    };
    drop_scratch();
    let head = git(wt, &["worktree", "add", "-q", "--detach", &scratch_s, base]).and_then(|_| {
        for f in files {
            if f.starts_with('/') || f.split('/').any(|part| part == "..") {
                return Err(format!("check file {f} is outside the worktree"));
            }
            let to = scratch.join(f);
            if let Some(dir) = to.parent() {
                fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            fs::copy(wt.join(f), &to).map_err(|e| format!("check file {f}: {e}"))?;
        }
        step(cmd, &scratch, &run.join("check/base.log"), STEP_TIMEOUT_S)
    });
    drop_scratch();
    let mut v = vec![
        ("command".to_string(), Value::str(cmd)),
        (
            "files".into(),
            Value::Arr(files.iter().map(|f| Value::str(f)).collect()),
        ),
        ("against".into(), Value::str(base)),
        ("tree_exit".into(), Value::int(tree.exit.into())),
    ];
    let base_said = match &head {
        Ok(h) => {
            v.push(("head_exit".into(), Value::int(h.exit.into())));
            format!("base {}", said(h, STEP_TIMEOUT_S))
        }
        Err(why) => {
            v.push(("head_exit".into(), Value::Null));
            v.push(("head_error".into(), Value::str(why)));
            format!("base did not run: {why}")
        }
    };
    let line = format!(
        "- `{cmd}`: worktree {} · {base_said} · logs `check/tree.log`, `check/base.log`",
        said(&tree, STEP_TIMEOUT_S)
    );
    Ok((Value::Obj(v), line))
}

fn step_json(s: &VerifyStep, r: &Ran, log: &str) -> Value {
    let status = match (r.timed_out, r.exit) {
        (true, _) => "timed out",
        (false, 0) => "ok",
        _ => "failed",
    };
    Value::Obj(vec![
        ("label".into(), Value::str(&s.name)),
        ("command".into(), Value::str(&s.run)),
        ("exit".into(), Value::int(r.exit.into())),
        ("status".into(), Value::str(status)),
        ("log".into(), Value::str(log)),
        (
            "secs".into(),
            Value::Num(py_float((r.secs * 10.0).round() / 10.0)),
        ),
        ("timeout_s".into(), Value::int(s.timeout_s as i64)),
        ("timed_out".into(), Value::Bool(r.timed_out)),
    ])
}

fn said(r: &Ran, limit: u64) -> String {
    match r.timed_out {
        true => format!("timed out after {limit}s, killed (exit {})", r.exit),
        false => format!("exit {} in {:.1}s", r.exit, r.secs),
    }
}

fn section(md: &str, name: &str) -> String {
    let head = format!("## {name}");
    md.lines()
        .skip_while(|l| l.trim_end() != head)
        .skip(1)
        .take_while(|l| !l.starts_with("## "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn step(cmd: &str, dir: &Path, log: &Path, limit_s: u64) -> Result<Ran, String> {
    let out = File::create(log).map_err(|e| format!("{}: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = match cfg!(target_os = "macos") {
        true => {
            let mut c = Command::new("caffeinate");
            c.args(["-d", "-i", "-u", "bash"]);
            c
        }
        false => Command::new("bash"),
    };
    c.args(["-o", "pipefail", "-c", cmd])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .process_group(0);
    let t0 = Instant::now();
    let mut child = match c.spawn() {
        Ok(child) => child,
        Err(e) => {
            if let Ok(mut f) = OpenOptions::new().append(true).open(log) {
                let _ = writeln!(f, "squad evidence: the step did not start: {e}");
            }
            return Ok(Ran {
                exit: DID_NOT_START,
                timed_out: false,
                secs: 0.0,
            });
        }
    };
    let group = |child: &Child| {
        if let Ok(pid) = i32::try_from(child.id()) {
            unsafe { crate::kill(-pid, 9) };
        }
    };
    let limit = Duration::from_secs(limit_s);
    loop {
        match child.try_wait() {
            Err(e) => {
                group(&child);
                let _ = child.wait();
                return Err(format!("`{cmd}`: {e}"));
            }
            Ok(Some(st)) => {
                let exit = st.code().unwrap_or(128 + st.signal().unwrap_or(0));
                let secs = t0.elapsed().as_secs_f64();
                return Ok(Ran {
                    exit,
                    timed_out: false,
                    secs,
                });
            }
            Ok(None) if t0.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                group(&child);
                let _ = child.kill();
                let _ = child.wait();
                if let Ok(mut f) = OpenOptions::new().append(true).open(log) {
                    let _ = writeln!(f, "\nsquad evidence: timeout after {limit_s}s, step killed");
                }
                return Ok(Ran {
                    exit: TIMED_OUT,
                    timed_out: true,
                    secs: t0.elapsed().as_secs_f64(),
                });
            }
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git {}: {e}", args[0]))?;
    match o.status.success() {
        true => Ok(String::from_utf8_lossy(&o.stdout).trim_end().to_string()),
        false => Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        )),
    }
}

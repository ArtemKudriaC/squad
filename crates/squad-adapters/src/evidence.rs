use crate::{wall_now, FileStore, SystemClock, STATE_DIR};
use squad_core::cmds::record_path;
use squad_core::config::{self, VerifyStep, STEP_TIMEOUT_S};
use squad_core::json::{dumps, parse, py_float, Value};
use squad_core::verdict::{proves_nothing_on_head, test_path};
use squad_core::{iso, Engine};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

pub const TIMED_OUT: i32 = 124;
pub const DID_NOT_START: i32 = 127;

pub(crate) struct Ran {
    pub exit: i32,
    pub timed_out: bool,
    pub secs: f64,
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
    let file = repo_file(root, p, &repo);
    let text = fs::read_to_string(&file).map_err(|e| {
        format!(
            "no {}: its `verify:` list names the repo's checks ({e})",
            file.display()
        )
    })?;
    let RepoChecks {
        steps,
        protected,
        immutable,
    } = parse_repo(&file, &text)?;
    if steps.is_empty() {
        return Err(format!("{} lists no `verify:` steps", file.display()));
    }

    let run = root.join(engine.pipeline(p).runs).join(task);
    let wt = run.join("worktree");
    if !wt.join(".git").exists() {
        return Err(format!("no worktree at {}", wt.display()));
    }
    let base = base_of(root, &wt)?;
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
    let check = section(&state, "check");
    let field = |k: &str| {
        check
            .lines()
            .find_map(|l| l.strip_prefix(k).map(str::trim))
            .filter(|v| !v.is_empty())
    };
    let files: Vec<&str> = field("files:")
        .unwrap_or("")
        .split([',', ' ', '\t'])
        .filter(|f| !f.is_empty())
        .collect();
    let (failed, flagged) = control_files(&wt, &base, &protected, &immutable, &repo, &files)?;
    let gate_lines: Vec<String> = [("FAILED", &failed), ("FLAG", &flagged)]
        .iter()
        .flat_map(|(said, gs)| gs.iter().map(move |(g, _, d)| format!("- {said} {g}: {d}")))
        .collect();
    let gates = Value::Obj(vec![
        ("failed".into(), Value::Arr(gates_of(&failed))),
        ("flagged".into(), Value::Arr(gates_of(&flagged))),
    ]);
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
    let check_line = match field("command:") {
        Some(cmd) => {
            let (value, line) = check_run(cmd, &files, &wt, &run, &base)?;
            out.push(("check".into(), value));
            line
        }
        None => "- none: STATE.md has no `## check` with a `command:` line".into(),
    };
    out.push(("gates".into(), gates));

    let json = run.join("evidence.json");
    fs::write(&json, dumps(&Value::Obj(out), Some(1)) + "\n")
        .map_err(|e| format!("{}: {e}", json.display()))?;
    let md = format!(
        "# Evidence: {task}\n\ngenerated {} by `squad evidence` · repo `{repo}` · base `{base}` · worktree `{}`\n\n\
         ## Verify\n\nsource: `{}`\n\n{}\n\n## Check\n\n{check_line}\n\n## Control files\n\n{}\n",
        iso(wall_now()),
        wt.display(),
        file.display(),
        lines.join("\n"),
        match gate_lines.is_empty() {
            true => "- none: no protected, immutable or weakened test path in the diff".to_string(),
            false => gate_lines.join("\n"),
        },
    );
    fs::write(run.join("EVIDENCE.md"), md).map_err(|e| format!("EVIDENCE.md: {e}"))?;
    Ok(format!("{} written", json.display()))
}

/// The repo file `<state>/<p>/repos/<repo>.yaml`.
pub(crate) fn repo_file(root: &Path, p: &str, repo: &str) -> std::path::PathBuf {
    root.join(STATE_DIR)
        .join(p)
        .join("repos")
        .join(format!("{repo}.yaml"))
}

pub(crate) struct RepoChecks {
    pub steps: Vec<VerifyStep>,
    pub protected: Vec<String>,
    pub immutable: Vec<String>,
}

/// A repo file's `verify:` steps and its `protected:` and `immutable:` globs.
pub(crate) fn parse_repo(file: &Path, text: &str) -> Result<RepoChecks, String> {
    let at = |e: config::ConfigError| e.in_file(file.display().to_string()).to_string();
    let globs = |key: &str| config::path_globs(crate::yaml::node, text, key).map_err(at);
    Ok(RepoChecks {
        steps: config::verify_steps(crate::yaml::node, text).map_err(at)?,
        protected: globs("protected")?,
        immutable: globs("immutable")?,
    })
}

/// The commit a run's tree branched from: the merge-base with `origin/HEAD`, else the checkout's `HEAD`.
pub(crate) fn base_of(root: &Path, wt: &Path) -> Result<String, String> {
    let main = match git(root, &["rev-parse", "--verify", "-q", "origin/HEAD"]) {
        Ok(sha) => sha,
        Err(_) => git(root, &["rev-parse", "HEAD"])?,
    };
    git(wt, &["merge-base", "HEAD", &main])
}

pub(crate) type Found = Vec<(&'static str, String, String)>;

/// What the tree changed against the base that a run must not touch: `(failed, flagged)` gate findings.
pub(crate) fn control_files(
    wt: &Path,
    base: &str,
    protected: &[String],
    immutable: &[String],
    repo: &str,
    files: &[&str],
) -> Result<(Found, Found), String> {
    let rules = format!("repos/{repo}.yaml");
    let (mut failed, mut flagged) = (Vec::new(), Vec::new());
    for (status, path) in statuses(wt, base)? {
        let hit = |globs: &[String]| {
            globs
                .iter()
                .find(|g| record_path(&path, std::slice::from_ref(g)))
                .cloned()
        };
        if let Some(g) = hit(protected) {
            let detail = format!(
                "`{path}` matches protected `{g}` in {rules}: a run never edits the CI, deploy or verify \
                 config that judges it; revert it (git checkout {base} -- {path})"
            );
            failed.push(("protected", path.clone(), detail));
        }
        if let Some(g) = hit(immutable).filter(|_| status != "A") {
            let how = if status == "D" { "deleted" } else { "modified" };
            let detail = format!(
                "`{path}` matches immutable `{g}` in {rules} and exists at base, but was {how}: add a new file instead"
            );
            failed.push(("immutable", path.clone(), detail));
        }
        if status != "A" && (test_path(&path) || files.contains(&path.as_str())) {
            if let Some(detail) = weakened(wt, base, &status, &path)? {
                flagged.push(("tests", path.clone(), detail));
            }
        }
    }
    Ok((failed, flagged))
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
    let lock_file = run.join("check.lock");
    let now = lock_of(cmd, files, wt)?;
    let locked = match fs::read_to_string(&lock_file) {
        Ok(t) => Some(parse(&t).ok().filter(|l| matches!(l, Value::Obj(_)))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", lock_file.display())),
    };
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
            if outside(f) {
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
    let lock_changed: Vec<Value> = match &locked {
        Some(Some(l)) => moved(l, &now).iter().map(|m| Value::str(m)).collect(),
        Some(None) => vec![Value::str("check.lock unreadable")],
        // ponytail: a deleted check.lock re-locks silently; keep a lock history beside it if a run ever deletes it.
        None => {
            let proved =
                matches!(&head, Ok(h) if !proves_nothing_on_head(&Value::int(h.exit.into())));
            if tree.exit == 0 && !tree.timed_out && proved {
                fs::write(&lock_file, dumps(&now, Some(1)) + "\n")
                    .map_err(|e| format!("{}: {e}", lock_file.display()))?;
            }
            Vec::new()
        }
    };
    let mut v = vec![
        ("command".to_string(), Value::str(cmd)),
        (
            "files".into(),
            Value::Arr(files.iter().map(|f| Value::str(f)).collect()),
        ),
        ("against".into(), Value::str(base)),
        ("tree_exit".into(), Value::int(tree.exit.into())),
        ("lock_changed".into(), Value::Arr(lock_changed)),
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

fn outside(f: &str) -> bool {
    f.starts_with('/') || f.split('/').any(|part| part == "..")
}

fn lock_of(cmd: &str, files: &[&str], wt: &Path) -> Result<Value, String> {
    let mut digests = Vec::new();
    for f in files.iter().filter(|f| !outside(f)) {
        let blob = match wt.join(f).is_file() {
            true => git(wt, &["hash-object", "--", f])?,
            false => "missing".into(),
        };
        digests.push((f.to_string(), Value::Str(blob)));
    }
    Ok(Value::Obj(vec![
        ("command".into(), Value::str(cmd)),
        ("files".into(), Value::Obj(digests)),
    ]))
}

fn moved(locked: &Value, now: &Value) -> Vec<String> {
    let mut out: Vec<String> = match locked.get("command") == now.get("command") {
        true => Vec::new(),
        false => vec!["command".into()],
    };
    if let (Some(Value::Obj(was)), Some(is)) = (locked.get("files"), now.get("files")) {
        out.extend(
            was.iter()
                .filter(|(f, d)| is.get(f) != Some(d))
                .map(|(f, _)| f.clone()),
        );
    }
    out
}

fn statuses(wt: &Path, base: &str) -> Result<Vec<(String, String)>, String> {
    let tracked = git(wt, &["diff", "--name-status", "--no-renames", "-z", base])?;
    let mut parts = tracked.split('\0').filter(|p| !p.is_empty());
    let mut out = Vec::new();
    while let (Some(st), Some(path)) = (parts.next(), parts.next()) {
        out.push((st[..1].to_string(), path.to_string()));
    }
    let untracked = git(wt, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    out.extend(
        untracked
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(|p| ("A".to_string(), p.to_string())),
    );
    Ok(out)
}

fn asserts(line: &str) -> bool {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|w| w.starts_with("assert") || matches!(w, "expect" | "verify" | "should"))
}

fn weakened(wt: &Path, base: &str, status: &str, path: &str) -> Result<Option<String>, String> {
    if status == "D" {
        return Ok(Some(format!(
            "test file `{path}` deleted: restore it and make it pass"
        )));
    }
    let patch = git(wt, &["diff", base, "--", &format!(":(literal){path}")])?;
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    for l in patch.lines().skip_while(|l| !l.starts_with("@@")) {
        if let Some(r) = l.strip_prefix('-') {
            removed.push(r.trim());
        } else if let Some(a) = l.strip_prefix('+') {
            added.push(a.trim());
        }
    }
    let count = |ls: &[&str]| ls.iter().filter(|l| asserts(l)).count();
    let lost = count(&removed).saturating_sub(count(&added));
    let gone: Vec<&&str> = removed
        .iter()
        .filter(|l| asserts(l) && !added.contains(l))
        .collect();
    Ok(match (lost, gone.first()) {
        (0, None) => None,
        (0, Some(first)) => Some(format!(
            "{} existing assertion line(s) changed in `{path}`, first: {first}: restore it and fix the code",
            gone.len()
        )),
        (n, _) => Some(format!(
            "net {n} assertion line(s) removed from `{path}`: keep them and fix the code"
        )),
    })
}

fn gates_of(found: &[(&str, String, String)]) -> Vec<Value> {
    let mut names: Vec<&str> = Vec::new();
    for (g, _, _) in found {
        if !names.contains(g) {
            names.push(g);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let (files, details): (Vec<&str>, Vec<&str>) = found
                .iter()
                .filter(|(g, _, _)| *g == name)
                .map(|(_, f, d)| (f.as_str(), d.as_str()))
                .unzip();
            Value::Obj(vec![
                ("gate".into(), Value::str(name)),
                ("file".into(), Value::Str(files.join(", "))),
                ("detail".into(), Value::Str(details.join("; "))),
            ])
        })
        .collect()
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

pub(crate) fn step(cmd: &str, dir: &Path, log: &Path, limit_s: u64) -> Result<Ran, String> {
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

pub(crate) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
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

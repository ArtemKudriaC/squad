use squad_core::iso;
use squad_core::json::{parse, Value};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FAKE_SERVICE_MANAGER_ANSWERS_PRINT_AND_SHOW_FROM_STATE_DIR: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/ctl.log"
case "$1" in
  print) f="$d/state/${2##*/}"; [ -f "$f" ] || { echo "Could not find service" >&2; exit 113; }; cat "$f" ;;
  --user) if [ "$2" = show ]; then f="$d/state/$3"; if [ -f "$f" ]; then cat "$f"; else printf 'UnitFileState=\nActiveState=inactive\n'; fi; fi ;;
esac
exit 0
"#;

const MACHINE: &str = "apiVersion: squad/v1
kind: Machine
metadata:
  name: mac
spec:
  schedules:
  - name: auto-push
    every: 10m
    command: [bin/auto-push]
    project: acme
    log: queue/log/auto-push.log
  - name: nightly-suites
    at: \"01:30\"
    command: [bin/nightly-suites]
    project: acme
    log: queue/log/nightly-suites.log
  - name: squad-revive
    at: login
    command: [bin/squad, revive]
    project: acme
    log: queue/log/squad-revive.log
  projects:
  - name: acme
    path: ~/work/acme
  path: /usr/bin:/bin
";

const SQUAD_YAML: &str = "apiVersion: squad/v1\nkind: Squad\nspec:\n  workers:\n    max: 2\n";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-doctor-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("work/acme/queue/log")).unwrap();
    fs::create_dir_all(d.join("work/acme/.claude/squad/acme")).unwrap();
    fs::create_dir_all(d.join("state")).unwrap();
    fs::create_dir_all(d.join(".config/squad")).unwrap();
    fs::write(
        d.join("work/acme/.claude/squad/acme/squad.yaml"),
        SQUAD_YAML,
    )
    .unwrap();
    fs::write(d.join(".config/squad/machine.yaml"), MACHINE).unwrap();
    let fake = d.join("fake-ctl");
    fs::write(
        &fake,
        FAKE_SERVICE_MANAGER_ANSWERS_PRINT_AND_SHOW_FROM_STATE_DIR,
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn squad(home: &Path, manager: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SQUAD_MACHINE")
        .env("SQUAD_SERVICE_MANAGER", manager)
        .env("SQUAD_SERVICE_COMMAND", home.join("fake-ctl"))
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn touch(f: &Path, at: u64) {
    if !f.exists() {
        fs::write(f, "").unwrap();
    }
    let file = fs::File::options().write(true).open(f).unwrap();
    file.set_modified(UNIX_EPOCH + Duration::from_secs(at))
        .unwrap();
}

fn log(home: &Path, job: &str) -> PathBuf {
    home.join(format!("work/acme/queue/log/{job}.log"))
}

fn plist(home: &Path, job: &str) -> PathBuf {
    home.join(format!("Library/LaunchAgents/local.acme.{job}.plist"))
}

fn uid(home: &Path) -> u32 {
    fs::metadata(home).unwrap().uid()
}

fn applied_and_each_job_exited_0_and_logged_secs_ago(name: &str, ago: u64) -> PathBuf {
    let home = tmp(name);
    let o = squad(&home, "launchd", &["apply"]);
    assert!(o.status.success(), "{}", err(&o));
    let ran = now() - ago;
    for job in ["auto-push", "nightly-suites", "squad-revive"] {
        loaded(&home, job, "0");
        touch(&log(&home, job), ran);
    }
    home
}

fn loaded(home: &Path, job: &str, exit: &str) {
    let text =
        format!("local.acme.{job} = {{\n\tstate = not running\n\tlast exit code = {exit}\n}}\n");
    fs::write(home.join(format!("state/local.acme.{job}")), text).unwrap();
}

fn lines(o: &Output) -> Vec<String> {
    out(o).lines().map(String::from).collect()
}

#[test]
fn all_jobs_installed_loaded_and_recent_give_exit_0_and_one_ok_line_per_job() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("ok", 300);
    let o = squad(&home, "launchd", &["doctor"]);
    let logged_at = fs::metadata(log(&home, "auto-push")).unwrap().mtime();
    let at = iso(logged_at as f64);
    assert_eq!(err(&o), "");
    assert_eq!(
        out(&o),
        format!(
            "ok auto-push every 10m: last run {at}\nok nightly-suites at 01:30: last run {at}\nok squad-revive at login: last run {at}\n"
        )
    );
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn a_job_within_2x_its_interval_is_ok_and_past_it_is_late_with_the_time() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("late", 0);
    touch(&log(&home, "auto-push"), now() - 19 * 60);
    let o = squad(&home, "launchd", &["doctor"]);
    assert!(out(&o).starts_with("ok auto-push every 10m"), "{}", out(&o));
    let old = now() - 21 * 60;
    touch(&log(&home, "auto-push"), old);
    let night = now() - 3 * 86400;
    touch(&log(&home, "nightly-suites"), night);
    touch(&log(&home, "squad-revive"), night);
    let o = squad(&home, "launchd", &["doctor"]);
    let lines = lines(&o);
    assert_eq!(
        lines[0],
        format!(
            "FAIL auto-push every 10m: last run {}, over 2x its interval 10m; see {}",
            iso(old as f64),
            log(&home, "auto-push").display()
        )
    );
    assert_eq!(
        lines[1],
        format!(
            "FAIL nightly-suites at 01:30: last run {}, over 2x its interval 1d; see {}",
            iso(night as f64),
            log(&home, "nightly-suites").display()
        )
    );
    assert_eq!(
        lines[2],
        format!("ok squad-revive at login: last run {}", iso(night as f64)),
        "a login job runs once per login, so it is never late"
    );
    assert_eq!(lines.len(), 3);
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn each_failure_is_one_line_naming_the_job_and_the_fix() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("fail", 60);
    fs::remove_file(plist(&home, "auto-push")).unwrap();
    fs::remove_file(home.join("state/local.acme.nightly-suites")).unwrap();
    loaded(&home, "squad-revive", "1");
    let o = squad(&home, "launchd", &["doctor"]);
    assert_eq!(
        out(&o),
        format!(
            "FAIL auto-push every 10m: not installed; run `squad apply`\n\
             FAIL nightly-suites at 01:30: not loaded; run `launchctl bootstrap gui/{} {}`\n\
             FAIL squad-revive at login: last exit 1; see {}\n",
            uid(&home),
            plist(&home, "nightly-suites").display(),
            log(&home, "squad-revive").display()
        )
    );
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn a_unit_edited_after_apply_or_never_run_since_install_is_a_failure() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("edited", 60);
    fs::write(plist(&home, "auto-push"), "<plist/>\n").unwrap();
    fs::remove_file(log(&home, "nightly-suites")).unwrap();
    let installed_at = now() - 3 * 86400;
    touch(&plist(&home, "nightly-suites"), installed_at);
    let o = squad(&home, "launchd", &["doctor"]);
    let lines = lines(&o);
    assert_eq!(
        lines[0],
        "FAIL auto-push every 10m: the installed unit differs from machine.yaml; run `squad plan`, then `squad apply`"
    );
    assert_eq!(
        lines[1],
        format!(
            "FAIL nightly-suites at 01:30: no run since install at {}, over 2x its interval 1d; see {}",
            iso(installed_at as f64),
            log(&home, "nightly-suites").display()
        )
    );
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn a_launchd_job_that_never_exited_is_not_a_failure() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("never-exited", 60);
    loaded(&home, "squad-revive", "(never exited)");
    let o = squad(&home, "launchd", &["doctor"]);
    assert!(out(&o).contains("ok squad-revive at login"), "{}", out(&o));
    assert_eq!(o.status.code(), Some(0));
}

#[test]
fn an_invalid_project_squad_yaml_is_a_failure_with_its_file_and_line() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("bad-project", 60);
    let f = home.join("work/acme/.claude/squad/acme/squad.yaml");
    fs::write(
        &f,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  wrkers: 4\n",
    )
    .unwrap();
    let o = squad(&home, "launchd", &["doctor"]);
    let lines = lines(&o);
    assert_eq!(
        lines[0],
        format!("FAIL {}:4: unknown key spec.wrkers", f.display())
    );
    assert_eq!(lines.len(), 4, "the jobs are still checked: {lines:?}");
    assert!(lines[1..].iter().all(|l| l.starts_with("ok ")), "{lines:?}");
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn an_invalid_or_missing_machine_yaml_is_a_failure_with_its_file_and_line() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("bad-machine", 60);
    let f = home.join(".config/squad/machine.yaml");
    fs::write(
        &f,
        "apiVersion: squad/v1\nkind: Machine\nspec:\n  workers:\n    max: 0\n",
    )
    .unwrap();
    let o = squad(&home, "launchd", &["doctor"]);
    assert_eq!(
        out(&o),
        format!(
            "FAIL {}:5: spec.workers.max is 0, not a whole number from 1 to 20\n",
            f.display()
        )
    );
    assert_eq!(o.status.code(), Some(1));
    fs::remove_file(&f).unwrap();
    let o = squad(&home, "launchd", &["doctor"]);
    assert_eq!(
        out(&o),
        format!("FAIL {}: does not exist; run `squad setup`\n", f.display())
    );
    assert_eq!(o.status.code(), Some(1));
}

fn json_rows_as_text_lines(text: &str) -> Vec<String> {
    let Value::Arr(rows) = parse(text).unwrap() else {
        panic!("not a list: {text}")
    };
    let s = |r: &Value, k: &str| r.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    rows.iter()
        .map(|r| {
            let status = match s(r, "status").as_str() {
                "ok" => "ok",
                "fail" => "FAIL",
                other => panic!("status {other}"),
            };
            let when = match s(r, "when") {
                w if w.is_empty() => w,
                w => format!(" {w}"),
            };
            let fix = match r.get("fix") {
                Some(Value::Null) => String::new(),
                Some(Value::Str(f)) => format!("; {f}"),
                other => panic!("fix {other:?}"),
            };
            format!("{status} {}{when}: {}{fix}", s(r, "name"), s(r, "what"))
        })
        .collect()
}

#[test]
fn json_gives_the_same_rows() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("json", 60);
    fs::remove_file(plist(&home, "auto-push")).unwrap();
    loaded(&home, "squad-revive", "3");
    let f = home.join("work/acme/.claude/squad/acme/squad.yaml");
    fs::write(
        &f,
        "apiVersion: squad/v1\nkind: Squad\nspec:\n  wrkers: 4\n",
    )
    .unwrap();
    let text = squad(&home, "launchd", &["doctor"]);
    let json = squad(&home, "launchd", &["doctor", "--json"]);
    let lines = lines(&text);
    assert_eq!(lines.len(), 4, "{lines:?}");
    assert_eq!(json_rows_as_text_lines(&out(&json)), lines);
    assert_eq!(json.status.code(), Some(1));
    let ok = applied_and_each_job_exited_0_and_logged_secs_ago("json-ok", 60);
    let json = squad(&ok, "launchd", &["doctor", "--json"]);
    assert_eq!(json_rows_as_text_lines(&out(&json)).len(), 3);
    assert_eq!(json.status.code(), Some(0));
}

type Snapshot = BTreeMap<PathBuf, (Vec<u8>, i64, u32)>;

fn snapshot_except_ctl_log(dir: &Path, out: &mut Snapshot) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.file_name().unwrap() == "ctl.log" {
            continue;
        }
        let m = fs::symlink_metadata(&p).unwrap();
        if m.is_dir() {
            snapshot_except_ctl_log(&p, out);
        }
        let bytes = if m.is_file() {
            fs::read(&p).unwrap()
        } else {
            Vec::new()
        };
        out.insert(p, (bytes, m.mtime(), m.mode()));
    }
}

#[test]
fn doctor_never_changes_anything() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("read-only", 60);
    fs::remove_file(plist(&home, "auto-push")).unwrap();
    fs::remove_file(home.join("state/local.acme.nightly-suites")).unwrap();
    loaded(&home, "squad-revive", "1");
    fs::remove_file(home.join("ctl.log")).unwrap();
    let mut before = Snapshot::new();
    snapshot_except_ctl_log(&home, &mut before);
    for args in [&["doctor"][..], &["doctor", "--json"]] {
        assert_eq!(squad(&home, "launchd", args).status.code(), Some(1));
    }
    let mut after = Snapshot::new();
    snapshot_except_ctl_log(&home, &mut after);
    assert!(before == after, "doctor changed files");
    let calls = fs::read_to_string(home.join("ctl.log")).unwrap();
    assert!(!calls.is_empty());
    assert!(
        calls.lines().all(|l| l.starts_with("print gui/")),
        "doctor only asks: {calls}"
    );
}

#[test]
fn systemd_units_are_read_with_systemctl_show() {
    let home = tmp("systemd");
    let o = squad(&home, "systemd", &["apply"]);
    assert!(o.status.success(), "{}", err(&o));
    fs::remove_file(home.join("ctl.log")).unwrap();
    let ran = now() - 120;
    let state = |unit: &str, text: String| fs::write(home.join("state").join(unit), text).unwrap();
    state(
        "acme-auto-push.timer",
        "UnitFileState=enabled\nActiveState=active\n".into(),
    );
    state(
        "acme-auto-push.service",
        format!("ExecMainStatus=0\nExecMainStartTimestamp=@{ran}\n"),
    );
    state(
        "acme-nightly-suites.timer",
        "UnitFileState=enabled\nActiveState=inactive\n".into(),
    );
    state(
        "acme-squad-revive.service",
        format!(
            "UnitFileState=enabled\nActiveState=failed\nExecMainStatus=2\nExecMainStartTimestamp=@{ran}\n"
        ),
    );
    let o = squad(&home, "systemd", &["doctor"]);
    assert_eq!(
        out(&o),
        format!(
            "ok auto-push every 10m: last run {at}\n\
             FAIL nightly-suites at 01:30: not loaded; run `systemctl --user enable --now acme-nightly-suites.timer`\n\
             FAIL squad-revive at login: last exit 2; see {}\n",
            log(&home, "squad-revive").display(),
            at = iso(ran as f64),
        )
    );
    assert_eq!(o.status.code(), Some(1));
    let calls = fs::read_to_string(home.join("ctl.log")).unwrap();
    assert!(
        calls.lines().all(|l| l.starts_with("--user show ")),
        "{calls}"
    );
}

#[test]
fn usage_errors_exit_2() {
    let home = tmp("usage");
    for args in [&["doctor", "--yaml"][..], &["doctor", "--json", "x"]] {
        assert_eq!(squad(&home, "launchd", args).status.code(), Some(2));
    }
}

#[test]
fn doctor_reports_dead_watchdog_and_stale_coordinator_lock() {
    let home = tmp("dead-watch");
    fs::write(home.join(".config/squad/machine.yaml"), MACHINE).unwrap();
    fs::write(
        home.join("work/acme/.claude/squad/acme/watch.pid"),
        "999999\n",
    )
    .unwrap();
    fs::write(
        home.join("work/acme/.claude/squad/coordinator.lock"),
        r#"{"pid": 999999, "project": "acme"}"#,
    )
    .unwrap();
    let o = squad(&home, "launchd", &["doctor"]);
    let text = out(&o);
    assert!(
        text.contains("FAIL acme:watch.pid: dead watchdog (pid 999999)"),
        "{text}"
    );
    assert!(
        text.contains("FAIL coordinator.lock: stale coordinator lock (dead pid 999999)"),
        "{text}"
    );
    assert_eq!(o.status.code(), Some(1));
}

fn with_claude(home: &Path, logged_in: bool) -> Output {
    let bin = home.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let fake = bin.join("claude");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\n[ \"$1 $2\" = \"auth status\" ] && echo '{{\"loggedIn\": {logged_in}}}'\n"
        ),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    Command::new(env!("CARGO_BIN_EXE_squad"))
        .arg("doctor")
        .current_dir(home)
        .env("HOME", home)
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_CLAUDE")
        .env("SQUAD_SERVICE_MANAGER", "launchd")
        .env("SQUAD_SERVICE_COMMAND", home.join("fake-ctl"))
        .output()
        .unwrap()
}

#[test]
fn a_logged_out_claude_is_one_failure_with_the_fix() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("login-out", 300);
    let o = with_claude(&home, false);
    let fails: Vec<String> = lines(&o)
        .into_iter()
        .filter(|l| l.starts_with("FAIL"))
        .collect();
    assert_eq!(
        fails,
        ["FAIL claude login: claude is not logged in on this machine, so no worker can start; run `claude /login`, then the queue starts on its own"],
        "{}",
        out(&o)
    );
    assert_eq!(o.status.code(), Some(1));
}

#[test]
fn a_logged_in_claude_adds_no_row() {
    let home = applied_and_each_job_exited_0_and_logged_secs_ago("login-in", 300);
    let o = with_claude(&home, true);
    assert!(!out(&o).contains("claude login"), "{}", out(&o));
    assert_eq!(o.status.code(), Some(0), "{}", out(&o));
}

use squad_core::config::parse_machine;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

const ACME_JOBS: &str = include_str!("fixtures/setup/jobs.yaml");

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-setup-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    for p in ["src/acme", "work/acme"] {
        let state = d.join(p).join(".claude/squad");
        fs::create_dir_all(&state).unwrap();
        fs::write(state.join("jobs.yaml"), ACME_JOBS).unwrap();
    }
    let fake = d.join("fake-ctl");
    fs::write(
        &fake,
        "#!/bin/sh\necho \"$*\" >> \"$(dirname \"$0\")/ctl.log\"\nif [ \"$1\" = bootstrap ] && [ -n \"$FAKE_FAIL\" ]; then echo boom >&2; exit 5; fi\nexit 0\n",
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn run(home: &Path, args: &[&str], stdin: &str, env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(env!("CARGO_BIN_EXE_squad"));
    c.args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SQUAD_MACHINE")
        .env("SQUAD_SERVICE_MANAGER", "launchd")
        .env("SQUAD_SERVICE_COMMAND", home.join("fake-ctl"))
        .env_remove("FAKE_FAIL")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    feed(c.spawn().unwrap(), stdin)
}

fn feed(mut child: Child, stdin: &str) -> Output {
    let w = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    if let Err(e) = w {
        assert_eq!(
            e.kind(),
            ErrorKind::BrokenPipe,
            "stdin write failed; only a closed pipe (the child read all it needed) is fine: {e}"
        );
    }
    child.wait_with_output().unwrap()
}

fn squad(home: &Path, args: &[&str]) -> Output {
    run(home, args, "", &[])
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn ctl_log(home: &Path) -> String {
    fs::read_to_string(home.join("ctl.log")).unwrap_or_default()
}

fn machine(home: &Path) -> String {
    fs::read_to_string(home.join(".config/squad/machine.yaml")).unwrap()
}

fn uid(home: &Path) -> u32 {
    fs::metadata(home).unwrap().uid()
}

fn agent(home: &Path, label: &str) -> PathBuf {
    home.join(format!("Library/LaunchAgents/{label}.plist"))
}

const SCRIPTED: &str = "mac\nacme=~/src/acme\nauto-push drain nightly-suites morning-digest wt-prune squad-revive\nno\n";

const WRITTEN: &str = "apiVersion: squad/v1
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
  - name: drain
    at: \"02:30\"
    command: [bin/drain]
    project: acme
    log: queue/log/drain.log
  - name: wt-prune
    at: \"04:30\"
    command: [bin/wt-prune, --apply]
    project: acme
    log: queue/log/wt-prune.log
  - name: morning-digest
    at: \"08:30\"
    command: [bin/morning-digest]
    project: acme
    log: queue/log/morning-digest.log
  - name: squad-revive
    at: login
    command: [bin/squad, revive]
    project: acme
    log: queue/log/squad-revive.log
  projects:
  - name: acme
    path: ~/src/acme
";

const ADDS: &str = "+ auto-push every 10m\n+ nightly-suites at 01:30\n+ drain at 02:30\n+ wt-prune at 04:30\n+ morning-digest at 08:30\n+ squad-revive at login\n";

#[test]
fn setup_with_scripted_answers_writes_machine_yaml_and_a_second_run_changes_nothing() {
    let home = tmp("scripted");
    let o = run(&home, &["setup"], SCRIPTED, &[]);
    assert!(o.status.success(), "{}", err(&o));
    let file = home.join(".config/squad/machine.yaml");
    assert_eq!(machine(&home), WRITTEN);
    let m = parse_machine(WRITTEN).unwrap();
    assert_eq!(m.name, "mac");
    assert_eq!(m.projects[0].path, "~/src/acme");
    let names: Vec<&str> = m.schedules.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "auto-push",
            "nightly-suites",
            "drain",
            "wt-prune",
            "morning-digest",
            "squad-revive"
        ]
    );
    assert_eq!(
        out(&o),
        format!(
            "wrote {}\n{ADDS}run `squad apply` to install these units\n",
            file.display()
        )
    );
    assert!(err(&o).contains("drain           at 02:30     bin/drain"));
    assert!(err(&o).contains(
        "jobs [auto-push nightly-suites drain wiki-ingest morning-digest squad-revive]: "
    ));
    let before = fs::metadata(&file).unwrap().modified().unwrap();
    let again = run(&home, &["setup"], SCRIPTED, &[]);
    assert!(again.status.success(), "{}", err(&again));
    assert!(out(&again).starts_with(&format!("{} is unchanged\n", file.display())));
    assert_eq!(machine(&home), WRITTEN);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), before);
    assert_eq!(ctl_log(&home), "", "setup without apply loads nothing");
    assert!(!home.join("Library/LaunchAgents").exists());
}

#[test]
fn setup_offers_the_current_file_as_defaults_and_keeps_owner_edits() {
    let home = tmp("defaults");
    assert!(run(&home, &["setup"], SCRIPTED, &[]).status.success());
    let edited = machine(&home).replace(
        "command: [bin/drain]",
        "command: [env, DRAIN_SKIP_REPOS=other-app, bin/drain]",
    );
    fs::write(home.join(".config/squad/machine.yaml"), &edited).unwrap();
    let o = run(&home, &["setup"], "\n\n\n\n", &[]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains("name [mac]: "));
    assert!(err(&o).contains("projects [acme=~/src/acme]: "));
    assert!(err(&o)
        .contains("jobs [auto-push nightly-suites drain wt-prune morning-digest squad-revive]: "));
    assert_eq!(machine(&home), edited);
    let o = run(&home, &["setup"], "\n\ndrain\n\n", &[]);
    assert!(o.status.success(), "{}", err(&o));
    let m = parse_machine(&machine(&home)).unwrap();
    assert_eq!(m.schedules.len(), 1);
    assert_eq!(
        m.schedules[0].command,
        ["env", "DRAIN_SKIP_REPOS=other-app", "bin/drain"]
    );
}

#[test]
fn setup_asks_again_after_a_bad_answer() {
    let home = tmp("again");
    let o = run(
        &home,
        &["setup"],
        "Bad Name\nmac\nacme=~/gone\nacme=~/src/acme\ndrain pull\ndrain\nmaybe\nno\n",
        &[],
    );
    assert!(o.status.success(), "{}", err(&o));
    let e = err(&o);
    assert!(
        e.contains("squad: name: Bad Name is not a name of a-z, 0-9 and -"),
        "{e}"
    );
    assert!(
        e.contains("squad: projects: project acme: path ~/gone does not exist"),
        "{e}"
    );
    assert!(e.contains("squad: jobs: pull is not a job; the jobs are auto-push, nightly-suites, drain, wiki-ingest, wt-prune, morning-digest, squad-revive"), "{e}");
    assert!(e.contains("squad: apply: maybe is not yes or no"), "{e}");
    let m = parse_machine(&machine(&home)).unwrap();
    assert_eq!(m.schedules.len(), 1);
}

#[test]
fn answers_file_sets_up_a_linux_machine_and_applies_systemd_units() {
    let home = tmp("answers");
    let answers = home.join("linux-box.answers");
    fs::write(
        &answers,
        "# linux-box\nname: linux-box\nprojects: acme=~/work/acme\njobs: drain, auto-push, squad-revive\napply: yes\n",
    )
    .unwrap();
    let a = answers.to_str().unwrap();
    let env = [("SQUAD_SERVICE_MANAGER", "systemd")];
    let o = run(&home, &["setup", "--answers", a], "", &env);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(err(&o), "", "an answers file prints no questions");
    assert_eq!(
        out(&o),
        format!(
            "wrote {}\n+ auto-push every 10m\n+ drain at 02:30\n+ squad-revive at login\n",
            home.join(".config/squad/machine.yaml").display()
        )
    );
    let user = home.join(".config/systemd/user");
    let dir = home.join("work/acme");
    let d = dir.display();
    assert_eq!(
        fs::read_to_string(user.join("acme-drain.service")).unwrap(),
        format!("[Unit]\nDescription=squad drain\n\n[Service]\nType=oneshot\nWorkingDirectory={d}\nEnvironment=PATH=/usr/bin:/bin\nExecStart={d}/bin/drain\nStandardOutput=append:{d}/queue/log/drain.log\nStandardError=append:{d}/queue/log/drain.log\n")
    );
    assert_eq!(
        fs::read_to_string(user.join("acme-drain.timer")).unwrap(),
        "[Unit]\nDescription=squad drain\n\n[Timer]\nOnCalendar=*-*-* 02:30:00\nPersistent=true\n\n[Install]\nWantedBy=timers.target\n"
    );
    assert!(fs::read_to_string(user.join("acme-auto-push.timer"))
        .unwrap()
        .contains("[Timer]\nOnActiveSec=10m\nOnUnitActiveSec=10m\n"));
    let revive = fs::read_to_string(user.join("acme-squad-revive.service")).unwrap();
    assert!(revive.contains(&format!("ExecStart={d}/bin/squad revive\n")));
    assert!(revive.ends_with("RemainAfterExit=yes\n\n[Install]\nWantedBy=default.target\n"));
    assert!(!user.join("acme-squad-revive.timer").exists());
    assert!(
        dir.join("queue/log").is_dir(),
        "apply makes the log directory"
    );
    let units = [
        "acme-auto-push.timer",
        "acme-drain.timer",
        "acme-squad-revive.service",
    ];
    let want: String = units
        .iter()
        .map(|u| format!("--user daemon-reload\n--user enable {u}\n--user restart {u}\n"))
        .collect();
    assert_eq!(ctl_log(&home), want);
    let o = run(&home, &["setup", "--answers", a], "", &env);
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        out(&o).ends_with("is unchanged\nno change\n"),
        "{}",
        out(&o)
    );
    assert_eq!(ctl_log(&home), want, "apply after apply loads nothing");
    let plan = run(&home, &["plan"], "", &env);
    assert_eq!(plan.status.code(), Some(0));
    assert_eq!(out(&plan), "no change\n");
}

#[test]
fn answers_file_errors_name_the_line() {
    let home = tmp("bad-answers");
    let cases = [
        (
            "color: blue\n",
            "a:1: unknown key color; the keys are name, projects, jobs, apply",
        ),
        ("name: x\nname: y\n", "a:2: name is set twice"),
        ("just words\n", "a:1: expected `key: value`"),
        (
            "projects: acme=~/src/acme\njobs: drain pull\n",
            "squad: jobs: pull is not a job",
        ),
        (
            "projects: acme=~/gone\n",
            "squad: projects: project acme: path ~/gone does not exist",
        ),
        (
            "projects: none\njobs: squad-revive\n",
            "squad: jobs: a job runs in a project; name one under projects",
        ),
    ];
    for (text, want) in cases {
        fs::write(home.join("a"), text).unwrap();
        let o = squad(&home, &["setup", "--answers", "a"]);
        assert_eq!(o.status.code(), Some(1), "{text}");
        assert!(err(&o).contains(want), "{text}: {}", err(&o));
        assert!(!home.join(".config/squad/machine.yaml").exists(), "{text}");
    }
}

#[test]
fn plan_exits_2_for_changes_and_apply_installs_launchd_agents_once() {
    let home = tmp("launchd");
    assert!(run(&home, &["setup"], SCRIPTED, &[]).status.success());
    let plan = squad(&home, &["plan"]);
    assert_eq!(plan.status.code(), Some(2));
    assert_eq!(out(&plan), ADDS);
    let o = squad(&home, &["apply"]);
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), ADDS);
    let (u, dir) = (uid(&home), home.join("src/acme"));
    let d = dir.display();
    let drain = agent(&home, "local.acme.drain");
    assert_eq!(
        fs::read_to_string(&drain).unwrap(),
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>local.acme.drain</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{d}/bin/drain</string>\n\t</array>\n\t<key>WorkingDirectory</key>\n\t<string>{d}</string>\n\t<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key>\n\t\t<string>/usr/bin:/bin</string>\n\t</dict>\n\t<key>StartCalendarInterval</key>\n\t<dict>\n\t\t<key>Hour</key>\n\t\t<integer>2</integer>\n\t\t<key>Minute</key>\n\t\t<integer>30</integer>\n\t</dict>\n\t<key>StandardOutPath</key>\n\t<string>{d}/queue/log/drain.log</string>\n\t<key>StandardErrorPath</key>\n\t<string>{d}/queue/log/drain.log</string>\n</dict>\n</plist>\n")
    );
    let push = fs::read_to_string(agent(&home, "local.acme.auto-push")).unwrap();
    assert!(push.contains("\t<key>StartInterval</key>\n\t<integer>600</integer>\n"));
    assert!(
        !push.contains("RunAtLoad"),
        "an every job must not run at load: {push}"
    );
    let revive = fs::read_to_string(agent(&home, "local.acme.squad-revive")).unwrap();
    assert!(revive.contains(&format!(
        "\t\t<string>{d}/bin/squad</string>\n\t\t<string>revive</string>\n"
    )));
    assert!(revive.contains("\t<key>RunAtLoad</key>\n\t<true/>\n"));
    assert!(!revive.contains("StartCalendarInterval"));
    let jobs = [
        "auto-push",
        "nightly-suites",
        "drain",
        "wt-prune",
        "morning-digest",
        "squad-revive",
    ];
    let loads: String = jobs
        .iter()
        .map(|j| {
            let label = format!("local.acme.{j}");
            format!(
                "bootout gui/{u}/{label}\nbootstrap gui/{u} {}\n",
                agent(&home, &label).display()
            )
        })
        .collect();
    assert_eq!(ctl_log(&home), loads);
    let record = fs::read_to_string(home.join(".config/squad/installed.json")).unwrap();
    assert!(record.contains("\"name\": \"drain\""), "{record}");
    assert!(record.contains(&format!("\"path\": \"{}\"", drain.display())));

    let plan = squad(&home, &["plan"]);
    assert_eq!(
        (plan.status.code(), out(&plan)),
        (Some(0), "no change\n".into())
    );
    let again = squad(&home, &["apply"]);
    assert!(again.status.success());
    assert_eq!(out(&again), "no change\n");
    assert_eq!(
        ctl_log(&home),
        loads,
        "apply after apply calls the manager for nothing"
    );

    let yaml = machine(&home)
        .replace("at: \"02:30\"", "at: \"03:00\"")
        .replace("  - name: wt-prune\n    at: \"04:30\"\n    command: [bin/wt-prune, --apply]\n    project: acme\n    log: queue/log/wt-prune.log\n", "");
    fs::write(home.join(".config/squad/machine.yaml"), yaml).unwrap();
    let plan = squad(&home, &["plan"]);
    assert_eq!(plan.status.code(), Some(2));
    assert_eq!(
        out(&plan),
        "~ drain at 02:30 -> at 03:00\n- wt-prune at 04:30\n"
    );
    let o = squad(&home, &["apply"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(fs::read_to_string(&drain)
        .unwrap()
        .contains("<integer>3</integer>\n\t\t<key>Minute</key>\n\t\t<integer>0</integer>"));
    assert!(!agent(&home, "local.acme.wt-prune").exists());
    assert!(ctl_log(&home).ends_with(&format!(
        "bootout gui/{u}/local.acme.drain\nbootstrap gui/{u} {}\nbootout gui/{u}/local.acme.wt-prune\n",
        drain.display()
    )));
    assert_eq!(out(&squad(&home, &["plan"])), "no change\n");
}

#[test]
fn a_unit_installed_by_hand_is_reported_and_replaced_only_with_force() {
    let home = tmp("hand");
    assert!(run(
        &home,
        &["setup"],
        "mac\nacme=~/src/acme\ndrain auto-push\nno\n",
        &[]
    )
    .status
    .success());
    let drain = agent(&home, "local.acme.drain");
    fs::create_dir_all(drain.parent().unwrap()).unwrap();
    fs::write(&drain, "by hand").unwrap();
    let plan = squad(&home, &["plan"]);
    assert_eq!(plan.status.code(), Some(2));
    assert_eq!(
        out(&plan),
        "+ auto-push every 10m\n! drain at 02:30: installed outside squad; apply --force replaces it\n"
    );
    let o = squad(&home, &["apply"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(out(&o), "+ auto-push every 10m\n");
    assert_eq!(
        err(&o),
        "squad: ! drain at 02:30: installed outside squad; apply --force replaces it\n"
    );
    assert_eq!(fs::read_to_string(&drain).unwrap(), "by hand");
    assert!(!ctl_log(&home).contains("local.acme.drain"));
    let o = squad(&home, &["apply", "--force"]);
    assert!(o.status.success(), "{}", err(&o));
    assert!(fs::read_to_string(&drain)
        .unwrap()
        .contains("<string>local.acme.drain</string>"));
    assert_eq!(out(&squad(&home, &["plan"])), "no change\n");

    fs::write(&drain, "edited by hand").unwrap();
    assert_eq!(
        out(&squad(&home, &["plan"])),
        "! drain at 02:30: installed outside squad; apply --force replaces it\n"
    );
    assert!(run(&home, &["setup"], "\n\nauto-push\n\n", &[])
        .status
        .success());
    let plan = squad(&home, &["plan"]);
    assert_eq!(
        out(&plan),
        "! drain at 02:30: installed outside squad; apply --force removes it\n"
    );
    assert_eq!(squad(&home, &["apply"]).status.code(), Some(1));
    assert_eq!(fs::read_to_string(&drain).unwrap(), "edited by hand");
    assert!(squad(&home, &["apply", "--force"]).status.success());
    assert!(!drain.exists());
    assert_eq!(out(&squad(&home, &["plan"])), "no change\n");
}

#[test]
fn a_failed_load_is_not_recorded_and_plan_still_shows_it() {
    let home = tmp("fail");
    assert!(
        run(&home, &["setup"], "mac\nacme=~/src/acme\ndrain\nno\n", &[])
            .status
            .success()
    );
    let o = run(&home, &["apply"], "", &[("FAKE_FAIL", "1")]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(out(&o), "");
    let e = err(&o);
    assert!(
        e.starts_with("squad: ") && e.contains("fake-ctl bootstrap gui/") && e.contains("boom"),
        "{e}"
    );
    assert_eq!(out(&squad(&home, &["plan"])), "+ drain at 02:30\n");
    assert!(squad(&home, &["apply"]).status.success());
    assert_eq!(out(&squad(&home, &["plan"])), "no change\n");
}

#[test]
fn apply_never_runs_the_real_manager_for_a_temp_home() {
    let home = tmp("real");
    assert!(
        run(&home, &["setup"], "mac\nacme=~/src/acme\ndrain\nno\n", &[])
            .status
            .success()
    );
    for manager in ["launchd", "systemd"] {
        let env = [
            ("SQUAD_SERVICE_COMMAND", ""),
            ("SQUAD_SERVICE_MANAGER", manager),
        ];
        let o = run(&home, &["apply"], "", &env);
        assert_eq!(o.status.code(), Some(1));
        let program = if manager == "launchd" {
            "launchctl"
        } else {
            "systemctl"
        };
        assert_eq!(
            err(&o),
            format!("squad: HOME {} is in the temp directory, so this is a test; set SQUAD_SERVICE_COMMAND to a fake {program}\n", home.display())
        );
    }
    assert!(!home.join("Library").exists());
    assert!(!home.join(".config/systemd").exists());
    assert!(!home.join(".config/squad/installed.json").exists());
}

#[test]
fn plan_and_apply_refuse_bad_input() {
    let home = tmp("bad");
    fs::create_dir_all(home.join(".config/squad")).unwrap();
    fs::write(home.join(".config/squad/machine.yaml"), "apiVersion: squad/v1\nkind: Machine\nspec:\n  schedules:\n  - name: a\n    at: \"02:00\"\n    command: x\n    project: gone\n").unwrap();
    for args in [&["plan"][..], &["apply"], &["setup"]] {
        let o = squad(&home, args);
        assert_eq!(o.status.code(), Some(1), "{args:?}");
        assert!(
            err(&o).ends_with("machine.yaml:5: schedule a: project gone is not in spec.projects\n"),
            "{}",
            err(&o)
        );
    }
    let o = run(
        &home,
        &["plan"],
        "",
        &[("SQUAD_SERVICE_MANAGER", "upstart")],
    );
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "squad: SQUAD_SERVICE_MANAGER is \"upstart\", not launchd or systemd\n"
    );
    for args in [
        &["plan", "x", "y"][..],
        &["apply", "--forse"],
        &["setup", "--answers"],
    ] {
        assert_eq!(squad(&home, args).status.code(), Some(2), "{args:?}");
    }
}

#[test]
fn setup_creates_the_file_squad_machine_names_and_repairs_a_gone_project() {
    let home = tmp("named");
    let file = home.join("etc/box.yaml");
    fs::write(
        home.join("a"),
        "name: box\nprojects: acme=~/work/acme\njobs: drain\n",
    )
    .unwrap();
    let env = [("SQUAD_MACHINE", file.to_str().unwrap())];
    let o = run(&home, &["setup", "--answers", "a"], "", &env);
    assert!(o.status.success(), "{}", err(&o));
    assert!(parse_machine(&fs::read_to_string(&file).unwrap()).is_ok());
    fs::rename(home.join("work/acme"), home.join("work/moved")).unwrap();
    assert_eq!(run(&home, &["plan"], "", &env).status.code(), Some(1));
    fs::write(home.join("a"), "projects: acme=~/work/moved\n").unwrap();
    let o = run(&home, &["setup", "--answers", "a"], "", &env);
    assert!(o.status.success(), "{}", err(&o));
    assert!(fs::read_to_string(&file)
        .unwrap()
        .contains("path: ~/work/moved\n"));
    assert_eq!(run(&home, &["plan"], "", &env).status.code(), Some(2));
}

#[test]
fn setup_refuses_to_drop_a_project_an_owner_schedule_runs_in() {
    let home = tmp("custom");
    fs::create_dir_all(home.join("blog")).unwrap();
    fs::create_dir_all(home.join(".config/squad")).unwrap();
    let yaml = "apiVersion: squad/v1\nkind: Machine\nspec:\n  schedules:\n  - name: backup\n    at: \"05:00\"\n    command: [bin/backup]\n    project: blog\n  projects:\n  - name: blog\n    path: ~/blog\n";
    fs::write(home.join(".config/squad/machine.yaml"), yaml).unwrap();
    fs::write(home.join("a"), "projects: acme=~/src/acme\n").unwrap();
    let o = squad(&home, &["setup", "--answers", "a"]);
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), "squad: projects: schedule backup runs in project blog; keep that project or remove the schedule from machine.yaml\n");
    assert_eq!(machine(&home), yaml);
    fs::write(
        home.join("a"),
        "projects: blog=~/blog acme=~/src/acme\njobs: drain\n",
    )
    .unwrap();
    assert!(squad(&home, &["setup", "--answers", "a"]).status.success());
    let m = parse_machine(&machine(&home)).unwrap();
    let runs: Vec<(&str, &str)> = m
        .schedules
        .iter()
        .map(|s| (s.name.as_str(), s.project.as_str()))
        .collect();
    assert_eq!(runs, [("backup", "blog"), ("drain", "acme")]);
}

#[test]
fn a_bare_or_home_program_gets_a_full_path_and_dollar_stays_in_path() {
    let home = tmp("argv");
    fs::create_dir_all(home.join(".config/squad")).unwrap();
    let yaml = "apiVersion: squad/v1\nkind: Machine\nspec:\n  schedules:\n  - name: wrapped\n    at: \"05:00\"\n    command: [env, X=$1, bin/drain]\n  - name: mine\n    every: 1h\n    command: [~/bin/job]\n  - name: gone\n    every: 1h\n    command: [no-such-program-xyz]\n";
    fs::write(home.join(".config/squad/machine.yaml"), yaml).unwrap();
    assert!(squad(&home, &["apply"]).status.success());
    let wrapped = fs::read_to_string(agent(&home, "local.squad.wrapped")).unwrap();
    assert!(wrapped.contains("\t\t<string>/usr/bin/env</string>\n\t\t<string>X=$1</string>\n\t\t<string>bin/drain</string>\n"), "{wrapped}");
    assert!(wrapped.contains(&format!(
        "<key>WorkingDirectory</key>\n\t<string>{}</string>",
        home.display()
    )));
    let mine = fs::read_to_string(agent(&home, "local.squad.mine")).unwrap();
    assert!(
        mine.contains(&format!("<string>{}/bin/job</string>", home.display())),
        "{mine}"
    );
    let gone = fs::read_to_string(agent(&home, "local.squad.gone")).unwrap();
    assert!(gone.contains("<string>no-such-program-xyz</string>"));
    let env = [
        ("SQUAD_SERVICE_MANAGER", "systemd"),
        ("PATH", "/usr/bin:/bin:/opt/a$b"),
    ];
    assert!(run(&home, &["apply"], "", &env).status.success());
    let service =
        fs::read_to_string(home.join(".config/systemd/user/squad-wrapped.service")).unwrap();
    assert!(
        service.contains(
            "\nEnvironment=PATH=/usr/bin:/bin:/opt/a$b\nExecStart=/usr/bin/env X=$$1 bin/drain\n"
        ),
        "{service}"
    );
}

#[test]
fn a_project_with_no_jobs_file_is_offered_only_the_built_in_revive_job_and_no_default_project() {
    let home = tmp("built-in");
    fs::create_dir_all(home.join("blog")).unwrap();
    let o = run(&home, &["setup"], "mac\nblog=~/blog\n\nno\n", &[]);
    assert!(o.status.success(), "{}", err(&o));
    let asked = err(&o);
    assert!(asked.contains("projects [none]: "), "{asked}");
    assert!(asked.contains("jobs [squad-revive]: "), "{asked}");
    let m = parse_machine(&machine(&home)).unwrap();
    let jobs: Vec<(&str, &str, Vec<&str>)> = m
        .schedules
        .iter()
        .map(|s| {
            let argv = s.command.iter().map(String::as_str).collect();
            (s.name.as_str(), s.project.as_str(), argv)
        })
        .collect();
    assert_eq!(jobs, [("squad-revive", "blog", vec!["squad", "revive"])]);
}

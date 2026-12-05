use squad_core::config::parse_machine;
use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

const BUILD_JOBS: &str = "apiVersion: squad/v1\nkind: Jobs\nspec:\n  pick: [build]\n  schedules:\n  - name: build\n    every: 1h\n    command: [bin/build]\n  - name: report\n    at: \"06:00\"\n    command: [bin/report]\n";

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-jobs-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    for p in ["IdeaProjects/ai-core", "blog", "shop/.claude/squad"] {
        fs::create_dir_all(d.join(p)).unwrap();
    }
    fs::write(d.join("shop/.claude/squad/jobs.yaml"), BUILD_JOBS).unwrap();
    let fake = d.join("fake-ctl");
    fs::write(
        &fake,
        "#!/bin/sh\nd=\"$(dirname \"$0\")\"\necho \"$*\" >> \"$d/ctl.log\"\nif [ \"$1\" = bootstrap ] && [ -f \"$d/fail-once\" ]; then rm \"$d/fail-once\"; echo 'Bootstrap failed: 5: Input/output error' >&2; exit 5; fi\n",
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    d
}

fn run_in(home: &Path, cwd: &Path, args: &[&str], stdin: &str, path: &str) -> Output {
    let child = Command::new(env!("CARGO_BIN_EXE_squad"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", home)
        .env("PATH", path)
        .env_remove("SQUAD_MACHINE")
        .env_remove("SQUAD_ROOT")
        .env("SQUAD_SERVICE_MANAGER", "launchd")
        .env("SQUAD_SERVICE_COMMAND", home.join("fake-ctl"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    feed(child, stdin)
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

fn answers(home: &Path, text: &str) -> Output {
    fs::write(home.join("a"), text).unwrap();
    run_in(
        home,
        home,
        &["setup", "--answers", "a"],
        "",
        "/usr/bin:/bin",
    )
}

fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn machine_file(home: &Path) -> PathBuf {
    home.join(".config/squad/machine.yaml")
}

fn runs(home: &Path) -> Vec<(String, String)> {
    let m = parse_machine(&fs::read_to_string(machine_file(home)).unwrap()).unwrap();
    m.schedules
        .into_iter()
        .map(|s| (s.name, s.project))
        .collect()
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn a_projects_jobs_come_from_its_jobs_yaml_and_replace_the_built_in_list() {
    let home = tmp("own");
    let o = answers(
        &home,
        "projects: ai-core=~/IdeaProjects/ai-core shop=~/shop\njobs: drain\n",
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(
        err(&o).contains("squad: jobs: drain is not a job; the jobs are build, report"),
        "{}",
        err(&o)
    );
    assert!(!machine_file(&home).exists());
    let o = answers(
        &home,
        "projects: ai-core=~/IdeaProjects/ai-core shop=~/shop\njobs: report build\n",
    );
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        runs(&home),
        pairs(&[("build", "shop"), ("report", "shop")]),
        "a job runs in the project whose jobs.yaml lists it"
    );
    let o = run_in(&home, &home, &["setup"], "\n\n\n\n", "/usr/bin:/bin");
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        err(&o).contains("  build           every 1h     bin/build\n"),
        "{}",
        err(&o)
    );
    assert!(err(&o).contains("jobs [build report]: "), "{}", err(&o));
}

#[test]
fn a_bad_jobs_yaml_is_refused_with_its_file_line_and_reason() {
    let home = tmp("bad");
    let file = home.join("shop/.claude/squad/jobs.yaml");
    let cases = [
        (
            BUILD_JOBS.replace("\"06:00\"", "\"25:00\""),
            "10: at is 25:00, not a time HH:MM, login or boot",
        ),
        (
            BUILD_JOBS.replace("pick: [build]", "pick: [deploy]"),
            "4: pick names deploy, not a job of this file",
        ),
        (
            BUILD_JOBS.replace("  schedules:", "  color: blue\n  schedules:"),
            "5: unknown key spec.color",
        ),
        (
            BUILD_JOBS.replace(
                "command: [bin/build]",
                "command: [bin/build]\n    project: ai-core",
            ),
            "6: job build: a job runs in the project of its jobs.yaml; drop project",
        ),
    ];
    for (text, why) in cases {
        fs::write(&file, &text).unwrap();
        let o = answers(&home, "projects: shop=~/shop\n");
        assert_eq!(o.status.code(), Some(1), "{why}");
        assert_eq!(
            err(&o),
            format!("squad: projects: {}:{why}\n", file.display()),
            "{why}"
        );
        assert!(!machine_file(&home).exists(), "{why}");
    }
}

#[test]
fn a_job_named_in_two_chosen_projects_is_refused() {
    let home = tmp("twice");
    fs::create_dir_all(home.join("blog/.claude/squad")).unwrap();
    fs::write(home.join("blog/.claude/squad/jobs.yaml"), BUILD_JOBS).unwrap();
    let o = answers(&home, "projects: shop=~/shop blog=~/blog\njobs: build\n");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        err(&o),
        "squad: projects: job build is in projects shop and blog\n"
    );
    assert!(!machine_file(&home).exists());
}

#[test]
fn setup_refuses_to_remove_a_project_a_listed_job_runs_in_and_never_drops_it() {
    let home = tmp("keep");
    assert!(
        answers(&home, "projects: shop=~/shop blog=~/blog\njobs: build\n")
            .status
            .success()
    );
    let yaml = fs::read_to_string(machine_file(&home)).unwrap();
    let mtime = fs::metadata(machine_file(&home))
        .unwrap()
        .modified()
        .unwrap();
    let want = "squad: projects: schedule build runs in project shop; keep that project or remove the schedule from machine.yaml\n";
    let o = answers(&home, "projects: blog=~/blog\n");
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(err(&o), want);
    assert_eq!(fs::read_to_string(machine_file(&home)).unwrap(), yaml);
    assert_eq!(
        fs::metadata(machine_file(&home))
            .unwrap()
            .modified()
            .unwrap(),
        mtime
    );
    let o = run_in(&home, &home, &["setup"], "\nblog=~/blog\n", "/usr/bin:/bin");
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains(want), "{}", err(&o));
    assert_eq!(fs::read_to_string(machine_file(&home)).unwrap(), yaml);
    assert_eq!(runs(&home), pairs(&[("build", "shop")]));
}

#[test]
fn units_take_the_path_in_machine_yaml_so_any_shell_plans_the_same() {
    let home = tmp("path");
    fs::create_dir_all(home.join(".config/squad")).unwrap();
    let yaml = "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: mac\nspec:\n  path: \"/opt/pinned/bin:/usr/bin:/bin\"\n  schedules:\n  - name: build\n    every: 1h\n    command: [bin/build]\n    project: shop\n  projects:\n  - name: shop\n    path: ~/shop\n";
    fs::write(machine_file(&home), yaml).unwrap();
    let apply = run_in(&home, &home, &["apply"], "", "/usr/bin:/bin");
    assert!(apply.status.success(), "{}", err(&apply));
    let plist =
        fs::read_to_string(home.join("Library/LaunchAgents/local.shop.build.plist")).unwrap();
    assert!(
        plist.contains("<key>PATH</key>\n\t\t<string>/opt/pinned/bin:/usr/bin:/bin</string>"),
        "{plist}"
    );
    for shell in [
        "/usr/bin:/bin",
        "/opt/other/bin:/usr/local/bin:/usr/bin:/bin",
    ] {
        let plan = run_in(&home, &home, &["plan"], "", shell);
        assert_eq!(
            (plan.status.code(), out(&plan)),
            (Some(0), "no change\n".into()),
            "{shell}"
        );
    }
    let o = run_in(
        &home,
        &home,
        &["setup"],
        "mac\n\n\n\n",
        "/opt/other/bin:/usr/bin:/bin",
    );
    assert!(o.status.success(), "{}", err(&o));
    assert!(
        out(&o).ends_with("is unchanged\nno change\n"),
        "{}",
        out(&o)
    );
    assert_eq!(
        fs::read_to_string(machine_file(&home)).unwrap(),
        yaml,
        "setup keeps spec.path and takes no PATH from its shell"
    );
}

#[test]
fn setup_run_inside_a_checkout_offers_that_checkout() {
    let home = tmp("here");
    let deep = home.join("shop/src/lib");
    fs::create_dir_all(&deep).unwrap();
    let o = run_in(&home, &deep, &["setup"], "mac\n\n\nno\n", "/usr/bin:/bin");
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains("projects [shop=~/shop]: "), "{}", err(&o));
    assert!(err(&o).contains("jobs [build]: "), "{}", err(&o));
    assert_eq!(runs(&home), pairs(&[("build", "shop")]));

    let home = tmp("git");
    fs::create_dir_all(home.join("blog/.git")).unwrap();
    let o = run_in(
        &home,
        &home.join("blog"),
        &["setup"],
        "mac\n\nnone\nno\n",
        "/usr/bin:/bin",
    );
    assert!(o.status.success(), "{}", err(&o));
    assert!(err(&o).contains("projects [blog=~/blog]: "), "{}", err(&o));
    assert!(fs::read_to_string(machine_file(&home))
        .unwrap()
        .contains("  - name: blog\n    path: ~/blog\n"));
}

#[test]
fn setup_names_each_schedule_the_jobs_answer_removes() {
    let home = tmp("removed");
    assert!(
        answers(&home, "projects: shop=~/shop\njobs: build report\n")
            .status
            .success()
    );
    let o = answers(&home, "jobs: report\n");
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(
        err(&o),
        "squad setup: removed schedule build: it is not in the jobs answer\n"
    );
    assert_eq!(runs(&home), pairs(&[("report", "shop")]));
}

#[test]
fn apply_tries_a_launchd_bootstrap_again_while_the_old_job_goes_away() {
    let home = tmp("retry");
    assert!(answers(&home, "projects: shop=~/shop\njobs: build\n")
        .status
        .success());
    fs::write(home.join("fail-once"), "").unwrap();
    let o = run_in(&home, &home, &["apply"], "", "/usr/bin:/bin");
    assert!(o.status.success(), "{}", err(&o));
    assert_eq!(out(&o), "+ build every 1h\n");
    let log = fs::read_to_string(home.join("ctl.log")).unwrap();
    assert_eq!(log.matches("bootstrap gui/").count(), 2, "{log}");
    assert!(!home.join("fail-once").exists());
    let plan = run_in(&home, &home, &["plan"], "", "/usr/bin:/bin");
    assert_eq!(out(&plan), "no change\n");
}

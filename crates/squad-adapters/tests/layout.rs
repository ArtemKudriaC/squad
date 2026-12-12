use squad_adapters::yaml::{lines, parse};
use squad_core::config::{
    check_paths, parse_jobs, parse_machine, render_machine, ChiefTalk, Config, Limits, Machine,
    Project, Remote, Schedule, Wake,
};
use std::fs;
use std::path::Path;

const DOC: &str = include_str!("../../../docs/config.md");

fn blocks(lang: &str) -> Vec<String> {
    let open = format!("```{lang}\n");
    DOC.split(open.as_str())
        .skip(1)
        .map(|b| b.split("```").next().unwrap().to_string())
        .collect()
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

fn squad_err(text: &str) -> String {
    parse(text).unwrap_err().to_string()
}

fn machine_err(text: &str) -> String {
    parse_machine(text).unwrap_err().to_string()
}

#[test]
fn every_yaml_example_in_the_doc_parses() {
    let yaml = blocks("yaml");
    assert_eq!(yaml.len(), 3);
    let kinds: Vec<&str> = yaml
        .iter()
        .map(|b| {
            if b.contains("kind: Machine") {
                parse_machine(b).unwrap();
                "Machine"
            } else {
                parse(b).unwrap();
                "Squad"
            }
        })
        .collect();
    assert_eq!(kinds, ["Squad", "Squad", "Machine"]);
}

#[test]
fn a_good_squad_yaml_parses() {
    let cfg = parse(&blocks("yaml")[0]).unwrap();
    assert_eq!(
        cfg,
        Config {
            workers_max: 3,
            cards_dir: "cards".into(),
            repos: s(&["acme"]),
            worker_command: s(&[
                "bin/drain",
                "--root",
                "{root}",
                "--card",
                "{card}",
                "--name",
                "{key}"
            ]),
            worker_resume: s(&["--resume", "{session}"]),
            rust: false,
            name: "acme".into(),
            lead: "claude-lead".into(),
            test_command: s(&["bin/test-all", "--pr", "origin/main"]),
            test_fix_rounds: 0,
            test_steps: false,
            test_diff_gates: false,
            test_red_green: false,
            ship_review: false,
            ship_sections: false,
            ship_merge: false,
            worktree_repo: false,
            telemetry: false,
            telemetry_file: String::new(),
            secrets: vec![("GITLAB_TOKEN".into(), "env:GITLAB_TOKEN".into())],
            limits: Limits {
                starts_per_week: 30.0,
                ..Limits::default()
            },
            pass_command: Vec::new(),
            review: Default::default(),
        }
    );
}

#[test]
fn a_good_machine_yaml_parses() {
    let m = parse_machine(&blocks("yaml")[2]).unwrap();
    assert_eq!(
        m,
        Machine {
            file: "machine.yaml".into(),
            name: "mac".into(),
            workers_max: Some((6, 7)),
            load_max: Some((8.0, 9)),
            schedules: vec![
                Schedule {
                    name: "drain".into(),
                    every: "10m".into(),
                    at: String::new(),
                    command: s(&["bin/drain"]),
                    project: "acme".into(),
                    log: "queue/log/drain.log".into(),
                    line: 11,
                },
                Schedule {
                    name: "morning-digest".into(),
                    every: String::new(),
                    at: "07:30".into(),
                    command: s(&["bin/morning-digest"]),
                    line: 16,
                    ..Schedule::default()
                },
            ],
            projects: vec![Project {
                name: "acme".into(),
                path: "~/src/acme".into(),
                line: 20,
            }],
            secrets: vec![("SLACK_TOKEN".into(), "keychain:squad-slack".into())],
            path: "/opt/homebrew/bin:/usr/bin:/bin".into(),
            chief_every: Some((15, 26)),
            chief_notify: s(&["bin/tell-owner"]),
            chief_talk: ChiefTalk::default(),
            wake: Wake {
                notify: s(&["bin/tell-owner", "{text}"]),
                max_per_hour: 6,
                coordinator: s(&["claude", "-p"]),
            },
            remote: Remote {
                host: "squad.example.net".into(),
                user: "squad".into(),
                port: Some(22),
                identity: "~/.config/squad/device_ed25519".into(),
            },
        }
    );
}

#[test]
fn the_skeleton_squad_yaml_still_parses() {
    let skeleton = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: acme\nspec:\n  workers:\n    max: 3          # 1 to 10; default 3\n  cardsDir: cards   # default cards\n  repos: [acme]  # default []\n  worker:\n    command: [bin/drain, --root, \"{root}\", --card, \"{card}\", --name, \"{key}\"]   # default none: no card starts\n    resume: [--resume, \"{session}\"]   # default; added to command when a worker continues its session\n";
    let cfg = parse(skeleton).unwrap();
    assert_eq!((cfg.workers_max, cfg.repos.clone()), (3, s(&["acme"])));
    let minimal = parse(&blocks("yaml")[1]).unwrap();
    assert_eq!(
        minimal,
        Config {
            workers_max: 2,
            repos: s(&["acme"]),
            ..Config::default()
        }
    );
}

#[test]
fn lines_name_where_each_key_is_set() {
    let l = lines("apiVersion: squad/v1\nkind: Squad\nspec:\n  # cap\n  workers:\n    max: 4\n")
        .unwrap();
    assert_eq!(
        l,
        vec![
            ("apiVersion".to_string(), 1),
            ("kind".into(), 2),
            ("spec".into(), 3),
            ("spec.workers".into(), 5),
            ("spec.workers.max".into(), 6),
        ]
    );
}

const SQ: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: p\nspec:\n";
const MA: &str = "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n";

fn bad_files() -> Vec<(String, String)> {
    let sched = "  schedules:\n  - name: drain\n    every: 10m\n    command: [bin/drain]\n";
    vec![
        (
            squad_err(&format!("{SQ}  lead: x\n  wrkers: 4\n")),
            "squad.yaml:7: unknown key spec.wrkers".into(),
        ),
        (
            squad_err(&format!("{SQ}  workers: 3\n")),
            "squad.yaml:6: spec.workers must be a mapping".into(),
        ),
        (
            machine_err(&format!("{MA}  workers:\n    max: -1\n")),
            "machine.yaml:7: spec.workers.max is -1, not a whole number from 1 to 20".into(),
        ),
        (
            machine_err(&format!("{MA}  load:\n    max: 0\n")),
            "machine.yaml:7: spec.load.max is 0, not a number above 0".into(),
        ),
        (
            squad_err(&format!("{SQ}  secrets:\n    TOKEN: hunter2\n")),
            "squad.yaml:7: spec.secrets.TOKEN is a value; give a reference: env:NAME or keychain:NAME".into(),
        ),
        (
            squad_err(&format!(
                "{SQ}  worker:\n    command: [w, --token, glpat-abc123]\n"
            )),
            "squad.yaml:7: spec.worker.command holds a secret as a value; give a reference: env:NAME or keychain:NAME".into(),
        ),
        (
            machine_err(&format!(
                "{MA}{sched}  - name: drain\n    at: \"01:00\"\n    command: x\n"
            )),
            "machine.yaml:10: schedule drain is set twice (first at line 7)".into(),
        ),
        (
            machine_err(&format!(
                "{MA}  schedules:\n  - name: drain\n    every: 1h\n    at: \"01:00\"\n    command: x\n"
            )),
            "machine.yaml:7: schedule drain needs every or at, not both".into(),
        ),
        (
            machine_err(&format!("{MA}  remote:\n    host: -oProxyCommand=x\n")),
            "machine.yaml:7: spec.remote.host is \"-oProxyCommand=x\", not a host name or address of letters, digits and . - : _, not starting with -".into(),
        ),
        (
            machine_err(&format!("{MA}  remote:\n    port: 70000\n")),
            "machine.yaml:7: spec.remote.port is 70000, not a whole number from 1 to 65535".into(),
        ),
    ]
}

#[test]
fn each_bad_file_names_its_file_and_line() {
    for (got, want) in bad_files() {
        assert_eq!(got, want);
    }
}

#[test]
fn every_machine_error_example_in_the_doc_is_a_fixture() {
    let mut want: Vec<String> = bad_files()
        .into_iter()
        .map(|(_, w)| w)
        .filter(|w| w.starts_with("machine.yaml:"))
        .collect();
    want.push(missing_path_error());
    let doc: Vec<&str> = DOC
        .lines()
        .filter(|l| l.starts_with("| ") && l.contains("`machine.yaml:"))
        .map(|l| l.rsplit('`').nth(1).unwrap())
        .collect();
    want.sort();
    let mut doc: Vec<String> = doc.into_iter().map(String::from).collect();
    doc.sort();
    assert_eq!(doc, want);
}

fn missing_path_error() -> String {
    let m = parse_machine(&format!(
        "{MA}  projects:\n  - name: here\n    path: .\n  - name: acme\n    path: ~/gone\n"
    ))
    .unwrap();
    let home = std::env::temp_dir();
    check_paths(&m, Path::new("."), Some(&home))
        .unwrap_err()
        .to_string()
}

#[test]
fn a_project_path_must_exist() {
    assert_eq!(
        missing_path_error(),
        "machine.yaml:9: project acme: path ~/gone does not exist"
    );
    let dir = std::env::temp_dir().join(format!("squad-layout-{}", std::process::id()));
    fs::create_dir_all(dir.join("p")).unwrap();
    let m = parse_machine(&format!(
        "{MA}  projects:\n  - name: rel\n    path: p\n  - name: home\n    path: ~/p\n"
    ))
    .unwrap();
    check_paths(&m, &dir, Some(&dir)).unwrap();
    let err = check_paths(&m, Path::new("/nonexistent"), Some(&dir)).unwrap_err();
    assert_eq!(
        err.to_string(),
        "machine.yaml:7: project rel: path p does not exist"
    );
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn caps_must_be_whole_numbers_above_zero() {
    for bad in ["0", "-1", "21", "x", "1.5"] {
        assert_eq!(
            machine_err(&format!("{MA}  workers:\n    max: {bad}\n")),
            format!("machine.yaml:7: spec.workers.max is {bad}, not a whole number from 1 to 20")
        );
    }
    for bad in ["0", "-3"] {
        assert_eq!(
            squad_err(&format!("{SQ}  workers:\n    max: {bad}\n")),
            format!("squad.yaml:7: spec.workers.max is {bad}, not a whole number from 1 to 10")
        );
    }
    for bad in ["0", "-2", "0.0", "x"] {
        assert_eq!(
            machine_err(&format!("{MA}  load:\n    max: {bad}\n")),
            format!("machine.yaml:7: spec.load.max is {bad}, not a number above 0")
        );
    }
    assert_eq!(
        parse_machine(&format!("{MA}  load:\n    max: 2.5\n"))
            .unwrap()
            .load_max,
        Some((2.5, 7))
    );
}

#[test]
fn wrong_types_and_unknown_keys_name_their_line() {
    let cases = [
        (squad_err(&format!("{SQ}  lead: [a, b]\n")), "squad.yaml:6: spec.lead must be a single value"),
        (squad_err(&format!("{SQ}  merge: auto\n")), "squad.yaml:6: spec.merge: per-repo merge rules live in the repo's settings.yaml, not in squad.yaml"),
        (squad_err(&format!("{SQ}  verify:\n    web:\n      taste: personal\n")), "squad.yaml:6: spec.verify: per-repo verify rules live in the repo's settings.yaml, not in squad.yaml"),
        (squad_err(&format!("{SQ}  test:\n    cmd: x\n")), "squad.yaml:7: unknown key spec.test.cmd"),
        (squad_err(&format!("{SQ}  test:\n    command:\n      a: b\n")), "squad.yaml:7: spec.test.command must be a list"),
        (squad_err(&format!("{SQ}  lead: ''\n")), "squad.yaml:6: spec.lead is empty"),
        (machine_err(&format!("{MA}  schedules: drain\n")), "machine.yaml:6: spec.schedules must be a list"),
        (machine_err(&format!("{MA}  projects:\n  - name: a\n")), "machine.yaml:7: a project needs a name and a path"),
        (machine_err(&format!("{MA}  projects:\n  - name: a\n    path: x\n    repo: y\n")), "machine.yaml:9: unknown key spec.projects.repo"),
        (machine_err(&format!("{MA}  projects:\n  - name: a\n    path: x\n  - name: a\n    path: y\n")), "machine.yaml:9: project a is set twice"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    every: 0m\n    command: x\n")), "machine.yaml:8: every is 0m, not a count above 0 then s, m, h or d"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    every: 5w\n    command: x\n")), "machine.yaml:8: every is 5w, not a count above 0 then s, m, h or d"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    at: \"24:00\"\n    command: x\n")), "machine.yaml:8: at is 24:00, not a time HH:MM, login or boot"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    at: lunch\n    command: x\n")), "machine.yaml:8: at is lunch, not a time HH:MM, login or boot"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    at: boot\n    command: x\n    project: p\n")), "machine.yaml:7: schedule a: project p is not in spec.projects"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    at: boot\n    command: x\n    log: ''\n")), "machine.yaml:10: schedule log is empty"),
        (machine_err(&format!("{MA}  schedules:\n  - name: a\n    at: \"07:30\"\n")), "machine.yaml:7: schedule a needs a command"),
        (machine_err(&format!("{MA}  schedules:\n  - every: 1m\n    command: x\n")), "machine.yaml:7: a schedule needs a name"),
        (machine_err(&format!("{MA}  schedules:\n  -\n")), "machine.yaml:7: a list item is empty"),
        (machine_err(&format!("{MA}  load: 4\n")), "machine.yaml:6: spec.load must be a mapping"),
        (machine_err(&format!("{MA}  color: red\n")), "machine.yaml:6: unknown key spec.color"),
        (machine_err("apiVersion: squad/v1\nkind: Squad\n"), "machine.yaml:2: kind is Squad, not Machine"),
        (machine_err("apiVersion: squad/v1\n"), "machine.yaml:1: kind: Machine is missing"),
        (squad_err(&format!("{SQ}  secrets:\n    A: 'env:'\n")), "squad.yaml:7: spec.secrets.A is a value; give a reference: env:NAME or keychain:NAME"),
        (squad_err(&format!("{SQ}  secrets:\n    A: vault:x\n")), "squad.yaml:7: spec.secrets.A is a value; give a reference: env:NAME or keychain:NAME"),
        (squad_err(&format!("{SQ}  lead: ghp_abc\n")), "squad.yaml:6: spec.lead holds a secret as a value; give a reference: env:NAME or keychain:NAME"),
    ];
    for (got, want) in cases {
        assert_eq!(got, want);
    }
}

#[test]
fn a_list_of_maps_keeps_scalar_lists_working() {
    let m = parse_machine(&format!(
        "{MA}  schedules:\n    -   name: a\n        every: 30s\n        command:\n        - x\n        - y\n"
    ))
    .unwrap();
    assert_eq!(m.schedules[0].command, s(&["x", "y"]));
    assert_eq!(m.schedules[0].line, 7);
    assert_eq!(
        parse_machine(MA).unwrap(),
        Machine {
            file: "machine.yaml".into(),
            name: "m".into(),
            ..Machine::default()
        }
    );
}

#[test]
fn an_item_with_a_colon_is_a_map_in_squad_yaml_and_a_value_in_machine_yaml() {
    assert_eq!(
        squad_err(&format!(
            "{SQ}  worker:\n    command:\n    - sh\n    - echo done: ok\n"
        )),
        "squad.yaml:9: a list item must be a plain value"
    );
    let cfg = parse(&format!(
        "{SQ}  worker:\n    command:\n    - sh\n    - -c\n    - 'echo done: ok'\n    - \"claude -p: x\"\n"
    ))
    .unwrap();
    assert_eq!(
        cfg.worker_command,
        s(&["sh", "-c", "echo done: ok", "claude -p: x"])
    );
    let m = parse_machine(&format!(
        "{MA}  schedules:\n  - name: a\n    at: boot\n    command:\n    - echo done: ok\n"
    ))
    .unwrap();
    assert_eq!(m.schedules[0].command, s(&["echo done: ok"]));
}

#[test]
fn a_non_ascii_every_is_an_error_not_a_panic() {
    assert_eq!(
        machine_err(&format!(
            "{MA}  schedules:\n  - name: a\n    every: 5\u{43c}\n    command: x\n"
        )),
        "machine.yaml:8: every is 5\u{43c}, not a count above 0 then s, m, h or d"
    );
}

#[test]
fn a_reference_that_looks_like_a_token_is_allowed() {
    let cfg = parse(&format!("{SQ}  secrets:\n    A: keychain:sk-ant-prod\n")).unwrap();
    assert_eq!(
        cfg.secrets,
        vec![("A".to_string(), "keychain:sk-ant-prod".to_string())]
    );
}

fn no_lines(mut m: Machine) -> Machine {
    m.workers_max = m.workers_max.map(|(n, _)| (n, 0));
    m.load_max = m.load_max.map(|(n, _)| (n, 0));
    m.chief_every = m.chief_every.map(|(n, _)| (n, 0));
    m.schedules.iter_mut().for_each(|s| s.line = 0);
    m.projects.iter_mut().for_each(|p| p.line = 0);
    m
}

#[test]
fn render_machine_writes_what_parse_machine_reads() {
    let doc = parse_machine(&blocks("yaml")[2]).unwrap();
    let text = render_machine(&doc);
    assert_eq!(no_lines(parse_machine(&text).unwrap()), no_lines(doc));
    assert_eq!(render_machine(&parse_machine(&text).unwrap()), text);
    let odd = Machine {
        name: "box".into(),
        schedules: vec![Schedule {
            name: "odd".into(),
            at: "login".into(),
            command: s(&[
                "sh",
                "-c",
                "a, b: c # d",
                "say \"hi\" \\ there",
                "",
                "-",
                "~",
                "@x",
            ]),
            log: "~/logs/odd.log".into(),
            ..Schedule::default()
        }],
        ..Machine::default()
    };
    let text = render_machine(&odd);
    assert!(
        text.contains("    command:\n    - sh\n    - -c\n    - \"a, b: c # d\"\n"),
        "{text}"
    );
    let back = parse_machine(&text).unwrap();
    assert_eq!(back.schedules[0].command, odd.schedules[0].command);
    assert_eq!(back.schedules[0].log, "~/logs/odd.log");
    assert_eq!(back.schedules[0].at, "login");
    assert_eq!(
        render_machine(&Machine::default()),
        "apiVersion: squad/v1\nkind: Machine\nspec:\n"
    );
}

#[test]
fn a_jobs_file_refuses_what_a_machine_file_owns() {
    let head = "apiVersion: squad/v1\nkind: Jobs\nspec:\n";
    let err = |t: &str| parse_jobs(t).unwrap_err().to_string();
    assert_eq!(
        err(&format!("{head}  projects: []\n")),
        "jobs.yaml:4: unknown key spec.projects"
    );
    assert_eq!(
        err(&format!("{head}  schedules:\n  - name: a\n    every: 1h\n    command: x\n  - name: a\n    every: 2h\n    command: y\n")),
        "jobs.yaml:8: schedule a is set twice (first at line 5)"
    );
    assert_eq!(
        err("apiVersion: squad/v1\nkind: Machine\n"),
        "jobs.yaml:2: kind is Machine, not Jobs"
    );
}

fn src(kind: &str, rest: &str) -> String {
    format!("{SQ}  repos: [app-api, app-web]\n  secrets:\n    TOK: [env:APP_TOK, keychain:app-tok]\n  sources:\n  - name: s\n    kind: {kind}\n{rest}")
}

#[test]
fn both_sources_examples_in_the_doc_parse_with_their_defaults() {
    use squad_adapters::yaml::node;
    use squad_core::config::{sources, TaskSource};
    let corporate = &blocks("yaml corporate")[0];
    let cfg = parse(corporate).unwrap();
    assert_eq!(
        cfg.secrets[0],
        (
            "JIRA_USER".into(),
            "env:APP_JIRA_USER, keychain:app-jira-user".into()
        )
    );
    let got = sources(node, corporate).unwrap();
    let names: Vec<(&str, &str)> = got
        .iter()
        .map(|s| (s.name.as_str(), s.kind.as_str()))
        .collect();
    assert_eq!(
        names,
        [
            ("cards", "cards"),
            ("jira-app", "jira"),
            ("gh-issues", "github-issues")
        ]
    );
    let jira = &got[1];
    assert_eq!(
        jira,
        &TaskSource {
            name: "jira-app".into(),
            kind: "jira".into(),
            into: "owner".into(),
            every: "15m".into(),
            site: "https://jira.example".into(),
            query: "project = APP AND labels = ai-squad AND statusCategory = \"To Do\"".into(),
            auth: vec![
                ("user".into(), "JIRA_USER".into()),
                ("token".into(), "JIRA_TOKEN".into())
            ],
            by_component: vec![
                ("Web".into(), "app-web".into()),
                ("Jobs".into(), "app-jobs".into())
            ],
            by_label: vec![],
            default_repo: "app-api".into(),
            repos: vec![],
            labels: vec![],
            assignee: s(&["dev@example.com"]),
            in_progress: "In Progress".into(),
            line: 12,
        }
    );
    assert_eq!(got[2].assignee, s(&["app-dev"]));
    assert_eq!(got[2].into, "owner");
    assert_eq!(got[2].repos, s(&["app-web"]));
    assert_eq!(got[2].auth, vec![("token".into(), "GH_TOKEN".into())]);
    let personal = &blocks("yaml personal")[0];
    let got = sources(node, personal).unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(
        (got[0].kind.as_str(), got[0].into.as_str()),
        ("cards", "owner")
    );
    assert_eq!(
        (
            got[1].kind.as_str(),
            got[1].into.as_str(),
            got[1].every.as_str()
        ),
        ("gitlab-issues", "lead", "1h")
    );
    assert_eq!(
        got[1].repos,
        s(&["app-api", "app-web"]),
        "repos default to spec.repos"
    );
    assert!(got[1].assignee.is_empty(), "no assignee: every ticket");
    let none = sources(node, &format!("{SQ}  repos: [a]\n")).unwrap();
    assert_eq!(none.len(), 1);
    assert_eq!(
        (
            none[0].name.as_str(),
            none[0].kind.as_str(),
            none[0].into.as_str()
        ),
        ("cards", "cards", "owner")
    );
}

#[test]
fn every_kind_takes_its_keys_and_a_wrong_one_names_its_line() {
    let ok = [
        src("cards", "    into: lead\n"),
        src("jira", "    site: https://jira.example\n    query: x\n    auth:\n      user: TOK\n      token: TOK\n    repo:\n      byLabel:\n        web: app-web\n    assignee: ['5b10ac8d82e05b22cc7d4ef5']\n    statuses:\n      inProgress: Doing\n"),
        src("github-issues", "    assignee: [app-dev, other-dev]\n    auth:\n      token: TOK\n"),
        src("gitlab-issues", "    assignee: [app-dev]\n    repos: [app-api]\n    every: 2d\n"),
        src("gitlab-pipeline", "    repos: [app-web]\n    auth:\n      token: TOK\n"),
        src("vigil", "    every: 30s\n"),
    ];
    for text in ok {
        parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"));
    }
    let cases = [
        (src("cards", "    assignee: [app-dev]\n"), "squad.yaml:12: spec.sources.assignee does not apply to kind cards"),
        (src("vigil", "    assignee: [app-dev]\n"), "squad.yaml:12: spec.sources.assignee does not apply to kind vigil"),
        (src("gitlab-pipeline", "    assignee: [app-dev]\n"), "squad.yaml:12: spec.sources.assignee does not apply to kind gitlab-pipeline"),
        (src("github-issues", "    assignee: []\n"), "squad.yaml:12: spec.sources.assignee is empty; leave it out to take every ticket"),
        (src("github-issues", "    assignee: [app-dev, me]\n"), "squad.yaml:12: spec.sources.assignee holds me; name the user: a login, or an email or accountId on jira"),
        (src("gitlab-issues", "    assignee:\n    - '@me'\n"), "squad.yaml:13: spec.sources.assignee holds @me; name the user: a login, or an email or accountId on jira"),
        (src("jira", "    assignee: [Me]\n"), "squad.yaml:12: spec.sources.assignee holds Me; name the user: a login, or an email or accountId on jira"),
        (src("jira", "    statuses:\n      inProgress: ''\n"), "squad.yaml:13: spec.sources.statuses.inProgress is empty"),
        (src("jira", "    statuses:\n      done: Done\n"), "squad.yaml:13: unknown key spec.sources.statuses.done"),
        (src("github-issues", "    statuses:\n      inProgress: Doing\n"), "squad.yaml:12: spec.sources.statuses does not apply to kind github-issues"),
        (src("jira", "    site: https://jira.example\n    query: x\n"), "squad.yaml:10: source s needs auth.user"),
        (src("jira", "    query: x\n"), "squad.yaml:10: source s needs site"),
        (src("jira", "    query: ''\n"), "squad.yaml:12: spec.sources.query is empty"),
        (src("github-issues", "    auth:\n      user: TOK\n"), "squad.yaml:13: unknown key spec.sources.auth.user"),
        (src("github-issues", "    auth:\n      token: NOPE\n"), "squad.yaml:13: spec.sources.auth.token names NOPE, not a name in spec.secrets"),
        (src("github-issues", "    repos:\n    - app-api\n    - app-mobile\n"), "squad.yaml:14: spec.sources.repos names app-mobile, not a repo in spec.repos"),
        (src("jira", "    repo:\n      byComponent:\n        Mobile: app-mobile\n"), "squad.yaml:14: spec.sources.repo.byComponent.Mobile names app-mobile, not a repo in spec.repos"),
        (src("jira", "    repo:\n      default: app-mobile\n"), "squad.yaml:13: spec.sources.repo.default names app-mobile, not a repo in spec.repos"),
        (src("jira", "    repo:\n      byTeam: {}\n"), "squad.yaml:13: a {} map; write it as a block map; squad.yaml takes block maps, lists and one-line values"),
        (src("email", ""), "squad.yaml:11: unknown source kind email; known: cards, jira, github-issues, gitlab-issues, gitlab-pipeline, vigil"),
        (src("vigil", "    into: later\n"), "squad.yaml:12: spec.sources.into is later, not owner or lead"),
        (src("vigil", "    every: 5w\n"), "squad.yaml:12: spec.sources.every is 5w, not a count above 0 then s, m, h or d"),
        (src("cards", "    every: 5m\n"), "squad.yaml:12: spec.sources.every does not apply to kind cards"),
        (src("vigil", "    colour: red\n"), "squad.yaml:12: unknown key spec.sources.colour"),
        (src("vigil", "  - name: s\n    kind: cards\n"), "squad.yaml:12: source s is set twice (first at line 10)"),
        (src("vigil", "  - kind: cards\n"), "squad.yaml:12: a source needs a name and a kind"),
        (src("cards", "  - name: more\n    kind: cards\n"), "squad.yaml:12: a second cards source (first at line 10)"),
        (src("github-issues", "    repos: []\n"), "squad.yaml:12: spec.sources.repos is empty; leave it out to take every repo"),
        (format!("{SQ}  sources:\n  - name: ../x\n    kind: vigil\n"), "squad.yaml:7: source name ../x: letters, digits, - and _ only"),
        (format!("{SQ}  sources:\n  - name: cards\n    kind: vigil\n"), "squad.yaml:7: source name cards is for the cards source"),
        (format!("{SQ}  sources: cards\n"), "squad.yaml:6: spec.sources must be a list"),
        (format!("{SQ}  secrets:\n    A: []\n"), "squad.yaml:7: spec.secrets.A is empty; give a reference: env:NAME or keychain:NAME"),
        (format!("{SQ}  secrets:\n    A:\n    - env:A\n    - hunter2\n"), "squad.yaml:9: spec.secrets.A is a value; give a reference: env:NAME or keychain:NAME"),
        (format!("{SQ}  secrets:\n    A: [env:A, ghp_abc]\n"), "squad.yaml:7: spec.secrets.A holds a secret as a value; give a reference: env:NAME or keychain:NAME"),
    ];
    for (text, want) in cases {
        assert_eq!(squad_err(&text), want, "{text}");
    }
}

#[test]
fn a_sources_mistake_waits_its_turn_and_a_malformed_list_is_blamed_itself() {
    let gh = "  sources:\n  - name: gh\n    kind: github-issues\n    repos: [a]\n    auth:\n      token: T\n";
    let cases = [
        (format!("{SQ}  wrkers: 4\n  sources:\n  - name: s\n    kind: email\n"), "squad.yaml:6: unknown key spec.wrkers"),
        (format!("{SQ}  sources:\n  - name: s\n    kind: email\n  wrkers: 4\n"), "squad.yaml:8: unknown source kind email; known: cards, jira, github-issues, gitlab-issues, gitlab-pipeline, vigil"),
        (format!("{SQ}  repos: a\n  secrets:\n    T: env:T\n{gh}"), "squad.yaml:6: spec.repos must be a list"),
        (format!("{SQ}{gh}  repos: a\n  secrets:\n    T: env:T\n"), "squad.yaml:12: spec.repos must be a list"),
        (format!("{SQ}  repos: [a]\n  secrets:\n  - T\n{gh}"), "squad.yaml:7: spec.secrets must be a mapping"),
    ];
    for (text, want) in cases {
        assert_eq!(squad_err(&text), want, "{text}");
    }
}

#[test]
fn a_machine_secret_list_renders_back_as_a_list() {
    let text = format!(
        "{MA}  secrets:\n    SLACK: [env:SLACK, keychain:squad-slack]\n    ONE: [env:ONE]\n"
    );
    let m = parse_machine(&text).unwrap();
    assert_eq!(
        m.secrets,
        vec![
            ("SLACK".into(), "env:SLACK, keychain:squad-slack".into()),
            ("ONE".into(), "env:ONE".into())
        ]
    );
    let out = render_machine(&m);
    assert!(
        out.contains("    SLACK: [env:SLACK, keychain:squad-slack]\n    ONE: \"env:ONE\"\n"),
        "{out}"
    );
    assert_eq!(parse_machine(&out).unwrap().secrets, m.secrets);
}

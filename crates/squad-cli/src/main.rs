mod api;
mod card;
mod catalog;

use squad_adapters::board;
use squad_adapters::cache::{self, CachedStore};
use squad_adapters::chief_ask;
use squad_adapters::desk::SystemDesk;
use squad_adapters::doctor::{self, Row};
use squad_adapters::forward;
use squad_adapters::history;
use squad_adapters::intake::Intake;
use squad_adapters::lead::{self, Lead, Proposal};
use squad_adapters::live;
use squad_adapters::ops::SystemOps;
use squad_adapters::remote;
use squad_adapters::services::{self, Ctl, Kind, Units};
use squad_adapters::setup::{self as setup_q, answers_file, choose, host_name, Answers, Paths};
use squad_adapters::telemetry;
use squad_adapters::{
    builtin, chief_lock, chief_rules_file, evidence, forge_command, forge_for, harness, home,
    lease_hook_output, load_chief_rules, load_machine, machine_file, ship, wall_now, AdapterForge,
    CommandLaunch, CommandNotifier, FileStore, Held, SystemClock, SystemLoad, FORGE_TIMEOUT,
    STATE_DIR,
};
use squad_core::applied::render;
use squad_core::chief::{Chief, EVERY_MIN};
use squad_core::cmds::Exit;
use squad_core::cmds::Ops;
use squad_core::config::{self, parse_machine, render_machine, ConfigError, Machine};
use squad_core::feed::{needs_you_text, Ask, SURFACES};
use squad_core::fence::{self, FenceError, Want};
use squad_core::json::{dumps, parse, Value};
use squad_core::model::Source;
use squad_core::owner::Front;
use squad_core::queue::{Host, Load, TICK_SEC};
use squad_core::verdict::{self, Capture, Inputs};
use squad_core::{iso, slug, Engine, Store};
use std::env;
use std::fs;
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

fn main() -> ExitCode {
    match forward::route(env::args().skip(1).collect()) {
        Ok(a) => dispatch(a),
        Err(done) => done,
    }
}

fn dispatch(a: Vec<String>) -> ExitCode {
    match a.first().map(String::as_str) {
        Some("lease") => lease(&a),
        Some("record") => record(&a),
        Some("work") => work(&a),
        Some("harness") => harness_cmd(&a),
        Some("ship") => ship(&a),
        Some("run-info") => run_info(&a),
        Some(
            cmd @ ("run" | "end" | "reopen" | "tell" | "inbox" | "watch" | "post" | "read"
            | "react" | "resolve" | "settle"),
        ) => board_cmd(cmd, a.clone()),
        Some("tick") => tick(&a),
        Some("context") => context(&a),
        Some("propose") => propose(&a),
        Some("commands") => commands(),
        Some("card") => card::run(&a),
        Some("status") => status(&a),
        Some("lead-chat") => lead_chat(&a),
        Some("snapshot") if a.len() == 2 && a[1] == "--json" => snapshot(),
        Some("config") => config(&a),
        Some("show") => show_config(&a),
        Some("sources") => sources(&a),
        Some("intake" | "tracker") => intake(&a),
        Some("verdict") => verdict_cmd(&a),
        Some("evidence") => evidence_cmd(&a),
        Some("setup") => setup(&a),
        Some("plan") if a.len() == 1 => plan(),
        Some("apply") if a.len() == 1 || a.len() == 2 && a[1] == "--force" => apply(a.len() == 2),
        Some(cmd @ ("validate" | "plan" | "diff" | "apply")) => project_cmd(cmd, &a),
        Some("doctor") if a.len() == 1 || a.len() == 2 && a[1] == "--json" => doctor(a.len() == 2),
        Some(
            "start" | "stop" | "rename" | "model" | "archive" | "channel" | "lead" | "wait"
            | "report" | "unread" | "unarchive" | "revive" | "snooze" | "schedule",
        ) => lead(&a),
        Some("ask") => ask(&a),
        Some("now") => now(&a),
        Some("answer") => answer(&a),
        Some("needs-you") if a.len() == 1 || a.len() == 2 && a[1] == "--json" => {
            needs_you(a.len() == 2)
        }
        Some("undo") if a.len() == 2 => undo(&a[1]),
        Some("history") => history_cmd(&a),
        Some("lead-live") => lead_live_cmd(&a),
        Some("telemetry") => telemetry_cmd(&a),
        Some("chief") if a.get(1).map(String::as_str) == Some("history") => chief_history(&a),
        Some("chief")
            if matches!(
                a.get(1).map(String::as_str),
                Some("ask" | "send" | "goals" | "memory" | "wake" | "status")
            ) =>
        {
            chief_talk(&a)
        }
        Some("chief") if a.len() == 1 || a.len() == 2 && a[1] == "--once" => chief(a.len() == 2),
        Some("gc") => gc(&a),
        Some("devices") => remote::devices(&a),
        Some("pair") => forward::pair(&a),
        Some("remote") => forward::status(&a),
        Some("remote-serve") => remote_serve(&a),
        Some("update") => update(&a),
        Some(cmd) if api::ROUTED.contains(&cmd) => routed(&a),
        _ => {
            eprintln!(
                "usage: squad lease <project> <key> | squad record <project> <key> [--dispatch <id> --attempt <n>] [--status <s>[,<s>...]] --json <fields> | squad run <project> <key>... | squad ship <project> <run> | squad run-info <project> <key> --json | squad harness check <project> [--timeout <seconds>] | squad end <project> <card> <outcome> [reason] | squad tell <project> <text> | squad inbox <project> [--json] | squad history <project> <thread> [--since <n>] [--json] | squad telemetry <project> [--last <n>] | squad watch <project> [--loop] | squad tick <project> [--loop] | squad status [<project>] [--json] | squad config <project> [--json] | squad show <project> --json | squad sources <project> --json | squad intake <project> [--json] [--dry-run] | squad tracker comment <project> <draft-id> [--text-file <f>] [--status in-progress] | squad verdict <project> <task_id> [--also <repo>]... [--captures <dir>] | squad evidence <project> <task_id> [--repo <repo>] | squad setup [--answers <file>] | squad plan | squad apply [--force] | squad doctor [--json] | squad validate <project> | squad plan <project> | squad diff <project> | squad apply <project> | squad ask <project> <question> [--card <key>] [--session <id>] [--option <text>]... [--default <text>] [--link <url>] [--thread <thread>] | squad now <project> [<text> | --clear] | squad needs-you [--json] | squad undo <id> | squad answer <feed-id> <text> [--via cli|cockpit|chief] | squad chief [--once] | squad chief ask <text> [--attach <file>]... [--json] | squad chief send <draft-id> [--json] | squad chief goals [<text> | --clear] [--json] | squad chief memory [--forget <n> | --forget-id <id> | --clear] [--json] | squad chief wake [--json] | squad chief status [--json] | squad chief history [--since <n>] [--json] | squad gc [--days <n>] [--apply] | squad update [--check] [--json] [--source <git url>] | squad lead-chat <project> [--json] | squad snapshot --json | squad devices [--json] | squad devices add <name> <public key> | squad devices rm <name> | squad pair <name> [--json] | squad remote [--json] | squad remote-serve --device <name>"
            );
            ExitCode::from(2)
        }
    }
}

fn remote_serve(a: &[String]) -> ExitCode {
    match a {
        [_, flag, device] if flag == "--device" => remote::serve(device, dispatch),
        _ => {
            eprintln!("usage: squad remote-serve --device <name>");
            ExitCode::from(2)
        }
    }
}

fn lease(a: &[String]) -> ExitCode {
    if a.len() < 2 || !slug(&a[1], 61) {
        eprintln!("usage: bin/squad lease <project> ...");
        return ExitCode::from(1);
    }
    let (p, key) = (&a[1], a.get(2).map_or("", String::as_str));
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let mut payload = String::new();
    if !io::stdin().is_terminal() && io::stdin().read_to_string(&mut payload).is_err() {
        payload.clear();
    }
    let secs = match engine.config(p) {
        Ok(cfg) => cfg.limits.lease_seconds,
        Err(e) => return refused(&root.join(STATE_DIR), e),
    };
    match engine.lease(p, key, &payload, secs) {
        Ok(Some(words)) => println!("{}", lease_hook_output(p, key, &words)),
        Ok(None) => {}
        Err(e) => {
            eprintln!("squad: {p}/{key}: lease: {e}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn record(a: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("usage: squad record <project> <key> [--dispatch <id> --attempt <n>] [--status <s>[,<s>...]] --json <fields>");
        ExitCode::from(2)
    };
    if a.len() < 3 || !slug(&a[1], 61) || !slug(&a[2], 81) {
        return usage();
    }
    let (p, key) = (&a[1], &a[2]);
    let (mut dispatch, mut attempt, mut status, mut fields) = (None, None, None, None);
    for pair in a[3..].chunks(2) {
        let [flag, v] = pair else { return usage() };
        let slot = match flag.as_str() {
            "--dispatch" => &mut dispatch,
            "--attempt" => &mut attempt,
            "--status" => &mut status,
            "--json" => &mut fields,
            _ => return usage(),
        };
        if slot.replace(v.as_str()).is_some() {
            return usage();
        }
    }
    let Some(Ok(Value::Obj(fields))) = fields.map(parse) else {
        return usage();
    };
    let attempt = match attempt.map(str::parse::<u32>) {
        None => None,
        Some(Ok(n)) => Some(Value::int(n.into())),
        Some(Err(_)) => return usage(),
    };
    let mut expect = Vec::new();
    match (dispatch, attempt) {
        (Some(d), Some(n)) => {
            expect.push(("dispatch", Want::Is(Value::str(d))));
            expect.push(("attempt", Want::Is(n)));
        }
        (None, None) => {}
        _ => return usage(),
    }
    let statuses: Vec<Value> = match status.or(dispatch.map(|_| "running")) {
        Some(s) if s.split(',').any(str::is_empty) => return usage(),
        Some(s) => s.split(',').map(Value::str).collect(),
        None => Vec::new(),
    };
    match statuses.len() {
        0 => {}
        1 => expect.push(("status", Want::Is(statuses[0].clone()))),
        _ => expect.push(("status", Want::AnyOf(statuses))),
    }
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    if !engine.store.is_dir(p) {
        eprintln!("squad: {p}: no such project");
        return ExitCode::from(2);
    }
    let path = format!("{p}/workers/{key}.json");
    let held = match engine.store.lock(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("squad: {p}/{key}: record: {e}");
            return ExitCode::from(1);
        }
    };
    let mut data = fence::read(&engine.store, &path);
    for (k, v) in fields {
        data.set(&k, v);
    }
    let written = fence::put(&Held(&engine.store), &path, data, &expect);
    drop(held);
    match written {
        Ok(v) => {
            println!("{}", dumps(&v, None));
            ExitCode::SUCCESS
        }
        Err(FenceError::Refused(why)) => {
            eprintln!("squad: {p}/{key}: transition refused: {why}");
            ExitCode::from(if why.ends_with(": squad moved on from this attempt") {
                3
            } else {
                2
            })
        }
        Err(FenceError::Io(e)) => {
            eprintln!("squad: {p}/{key}: record: {e}");
            ExitCode::from(1)
        }
    }
}

fn work(a: &[String]) -> ExitCode {
    let print = a.len() == 4 && a[3] == "--print-prompt";
    if (a.len() != 3 && !print) || !slug(&a[1], 61) || !slug(&a[2], 200) {
        eprintln!("usage: squad work <project> <key> [--print-prompt]");
        return ExitCode::from(2);
    }
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    match print {
        true => builtin::print_prompt(&root, &a[1], &a[2]),
        false => builtin::work(&root, &a[1], &a[2]),
    }
}

fn evidence_cmd(a: &[String]) -> ExitCode {
    let repo = match a.get(3..) {
        Some([]) => None,
        Some([flag, r]) if flag == "--repo" && slug(r, 61) => Some(r.as_str()),
        _ => Some(""),
    };
    let (Some(p), Some(task)) = (a.get(1), a.get(2)) else {
        return evidence_usage();
    };
    if repo == Some("") || !slug(p, 61) || !slug(task, 120) {
        return evidence_usage();
    }
    let Some(root) = state_root() else {
        return no_root();
    };
    evidence::run(&root, p, task, repo)
}

fn evidence_usage() -> ExitCode {
    eprintln!("usage: squad evidence <project> <task_id> [--repo <repo>]");
    ExitCode::from(2)
}

fn harness_cmd(a: &[String]) -> ExitCode {
    let secs = match a.get(3..).unwrap_or_default() {
        [] => Some(3600),
        [flag, n] if flag == "--timeout" => n.parse::<u64>().ok().filter(|n| *n > 0),
        _ => None,
    };
    let p = a.get(2).filter(|p| slug(p, 61));
    let (Some(secs), Some("check"), Some(p)) = (secs, a.get(1).map(String::as_str), p) else {
        eprintln!("usage: squad harness check <project> [--timeout <seconds>]");
        return ExitCode::from(2);
    };
    let Some(root) = state_root() else {
        return no_root();
    };
    harness::check(&root, p, std::time::Duration::from_secs(secs))
}

fn ship(a: &[String]) -> ExitCode {
    if a.len() != 3 || !slug(&a[1], 61) || !slug(&a[2], 120) {
        eprintln!("usage: squad ship <project> <run>");
        return ExitCode::from(2);
    }
    let Some(root) = state_root() else {
        return no_root();
    };
    match ship::ship(
        &root,
        &a[1],
        &a[2],
        &env::var_os("PATH").unwrap_or_default(),
    ) {
        Ok(done) => {
            println!("{}", done.url);
            match done.held {
                None => println!("merged"),
                Some(why) => println!("not merged: {why}"),
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("squad ship: {}: {why}", a[2]);
            ExitCode::from(1)
        }
    }
}

fn run_info(a: &[String]) -> ExitCode {
    if a.len() != 4 || a[3] != "--json" || !slug(&a[1], 61) || !slug(&a[2], 81) {
        eprintln!("usage: squad run-info <project> <key> --json");
        return ExitCode::from(2);
    }
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    match engine.run_info(&a[1], &a[2], &root, &FileStore::new(&root)) {
        Ok(v) => {
            println!("{}", dumps(&v, Some(2)));
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("squad run-info: {why}");
            ExitCode::from(1)
        }
    }
}

fn lead(a: &[String]) -> ExitCode {
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    api::call(&Lead::at(root), a)
}

fn intake(a: &[String]) -> ExitCode {
    let Some(root) = state_root() else {
        return no_root();
    };
    api::call(&Intake::at(root), a)
}

// ponytail: the CI config paths a docs-only diff may touch, fixed; a project setting once a layout needs another.
const CI_CONFIG: [&str; 3] = [".gitlab-ci.yml", ".github/", ".gitlab/"];

fn verdict_cmd(a: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("usage: squad verdict <project> <task_id> [--also <repo>]... [--captures <dir>]");
        ExitCode::from(2)
    };
    let (mut words, mut also, mut captures) = (Vec::new(), Vec::new(), None);
    let mut it = a.iter().skip(1);
    while let Some(w) = it.next() {
        if !matches!(w.as_str(), "--also" | "--captures") {
            words.push(w.as_str());
            continue;
        }
        match (w.as_str(), it.next()) {
            ("--also", Some(r)) if !r.contains('/') => also.push(r.clone()),
            ("--captures", Some(d)) => captures = Some(PathBuf::from(d)),
            _ => return usage(),
        }
    }
    let [p, task] = words[..] else {
        return usage();
    };
    if !slug(p, 61) || !slug(task, 120) {
        return usage();
    }
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let runs = root.join(engine.pipeline(p).runs);
    let run = runs.join(task);
    let read = |f: &Path| fs::read(f).map(|b| String::from_utf8_lossy(&b).into_owned());
    let ev = read(&run.join("evidence.json"))
        .map_err(|e| e.to_string())
        .and_then(|t| parse(&t));
    let ev = match ev {
        Ok(v @ Value::Obj(_)) => v,
        other => {
            let why = other.err().unwrap_or_else(|| "not a JSON object".into());
            eprintln!(
                "squad verdict: no readable {}/evidence.json ({why}): run the evidence step first",
                run.display()
            );
            return ExitCode::from(1);
        }
    };
    let dir = captures.unwrap_or_else(|| runs.join(".contracts").join(task));
    let names: Vec<String> = fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let capture = |kind: &str| {
        verdict::latest(&names, kind).map(|n| (n.clone(), read(&dir.join(n)).unwrap_or_default()))
    };
    let (review, critic) = (capture("adversarial-review"), capture("design-critic"));
    let state = read(&run.join("STATE.md")).unwrap_or_default();
    let v = verdict::judge(&Inputs {
        task_id: task,
        evidence: &ev,
        state: &state,
        review: review.as_ref().map(|(name, text)| Capture { name, text }),
        critic: critic.as_ref().map(|(name, text)| Capture { name, text }),
        ci_paths: &CI_CONFIG,
        also: &also,
    });
    let evidence_md = run.join("EVIDENCE.md");
    let written = fs::write(run.join("verdict.json"), dumps(&v, Some(1)) + "\n").and_then(|()| {
        match read(&evidence_md) {
            Ok(md) => fs::write(&evidence_md, verdict::with_block(&md, &v)),
            Err(_) => Ok(()),
        }
    });
    if let Err(e) = written {
        eprintln!("squad verdict: {}: {e}", run.display());
        return ExitCode::from(1);
    }
    println!("{}", v.get("overall").and_then(Value::as_str).unwrap_or(""));
    ExitCode::SUCCESS
}

fn routed(a: &[String]) -> ExitCode {
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: FileStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let ops = || SystemOps {
        root: root.clone(),
        state: state.clone(),
    };
    let desk = SystemDesk {
        ops: ops(),
        forge: AdapterForge {
            root: root.clone(),
            command: env::var("SQUAD_FORGE_COMMAND").ok(),
            timeout: FORGE_TIMEOUT,
        },
    };
    let front = Front {
        engine: &engine,
        desk: &desk,
        ops: &ops(),
    };
    api::call(&front, a)
}

fn no_root() -> ExitCode {
    eprintln!("squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT");
    ExitCode::from(1)
}

fn context(a: &[String]) -> ExitCode {
    if a.len() < 2 || !slug(&a[1], 61) {
        eprintln!("usage: bin/squad context <project> ...");
        return ExitCode::from(1);
    }
    let Some(root) = state_root() else {
        return no_root();
    };
    let parts = lead::capped(lead::context(&root, &a[1], &local_today()));
    if a[2..].iter().any(|x| x == "--json") {
        println!("{}", dumps(&lead::parts_json(&parts), Some(2)));
    } else {
        let texts: Vec<&str> = parts.iter().map(|p| p.text.as_str()).collect();
        println!("{}", texts.join("\n\n"));
    }
    ExitCode::SUCCESS
}

fn local_today() -> String {
    let utc = iso(wall_now())[..10].to_string();
    if env::var_os("SQUAD_NOW").is_some() {
        return utc;
    }
    Command::new("date")
        .arg("+%Y-%m-%d")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|d| d.len() == 10)
        .unwrap_or(utc)
}

fn propose(a: &[String]) -> ExitCode {
    if a.len() < 4 {
        eprintln!("usage: bin/squad propose <repo> <slug> <title>");
        return ExitCode::from(1);
    }
    let Some(root) = state_root() else {
        return no_root();
    };
    let mut text = None;
    if lead::md_slug(&a[2]).is_some() && !io::stdin().is_terminal() {
        let mut t = String::new();
        if let Err(e) = io::stdin().read_to_string(&mut t) {
            eprintln!("squad: propose: stdin: {e}");
            return ExitCode::from(1);
        }
        text = Some(t);
    }
    let author = ["SQUAD_KEY", "CLAUDE_CODE_SESSION_ID"]
        .iter()
        .find_map(|k| env::var(k).ok().filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "a session".into());
    let today = iso(wall_now());
    let p = Proposal {
        repo: &a[1],
        slug: &a[2],
        title: &a[3..].join(" "),
        text: text.as_deref(),
        date: &today[..10],
        author: &author,
    };
    match lead::propose(&root, &p) {
        Ok(done) => {
            if let Some(note) = done.note {
                eprintln!("{note}");
            }
            println!("{}", done.rel);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(1)
        }
    }
}

fn commands() -> ExitCode {
    let Some(root) = state_root() else {
        return no_root();
    };
    let user = env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|h| h.join(".claude")))
        .unwrap_or_default();
    let Value::Arr(mut list) = lead::commands(&root.join(".claude"), &user) else {
        unreachable!("lead::commands returns a list")
    };
    list.extend(catalog::CLI.iter().map(|(name, hint, said)| {
        Value::Obj(vec![
            ("name".into(), Value::str(name)),
            ("description".into(), Value::str(said)),
            ("argument_hint".into(), Value::str(hint)),
            ("source".into(), Value::str("squad")),
        ])
    }));
    println!("{}", dumps(&Value::Arr(list), None));
    ExitCode::SUCCESS
}

fn normalize_squad_root(p: PathBuf) -> PathBuf {
    let is_squad = p.file_name().and_then(|s| s.to_str()) == Some("squad");
    let is_claude = p
        .parent()
        .and_then(|d| d.file_name())
        .and_then(|s| s.to_str())
        == Some(".claude");
    if is_squad && is_claude {
        match p.parent().and_then(Path::parent) {
            Some(base) if !base.as_os_str().is_empty() => return base.to_path_buf(),
            _ => return PathBuf::from("."),
        }
    }
    p
}

fn state_root() -> Option<PathBuf> {
    if let Some(r) = env::var_os("SQUAD_ROOT").filter(|r| !r.is_empty()) {
        return Some(normalize_squad_root(PathBuf::from(r)));
    }
    let exe = env::current_exe().ok()?.canonicalize().ok()?;
    let cwd = env::current_dir().ok()?;
    [exe, cwd].into_iter().find_map(|start| {
        start
            .ancestors()
            .find(|d| d.join(STATE_DIR).is_dir())
            .map(PathBuf::from)
    })
}

fn update(a: &[String]) -> ExitCode {
    use squad_adapters::update as up;
    let usage = || {
        eprintln!("usage: squad update [--check] [--json] [--source <git url>]");
        ExitCode::from(2)
    };
    let (mut check, mut json, mut source) = (false, false, None);
    let mut it = a[1..].iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--check" => check = true,
            "--json" => json = true,
            "--source" => match it.next() {
                Some(s) if !s.is_empty() => source = Some(s.clone()),
                _ => return usage(),
            },
            _ => return usage(),
        }
    }
    let named = source.or_else(|| {
        env::var("SQUAD_UPDATE_SOURCE")
            .ok()
            .filter(|s| !s.is_empty())
    });
    if (named.is_some() || !check) && chief_ask::caller_is_agent(Path::new(""), Path::new("")) {
        eprintln!(
            "squad: update: an agent may only run squad update --check with the default source"
        );
        return ExitCode::from(1);
    }
    let tries = named.map_or_else(up::defaults, |s| vec![s]);
    let mut found = None;
    let mut errors = Vec::new();
    for t in &tries {
        match up::latest(t) {
            Ok(sha) => {
                found = Some((t.clone(), sha));
                break;
            }
            Err(e) => errors.push(e),
        }
    }
    let Some((source, latest)) = found else {
        for e in errors {
            eprintln!("squad: update: {e}");
        }
        return ExitCode::from(1);
    };
    let installed = up::installed();
    let current = installed.as_deref() == Some(latest.as_str());
    let updated = !check && !current;
    if updated {
        if let Err(e) = up::install(&source) {
            eprintln!("squad: update: {e}");
            return ExitCode::from(1);
        }
    }
    let short = |s: &str| s.chars().take(7).collect::<String>();
    if json {
        let opt = |s: Option<&str>| s.map_or(Value::Null, Value::str);
        let v = Value::Obj(vec![
            ("source".into(), Value::str(&source)),
            ("installed".into(), opt(installed.as_deref())),
            ("latest".into(), Value::str(&latest)),
            ("current".into(), Value::Bool(current || updated)),
            ("updated".into(), Value::Bool(updated)),
        ]);
        println!("{}", dumps(&v, None));
    } else if updated {
        println!("squad: updated to {}", short(&latest));
    } else if current {
        println!("squad: already at the latest, {}", short(&latest));
    } else {
        println!(
            "squad: {} is available (installed: {}); run squad update",
            short(&latest),
            installed.as_deref().map_or("not from git".into(), short)
        );
    }
    ExitCode::SUCCESS
}

fn gc(a: &[String]) -> ExitCode {
    let (mut days, mut apply, mut i) = (14u64, false, 1usize);
    while i < a.len() {
        match a[i].as_str() {
            "--apply" => {
                apply = true;
                i += 1;
            }
            "--days" => {
                let Some(val) = a.get(i + 1).and_then(|s| s.parse::<u64>().ok()) else {
                    eprintln!("usage: squad gc [--days <n>] [--apply]");
                    return ExitCode::from(2);
                };
                days = val;
                i += 2;
            }
            _ => {
                eprintln!("usage: squad gc [--days <n>] [--apply]");
                return ExitCode::from(2);
            }
        }
    }
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    match engine.gc(days, apply) {
        Ok(out) => {
            println!("{}", dumps(&out, Some(1)));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("squad: gc: {e}");
            ExitCode::from(1)
        }
    }
}

fn tick(a: &[String]) -> ExitCode {
    let looping = a.get(2).map(String::as_str) == Some("--loop");
    if a.len() < 2 || !slug(&a[1], 61) || a.len() > 3 || a.len() == 3 && !looping {
        eprintln!("usage: squad tick <project> [--loop]");
        return ExitCode::from(2);
    }
    let every = match number("SQUAD_TICK_SEC") {
        Ok(None) => TICK_SEC,
        Ok(Some(n)) if (60.0..=120.0).contains(&n) => n,
        Ok(Some(n)) => {
            eprintln!("squad: SQUAD_TICK_SEC is {n}; it is 60 to 120 seconds");
            return ExitCode::from(1);
        }
        Err(code) => return code,
    };
    let (load_max, machine) = match tick_limits() {
        Ok(l) => l,
        Err(code) => return code,
    };
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: FileStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let launch = CommandLaunch {
        root: root.clone(),
        state,
    };
    let forge = AdapterForge {
        root,
        command: forge_command(&engine, &a[1]),
        timeout: FORGE_TIMEOUT,
    };
    let host = Host {
        load: &SystemLoad,
        forge: &forge,
        launch: &launch,
        load_max,
        machine: &machine,
    };
    let p = &a[1];
    if let Err(e) = engine.config(p) {
        return refused(&launch.state, e);
    }
    let mut failed = false;
    let rounds = if looping { None } else { Some(1) };
    engine.tick_loop(p, &host, every, rounds, &mut |r| match r {
        Ok(steps) => steps.iter().for_each(|s| println!("{s}")),
        Err(e) => {
            eprintln!("squad: {p}: tick: {e}");
            failed = true;
        }
    });
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn status(a: &[String]) -> ExitCode {
    let all = a.len() == 1 || a[1].starts_with('-');
    if !all && !slug(&a[1], 61) {
        eprintln!("usage: bin/squad status <project> ...");
        return ExitCode::from(1);
    }
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: CachedStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let flag = |f: &str| a.iter().any(|x| x == f);
    if all {
        return match board::leads(&engine, &root, &state) {
            Ok(ls) if flag("--json") => {
                println!("{}", dumps(&ls, Some(2)));
                ExitCode::SUCCESS
            }
            Ok(ls) => {
                println!("{}", board::leads_text(&engine, &ls));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("squad: status: {e}");
                ExitCode::from(1)
            }
        };
    }
    let forge = AdapterForge {
        root,
        command: None,
        timeout: FORGE_TIMEOUT,
    };
    let p = &a[1];
    let lead = board::lead_with_asleep(&engine, p, &forge.root);
    let st = match engine.status(p, &forge, lead) {
        Ok(st) => st,
        Err(e) => {
            eprintln!("squad: {p}: status: {e}");
            return ExitCode::from(1);
        }
    };
    if flag("--idle") {
        let running = match st.get("workers") {
            Some(Value::Arr(ws)) => ws
                .iter()
                .any(|w| w.get("status").and_then(Value::as_str) == Some("running")),
            _ => false,
        };
        return ExitCode::from(u8::from(running));
    }
    if flag("--json") {
        println!("{}", dumps(&st, Some(2)));
    } else {
        println!("{}", board::status_text(&st));
    }
    ExitCode::SUCCESS
}

fn lead_chat(a: &[String]) -> ExitCode {
    let json = a.len() == 3 && a[2] == "--json";
    if !(a.len() == 2 || json) || !slug(&a[1], 61) {
        eprintln!("usage: squad lead-chat <project> [--json]");
        return ExitCode::from(2);
    }
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let p = &a[1];
    if !engine.exists(&format!("{p}/SQUAD.md")) {
        return fail(Exit(format!("squad: no project {p}")));
    }
    match engine.lead_thread(p) {
        Ok((id, created)) if json => {
            let mut v = Value::Obj(Vec::new());
            v.set("project", Value::str(p));
            v.set("thread", Value::str(&id));
            v.set("created", Value::Bool(created));
            println!("{}", dumps(&v, None));
        }
        Ok((id, _)) => println!("{id}"),
        Err(e) => return fail(Exit(format!("squad: lead-chat: {e}"))),
    }
    ExitCode::SUCCESS
}

fn snapshot() -> ExitCode {
    let Some(root) = state_root() else {
        return no_root();
    };
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: CachedStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let forge = AdapterForge {
        root: root.clone(),
        command: None,
        timeout: FORGE_TIMEOUT,
    };
    match board::snapshot(&engine, &root, &state, &forge) {
        Ok(v) => {
            println!("{}", dumps(&v, None));
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("squad: snapshot: {e}");
            ExitCode::from(1)
        }
    }
}

fn number(name: &str) -> Result<Option<f64>, ExitCode> {
    match env::var(name) {
        Err(_) => Ok(None),
        Ok(s) => s.trim().parse().map(Some).map_err(|_| {
            eprintln!("squad: {name} is {s:?}, not a number");
            ExitCode::from(1)
        }),
    }
}

fn load_env() -> Result<Option<f64>, ExitCode> {
    match number("SQUAD_LOAD_MAX")? {
        Some(n) if !n.is_finite() || n < 0.0 => {
            eprintln!("squad: SQUAD_LOAD_MAX is {n}; it is a number from 0 up");
            Err(ExitCode::from(1))
        }
        n => Ok(n),
    }
}

fn machine() -> Result<Machine, ExitCode> {
    let (file, required) = machine_file();
    load_machine(&file, required).map_err(|e| {
        eprintln!("{e}");
        ExitCode::from(1)
    })
}

fn state_engine() -> Result<(Engine<FileStore, SystemClock>, PathBuf), ExitCode> {
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return Err(ExitCode::from(1));
    };
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: FileStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    Ok((engine, root))
}

fn ask(a: &[String]) -> ExitCode {
    let mut q = Ask::default();
    let mut words = Vec::new();
    let mut it = a.iter().skip(1);
    while let Some(w) = it.next() {
        let slot = match w.as_str() {
            "--card" => &mut q.card,
            "--session" => &mut q.session,
            "--default" => &mut q.default,
            "--link" => &mut q.link,
            "--thread" => &mut q.thread,
            "--option" => {
                q.options.push(String::new());
                q.options.last_mut().unwrap()
            }
            _ => {
                words.push(w.as_str());
                continue;
            }
        };
        let Some(v) = it.next().filter(|v| !v.starts_with("--")) else {
            return fail(Exit(format!("squad: {w} needs a value")));
        };
        *slot = v.clone();
    }
    if words.len() < 2 {
        eprintln!("usage: squad ask <project> <question> [--card <key>] [--session <id>] [--option <text>]... [--default <text>] [--link <url>] [--thread <thread>]");
        return ExitCode::from(2);
    }
    q.project = words[0].to_string();
    q.question = words[1..].join(" ");
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    q.actor = chief_ask::actor(&root, &root.join(STATE_DIR));
    match engine.ask(&q) {
        Ok(line) => println!("{}", dumps(&line, None)),
        Err(e) => return fail(Exit(format!("squad: ask: {e}"))),
    }
    ExitCode::SUCCESS
}

fn now(a: &[String]) -> ExitCode {
    if a.len() < 2 {
        eprintln!("usage: squad now <project> [<text> | --clear]");
        return ExitCode::from(2);
    }
    let clear = a[2..].iter().any(|x| x == "--clear");
    let text = a[2..]
        .iter()
        .filter(|x| *x != "--clear")
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    if clear && !text.trim().is_empty() {
        eprintln!("usage: squad now <project> [<text> | --clear]");
        return ExitCode::from(2);
    }
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let done = if clear || !text.trim().is_empty() {
        engine.set_now(&a[1], &text)
    } else {
        engine.get_now(&a[1])
    };
    match done {
        Ok(line) => println!("{}", dumps(&line, None)),
        Err(e) => return fail(Exit(format!("squad: now: {e}"))),
    }
    ExitCode::SUCCESS
}

fn answer(a: &[String]) -> ExitCode {
    let usage = "usage: squad answer <feed-id> <text> [--via cli|cockpit|chief]";
    let mut a = a[1..].to_vec();
    let n = a.len();
    let mut surface = "cli".to_string();
    if n >= 3 && a[n - 2] == "--via" {
        if !SURFACES.contains(&a[n - 1].as_str()) {
            eprintln!("squad: answer: --via is cli, cockpit or chief");
            return ExitCode::from(2);
        }
        surface = a.pop().unwrap_or_default();
        a.pop();
    }
    let words = a.get(1..).unwrap_or_default().join(" ");
    if words.trim().is_empty() {
        eprintln!("{usage}");
        return ExitCode::from(2);
    }
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let agent = chief_ask::caller_is_agent(&root, &root.join(STATE_DIR));
    match engine.answer_as(&a[0], &words, &surface, agent) {
        Ok(line) => println!("{}", dumps(&line, None)),
        Err(e) => return fail(e),
    }
    ExitCode::SUCCESS
}

fn needs_you(json: bool) -> ExitCode {
    let Some(root) = state_root() else {
        return no_root();
    };
    match cache::needs_you(&root) {
        Ok(v) if json => println!("{}", dumps(&v, None)),
        Ok(v) => println!("{}", needs_you_text(&v)),
        Err(e) => return fail(Exit(format!("squad: needs-you: {e}"))),
    }
    ExitCode::SUCCESS
}

fn undo(id: &str) -> ExitCode {
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    match engine.chief_undo(id) {
        Ok(line) => println!("{line}"),
        Err(e) => return fail(Exit(format!("squad: undo: {e}"))),
    }
    ExitCode::SUCCESS
}

const CHIEF_USAGE: &str = "usage: squad chief ask <text> [--attach <file>]... [--json] | squad chief send <draft-id> [--json] | squad chief goals [<text> | --clear] [--json] | squad chief memory [--forget <n> | --forget-id <id> | --clear] [--json] | squad chief wake [--json] | squad chief status [--json] | squad chief history [--since <n>] [--json]";

fn chief_talk(a: &[String]) -> ExitCode {
    let sub = a[1].as_str();
    let (a, attach) = match squad_core::chief_talk::split_attach(&a[2..]) {
        Some((rest, paths)) if sub == "ask" || paths.is_empty() => (
            a[..2].iter().chain(&rest).cloned().collect::<Vec<_>>(),
            paths,
        ),
        _ => {
            eprintln!("{CHIEF_USAGE}");
            return ExitCode::from(2);
        }
    };
    let a = a.as_slice();
    let flag = |f: &str| a.iter().any(|x| x == f);
    let (json, clear) = (flag("--json"), flag("--clear"));
    let forget = a.iter().position(|x| x == "--forget");
    let forget_id = a.iter().position(|x| x == "--forget-id");
    let words = a[2..]
        .iter()
        .enumerate()
        .filter(|(i, x)| {
            !["--json", "--clear", "--forget", "--forget-id"].contains(&x.as_str())
                && forget.is_none_or(|f| *i + 2 != f + 1)
                && forget_id.is_none_or(|f| *i + 2 != f + 1)
        })
        .map(|(_, x)| x.clone())
        .collect::<Vec<_>>()
        .join(" ");
    let wrong = match sub {
        "ask" => words.trim().is_empty(),
        "send" => words.trim().is_empty() || words.contains(' '),
        "wake" | "status" => !words.is_empty(),
        "goals" => clear && !words.is_empty(),
        _ => {
            !words.is_empty()
                || clear && (forget.is_some() || forget_id.is_some())
                || forget.is_some() && forget_id.is_some()
        }
    };
    if wrong
        || forget.is_some_and(|f| a.get(f + 1).is_none_or(|n| n.parse::<usize>().is_err()))
        || forget_id.is_some_and(|f| a.get(f + 1).is_none_or(|n| n.is_empty()))
    {
        eprintln!("{CHIEF_USAGE}");
        return ExitCode::from(2);
    }
    let cfg = match machine() {
        Ok(m) => m.chief_talk,
        Err(code) => return code,
    };
    if sub == "status" {
        let mut o = Value::Obj(Vec::new());
        o.set("enabled", Value::Bool(cfg.enabled));
        o.set("wakeMinutes", Value::int(cfg.wake_minutes.into()));
        o.set("memory", Value::Bool(cfg.memory));
        o.set("timeoutSeconds", Value::int(cfg.timeout_seconds.into()));
        println!("{}", dumps(&o, None));
        return ExitCode::SUCCESS;
    }
    if !cfg.enabled {
        return fail(Exit(
            "squad: chief: the chief is off in machine.yaml".into(),
        ));
    }
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let state = root.join(STATE_DIR);
    let fail = |e: String| fail(Exit(e));
    let owner_only = |what: &str| {
        chief_ask::caller_is_agent(&root, &state)
            .then(|| format!("squad: chief: only the owner {what}; an agent may not"))
    };
    match sub {
        "ask" | "wake" => {
            let agent = chief_ask::caller_is_agent(&root, &state);
            if sub == "ask" {
                if agent {
                    return fail("squad: chief: only the owner asks; an agent may not".into());
                }
                let max = squad_core::chief_talk::MAX_QUESTION_CHARS;
                if words.chars().count() > max {
                    return fail(format!(
                        "squad: chief: the question is at most {max} characters"
                    ));
                }
            }
            let files = match chief_ask::attachments(&attach) {
                Ok(f) => f,
                Err(e) => return fail(e),
            };
            let _wake = if sub == "wake" {
                match chief_ask::wake_lock(&state) {
                    Ok(Some(l)) => Some(l),
                    Ok(None) => return fail("squad: chief: a wake is already running".into()),
                    Err(e) => return fail(format!("squad: chief: {e}")),
                }
            } else {
                None
            };
            let (kind, question) = if sub == "wake" {
                if let Err(e) = engine.chief_wake_begin(agent) {
                    return fail(e.to_string());
                }
                ("wake", squad_core::chief_talk::WAKE_QUESTION.to_string())
            } else {
                ("ask", words)
            };
            let goals = !engine.chief_goals().is_empty();
            if sub == "wake" && !goals {
                eprintln!("squad: chief: no goals set (squad chief goals \"<text>\"); the heartbeat has nothing to compare against");
            }
            let mut turn = chief_ask::turn(&engine, &root, kind, &question, &files, &cfg);
            if let (Ok(v), "wake") = (&mut turn, sub) {
                v.set("goals", Value::Bool(goals));
            }
            chief_show(turn, json, chief_text)
        }
        "goals" => {
            if !words.is_empty() || clear {
                if let Some(why) = owner_only("sets the goals") {
                    return fail(why);
                }
                if let Err(e) = engine.chief_goals_set(&words) {
                    return fail(e.to_string());
                }
            }
            let goals = engine.chief_goals();
            if json {
                let mut o = Value::Obj(Vec::new());
                o.set("goals", Value::str(&goals));
                println!("{}", dumps(&o, None));
            } else {
                println!("{}", squad_core::chief_talk::plain(&goals));
            }
            ExitCode::SUCCESS
        }
        "memory" => {
            if clear || forget.is_some() || forget_id.is_some() {
                if let Some(why) = owner_only("edits the memory") {
                    return fail(why);
                }
                let done = match (forget, forget_id) {
                    (Some(f), _) => engine
                        .chief_forget(a[f + 1].parse().unwrap_or(0))
                        .map(|_| ()),
                    (None, Some(f)) => engine.chief_forget_id(&a[f + 1]).map(|_| ()),
                    _ => engine.chief_memory_clear(),
                };
                if let Err(e) = done {
                    return fail(e.to_string());
                }
            }
            let lines = engine.chief_memory();
            if json {
                let mut o = Value::Obj(Vec::new());
                o.set(
                    "memory",
                    Value::Arr(lines.iter().map(|l| Value::str(l)).collect()),
                );
                o.set(
                    "notes",
                    Value::Arr(
                        lines
                            .iter()
                            .map(|l| {
                                let mut n = Value::Obj(Vec::new());
                                n.set("id", Value::str(&squad_core::chief_talk::note_id(l)));
                                n.set("text", Value::str(l));
                                n
                            })
                            .collect(),
                    ),
                );
                println!("{}", dumps(&o, None));
            } else {
                for (i, l) in lines.iter().enumerate() {
                    println!("{} {}", i + 1, squad_core::chief_talk::plain(l));
                }
            }
            ExitCode::SUCCESS
        }
        _ => {
            if let Some(why) = owner_only("sends a draft") {
                return fail(why);
            }
            chief_show(chief_ask::send(&engine, &root, &words), json, |d| {
                let f = |k: &str| d.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                format!("sent {} to {}", f("id"), f("project"))
            })
        }
    }
}

fn cursor(args: &[String]) -> Option<(Vec<&str>, bool, i64)> {
    let (mut rest, mut json, mut since) = (Vec::new(), false, 0);
    let mut it = args.iter();
    while let Some(w) = it.next() {
        match w.as_str() {
            "--json" => json = true,
            "--since" => since = i64::from(it.next()?.parse::<u32>().ok()?),
            _ => match w.strip_prefix("--since=") {
                Some(n) => since = i64::from(n.parse::<u32>().ok()?),
                None => rest.push(w.as_str()),
            },
        }
    }
    Some((rest, json, since))
}

fn history_cmd(a: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("usage: squad history <project> <thread> [--since <n>] [--json]");
        ExitCode::from(2)
    };
    let Some((rest, json, since)) = cursor(&a[1..]) else {
        return usage();
    };
    let [p, t] = rest[..] else { return usage() };
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    match history::thread(&engine, p, t, since) {
        Ok(v) if json => println!("{}", dumps(&v, None)),
        Ok(v) => println!("{}", history::thread_text(&v)),
        Err(e) => return fail(Exit(e)),
    }
    ExitCode::SUCCESS
}

fn lead_live_cmd(a: &[String]) -> ExitCode {
    let (p, json) = match &a[1..] {
        [p] => (p, false),
        [p, f] if f == "--json" => (p, true),
        _ => {
            eprintln!("usage: squad lead-live <project> [--json]");
            return ExitCode::from(2);
        }
    };
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    match live::lead(&engine, p) {
        Ok(v) if json => println!("{}", dumps(&v, None)),
        Ok(v) => println!("{}", live::lead_text(&v)),
        Err(e) => return fail(Exit(e)),
    }
    ExitCode::SUCCESS
}

fn telemetry_cmd(a: &[String]) -> ExitCode {
    let usage = || {
        eprintln!("usage: squad telemetry <project> [--last <n>]");
        ExitCode::from(2)
    };
    let (p, last) = match &a[1..] {
        [p] => (p, None),
        [p, f, n] if f == "--last" => match n.parse::<usize>() {
            Ok(n) if n > 0 => (p, Some(n)),
            _ => return usage(),
        },
        _ => return usage(),
    };
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let shown = engine
        .config(p)
        .map_err(|e| e.to_string())
        .and_then(|cfg| telemetry::report_file(&telemetry::path(&root, p, &cfg), last));
    match shown {
        Ok(text) => println!("{text}"),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn chief_history(a: &[String]) -> ExitCode {
    let Some((_, json, since)) = cursor(&a[2..]).filter(|(r, _, _)| r.is_empty()) else {
        eprintln!("usage: squad chief history [--since <n>] [--json]");
        return ExitCode::from(2);
    };
    let (engine, _) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let v = history::chief(&engine, since);
    println!(
        "{}",
        if json {
            dumps(&v, None)
        } else {
            history::chief_text(&v)
        }
    );
    ExitCode::SUCCESS
}

fn chief_show(out: Result<Value, String>, json: bool, line: impl Fn(&Value) -> String) -> ExitCode {
    match out {
        Err(e) => fail(Exit(e)),
        Ok(v) => {
            println!("{}", if json { dumps(&v, None) } else { line(&v) });
            ExitCode::SUCCESS
        }
    }
}

fn chief_text(v: &Value) -> String {
    let said = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut out = Vec::new();
    if v.get("quiet").is_some_and(Value::truthy) {
        out.push("quiet: nothing needs the owner".to_string());
    } else {
        out.push(squad_core::chief_talk::plain(&said(v, "answer")));
    }
    if let Some(Value::Arr(ds)) = v.get("dropped") {
        for d in ds {
            out.push(format!(
                "dropped draft for {}: {}",
                squad_core::chief_talk::plain(&said(d, "project")),
                said(d, "reason")
            ));
        }
    }
    if let Some(Value::Arr(ds)) = v.get("drafts") {
        for d in ds {
            out.push(format!(
                "\ndraft {} for {}: {}\n  squad chief send {}",
                said(d, "id"),
                said(d, "project"),
                squad_core::chief_talk::plain(&said(d, "text")),
                said(d, "id")
            ));
        }
    }
    out.join("\n")
}

fn chief(once: bool) -> ExitCode {
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let _lock = match chief_lock(&root.join(STATE_DIR)) {
        Ok(Some(l)) => l,
        Ok(None) => {
            return fail(Exit(
                "squad: chief: another chief runs on this machine".into(),
            ))
        }
        Err(e) => return fail(Exit(format!("squad: chief: {e}"))),
    };
    let m = match machine() {
        Ok(m) => m,
        Err(code) => return code,
    };
    let rules = match load_chief_rules(&chief_rules_file()) {
        Ok(r) => r,
        Err(e) => return fail(Exit(e.to_string())),
    };
    let forge = |p: &str| forge_for(&root, forge_command(&engine, p));
    let notify = CommandNotifier {
        argv: m.chief_notify.clone(),
    };
    let c = Chief {
        rules: &rules,
        forge: &forge,
        notify: &notify,
        to: Source {
            adapter: "owner".into(),
            external_id: "owner".into(),
            link: None,
        },
    };
    let every = m.chief_every.map_or(EVERY_MIN, |(n, _)| n);
    let mut failed = false;
    engine.chief_loop(&c, every, once.then_some(1), &mut |r| match r {
        Ok(pass) => {
            for id in &pass.applied {
                eprintln!("squad: chief: applied {id}");
            }
            for e in &pass.errors {
                eprintln!("squad: chief: {e}");
            }
            failed |= !pass.errors.is_empty();
        }
        Err(e) => {
            eprintln!("squad: chief: {e}");
            failed = true;
        }
    });
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn refused(state: &std::path::Path, e: ConfigError) -> ExitCode {
    match e.file.as_str() {
        "env" => eprintln!("squad: {}", e.msg),
        f => eprintln!("{}:{}: {}", state.join(f).display(), e.line, e.msg),
    }
    ExitCode::from(1)
}

fn config(a: &[String]) -> ExitCode {
    let json = a.get(2).map(String::as_str) == Some("--json");
    if a.len() < 2 || !slug(&a[1], 61) || a.len() > 3 || a.len() == 3 && !json {
        eprintln!("usage: squad config <project> [--json]");
        return ExitCode::from(2);
    }
    let p = &a[1];
    let (load_env, machine) = match (load_env(), machine()) {
        (Ok(l), Ok(m)) => (l, m),
        (Err(code), _) | (_, Err(code)) => return code,
    };
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let state = root.join(STATE_DIR);
    let env = |name: &str| env::var(name).ok();
    let set = engine
        .project(p)
        .and_then(|pr| engine.settings(p, &pr, &machine, load_env, &env, SystemLoad.cpus()));
    match set {
        Ok(set) => print!("{}", render(&set, json, &state.display().to_string())),
        Err(e) => return refused(&state, e),
    }
    ExitCode::SUCCESS
}

fn show_config(a: &[String]) -> ExitCode {
    let card = a.len() == 4 && slug(&a[2], 81);
    if !(a.len() == 3 || card) || !slug(&a[1], 61) || a[a.len() - 1] != "--json" {
        match a.len() {
            4 => eprintln!("usage: squad show <project> <card> --json"),
            _ => eprintln!("usage: squad show <project> --json"),
        }
        return ExitCode::from(2);
    }
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    if card {
        return match engine.review_of(&a[1], &a[2]) {
            Ok(v) => {
                println!("{}", dumps(&v, None));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        };
    }
    let shown = engine.shown(&a[1]).and_then(|v| {
        let applied = engine.applied(&a[1])?.map(|(text, _)| text);
        config::with_sources(v, engine.yaml, applied.as_deref())
    });
    match shown {
        Ok(v) => println!("{}", dumps(&v, None)),
        Err(e) => return refused(&root.join(STATE_DIR), e),
    }
    ExitCode::SUCCESS
}

fn sources(a: &[String]) -> ExitCode {
    if a.len() != 3 || !slug(&a[1], 61) || a[2] != "--json" {
        eprintln!("usage: squad sources <project> --json");
        return ExitCode::from(2);
    }
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    match engine.sources(&a[1], &secret_resolves) {
        Ok(v) => println!("{}", dumps(&v, None)),
        Err(e) => return refused(&root.join(STATE_DIR), e),
    }
    ExitCode::SUCCESS
}

// ponytail: keychain is macOS `security` asked for the item's attributes only (never -w); elsewhere it does not resolve.
fn secret_resolves(reference: &str) -> bool {
    match reference.split_once(':') {
        Some(("env", name)) => env::var_os(name).is_some_and(|v| !v.is_empty()),
        Some(("keychain", name)) => Command::new("security")
            .args(["find-generic-password", "-s", name])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success()),
        _ => false,
    }
}

fn project_cmd(cmd: &str, a: &[String]) -> ExitCode {
    if a.len() != 2 || !slug(&a[1], 61) {
        eprintln!("usage: squad {cmd} <project>");
        return ExitCode::from(2);
    }
    let p = &a[1];
    let (engine, root) = match state_engine() {
        Ok(e) => e,
        Err(code) => return code,
    };
    let state = root.join(STATE_DIR);
    let plan = match cmd {
        "validate" => match engine.spec(p) {
            Ok((Some(_), _)) => {
                println!("{}: valid", state.join(p).join("squad.yaml").display());
                return ExitCode::SUCCESS;
            }
            Ok((None, _)) => {
                println!("{p}: no squad.yaml; every value is its default");
                return ExitCode::SUCCESS;
            }
            Err(e) => return refused(&state, e),
        },
        "apply" => {
            let ops = SystemOps {
                root: root.clone(),
                state: state.clone(),
            };
            engine.apply(p, &ops.actor())
        }
        _ => engine.plan(p),
    };
    match plan {
        Ok(plan) => {
            plan.lines().iter().for_each(|l| println!("{l}"));
            match cmd != "apply" && !plan.changes.is_empty() {
                true => ExitCode::from(2),
                false => ExitCode::SUCCESS,
            }
        }
        Err(e) => refused(&state, e),
    }
}

fn host() -> Result<(Units, PathBuf), ExitCode> {
    let fail = |e: String| {
        eprintln!("{e}");
        ExitCode::from(1)
    };
    let kind = Kind::from_env().map_err(fail)?;
    let home = home().ok_or_else(|| fail("squad: HOME is not set".into()))?;
    let (file, _) = machine_file();
    let host = Units {
        kind,
        base: file
            .parent()
            .map_or_else(|| PathBuf::from("."), PathBuf::from),
        path_env: env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()),
        home,
    };
    Ok((host, file))
}

fn steps(host: &Units) -> Result<(Vec<services::Step>, Vec<services::Unit>), ExitCode> {
    let m = machine()?;
    let had = services::read_record(&host.record_file()).map_err(|e| {
        eprintln!("{e}");
        ExitCode::from(1)
    })?;
    Ok((services::plan(&host.units(&m), &had), had))
}

fn show(steps: &[services::Step]) -> ExitCode {
    if steps.is_empty() {
        println!("no change");
        return ExitCode::SUCCESS;
    }
    steps.iter().for_each(|s| println!("{}", s.line()));
    ExitCode::from(2)
}

fn plan() -> ExitCode {
    match host().and_then(|(h, _)| steps(&h)) {
        Ok((steps, _)) => show(&steps),
        Err(code) => code,
    }
}

fn apply(force: bool) -> ExitCode {
    let (host, _) = match host() {
        Ok(h) => h,
        Err(code) => return code,
    };
    let (steps, had) = match steps(&host) {
        Ok(s) => s,
        Err(code) => return code,
    };
    if steps.is_empty() {
        println!("no change");
        return ExitCode::SUCCESS;
    }
    let mgr = match Ctl::from_env(host.kind, &host.home) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let (done, errors) = services::apply(&steps, &had, force, &mgr, &host.record_file());
    done.iter().for_each(|l| println!("{l}"));
    errors.iter().for_each(|e| eprintln!("{e}"));
    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn setup(a: &[String]) -> ExitCode {
    let answers_path = match a {
        [_] => None,
        [_, flag, f] if flag == "--answers" => Some(f),
        _ => {
            eprintln!("usage: squad setup [--answers <file>]");
            return ExitCode::from(2);
        }
    };
    let (host, file) = match host() {
        Ok(h) => h,
        Err(code) => return code,
    };
    let (fresh, existing) = match fs::read_to_string(&file) {
        Ok(text) => (
            false,
            parse_machine(&text).map_err(|e| e.in_file(file.display().to_string())),
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (true, Ok(Machine::default())),
        Err(e) => (
            false,
            Err(ConfigError {
                file: file.display().to_string(),
                line: 0,
                msg: e.to_string(),
            }),
        ),
    };
    let existing = match existing {
        Ok(m) => m,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    let stdin = io::stdin();
    let mut lock = stdin.lock();
    let mut answers = match answers_path {
        None => Answers::Ask(&mut lock),
        Some(f) => match fs::read_to_string(f)
            .map_err(|e| format!("squad: {f}: {e}"))
            .and_then(|t| answers_file(&t, f))
        {
            Ok(map) => Answers::File(map),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
        },
    };
    let paths = Paths {
        base: &host.base,
        home: &host.home,
    };
    let cwd = env::current_dir().ok();
    let choice = match choose(
        &existing,
        fresh,
        &host_name(),
        cwd.as_deref().and_then(setup_q::here),
        &paths,
        &mut answers,
    ) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    choice.removed.iter().for_each(|r| eprintln!("{r}"));
    let text = render_machine(&choice.machine);
    let old = fs::read_to_string(&file).ok();
    if old.as_deref() == Some(text.as_str()) {
        println!("{} is unchanged", file.display());
    } else {
        let written = fs::create_dir_all(&host.base).and_then(|_| fs::write(&file, &text));
        if let Err(e) = written {
            eprintln!("squad: {}: {e}", file.display());
            return ExitCode::from(1);
        }
        println!("wrote {}", file.display());
    }
    for offer in setup_q::offer_builtin(&choice.machine.projects, &paths) {
        match offer {
            Ok(line) => println!("{line}"),
            Err(e) => eprintln!("{e}"),
        }
    }
    if choice.apply {
        return apply(false);
    }
    match steps(&host) {
        Ok((steps, _)) => {
            let _ = show(&steps); // setup prints the plan; its exit code is plan's, not setup's
            if !steps.is_empty() {
                println!("run `squad apply` to install these units");
            }
            ExitCode::SUCCESS
        }
        Err(code) => code,
    }
}

fn doctor(json: bool) -> ExitCode {
    let (host, file) = match host() {
        Ok(h) => h,
        Err(code) => return code,
    };
    let (machine, mut rows) = doctor::configs(&file, &host);
    rows.extend(doctor::login(&host.base));
    if let Some(m) = machine.filter(|m| !m.schedules.is_empty()) {
        let ctl = match Ctl::from_env(host.kind, &host.home) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(1);
            }
        };
        rows.extend(doctor::jobs(&host, &m, &ctl, wall_now()));
    }
    if json {
        let rows = rows.iter().map(Row::json).collect();
        println!("{}", dumps(&Value::Arr(rows), Some(1)));
    } else {
        rows.iter().for_each(|r| println!("{}", r.line()));
    }
    if rows.iter().all(|r| r.ok) {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn tick_limits() -> Result<(Option<f64>, Machine), ExitCode> {
    Ok((load_env()?, machine()?))
}

fn build_of(exe: &Path) -> Option<(u64, u64, u64, i64, i64)> {
    let m = fs::metadata(exe).ok()?;
    Some((m.dev(), m.ino(), m.size(), m.mtime(), m.mtime_nsec()))
}

fn fail(e: Exit) -> ExitCode {
    eprintln!("{}", e.0);
    ExitCode::from(1)
}

fn board_cmd(cmd: &str, mut a: Vec<String>) -> ExitCode {
    if a.len() < 2 || !slug(&a[1], 61) {
        return fail(Exit(format!("usage: bin/squad {cmd} <project> ...")));
    }
    let Some(root) = state_root() else {
        return fail(Exit(format!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        )));
    };
    let state = root.join(STATE_DIR);
    let engine = Engine {
        store: FileStore::new(&state),
        clock: SystemClock,
        yaml: squad_adapters::yaml::node,
    };
    let ops = SystemOps {
        root: root.clone(),
        state: state.clone(),
    };
    let launch = CommandLaunch {
        root: root.clone(),
        state: state.clone(),
    };
    let forge = AdapterForge {
        root: root.clone(),
        command: forge_command(&engine, &a[1]),
        timeout: FORGE_TIMEOUT,
    };
    let machine = match cmd {
        "run" | "watch" => match machine() {
            Ok(m) => m,
            Err(code) => return code,
        },
        _ => Machine::default(),
    };
    let host = Host {
        load: &SystemLoad,
        forge: &forge,
        launch: &launch,
        load_max: None,
        machine: &machine,
    };
    let p = a[1].clone();
    let io_fail = |e: io::Error| fail(Exit(format!("squad: {p}: {cmd}: {e}")));
    match cmd {
        "run" => match engine.run(&p, &a[2..], &host, &ops) {
            Ok(out) if out.is_empty() => println!("usage: bin/squad run <project> <key>..."),
            Ok(out) => println!("{}", out.join("\n")),
            Err(e) => return io_fail(e),
        },
        "end" => {
            if a.len() < 4 {
                return fail(Exit(
                    "usage: bin/squad end <project> <card> <complete|fail|release|block|cancel> [reason]".into(),
                ));
            }
            let reason = a[4..].join(" ");
            match engine.end(&p, &a[2], &a[3], reason.trim(), &host, &ops) {
                Ok(r) => println!("{}", dumps(&r, None)),
                Err(e) => return fail(e),
            }
        }
        "reopen" => {
            if a.len() < 5 || a[3] != "--reason" {
                eprintln!("usage: squad reopen <project> <key> --reason <why>");
                return ExitCode::from(2);
            }
            let reason = a[4..].join(" ");
            if reason.trim().is_empty() {
                eprintln!("usage: squad reopen <project> <key> --reason <why>");
                return ExitCode::from(2);
            }
            match engine.reopen(&p, &a[2], reason.trim(), &ops) {
                Ok(r) => println!("{}", dumps(&r, None)),
                Err(e) => return fail(e),
            }
        }
        "tell" => {
            let rid = match a.iter().position(|x| x == "--request-id") {
                None => None,
                Some(i) if i + 1 == a.len() => {
                    return fail(Exit("squad: --request-id needs a value".into()))
                }
                Some(i) => {
                    a.remove(i);
                    Some(a.remove(i))
                }
            };
            let said = a[2..].join(" ");
            let squad_md = engine.text_of(&format!("{p}/SQUAD.md"));
            let free = engine.exists(&format!("{p}/SQUAD.md"))
                && squad_core::status::lead_repos(&squad_md).is_empty();
            let lead = Lead::at(root.clone());
            let r = engine.once("tell", rid.as_deref(), &a[1..], || {
                if free {
                    lead.free_tell(&p, &said)
                } else {
                    engine.tell(&p, &said, &ops)
                }
            });
            match r {
                Ok(mut r) => {
                    let mut on = r.get("listening").is_some_and(Value::truthy);
                    if !on && !free {
                        let woke = lead.rouse(&p);
                        if woke.contains("continues its conversation") || woke.contains("is awake")
                        {
                            on = true;
                            r.set("listening", Value::Bool(true));
                            r.set(
                                "message",
                                Value::str("the lead was asleep; woken, it reads the task now"),
                            );
                        }
                    }
                    println!("{}", dumps(&r, None));
                    return ExitCode::from(if on { 0 } else { 3 });
                }
                Err(e) => return fail(e),
            }
        }
        "post" | "read" | "react" | "resolve" | "settle" => {
            return match engine.board_call(cmd, a, &ops) {
                Ok(r) => {
                    println!("{}", dumps(&r, None));
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "inbox" if a.len() > 3 && a[2..].iter().any(|x| x == "--json") => {
            eprintln!("usage: squad inbox <project> [--json]");
            return ExitCode::from(2);
        }
        "inbox" if a.len() == 3 && a[2] == "--json" => match history::tells(&engine, &p) {
            Ok(v) => println!("{}", dumps(&v, None)),
            Err(e) => return io_fail(e),
        },
        "inbox" => match engine.inbox(&p) {
            Ok(t) => println!("{t}"),
            Err(e) => return io_fail(e),
        },
        _ if engine.config(&p).is_err() => {
            return refused(&state, engine.config(&p).unwrap_err());
        }
        _ => {
            let looping = a.iter().any(|x| x == "--loop");
            // A tied loop (SQUAD_WATCH_UNTIL_PID, or SQUAD_WATCH_TIED: the process that started it) ends with it.
            let owner = env::var("SQUAD_WATCH_UNTIL_PID")
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok())
                .or_else(|| {
                    env::var_os("SQUAD_WATCH_TIED")
                        .map(|_| i64::from(std::os::unix::process::parent_id()))
                })
                .filter(|_| looping);
            let orphaned = || owner.is_some_and(|pid| !squad_adapters::pid_alive(pid));
            let exe = env::current_exe().ok();
            let mut built = exe.as_deref().and_then(build_of);
            let rebuilt = |built| {
                let now = exe.as_deref().and_then(build_of);
                now.is_some() && now != built
            };
            loop {
                squad_adapters::reap_children();
                let first = engine.config_or_default(&p).pass_command;
                let timeout = env::var("SQUAD_PASS_TIMEOUT_SEC")
                    .ok()
                    .and_then(|s| s.trim().parse::<f64>().ok())
                    .filter(|n| *n > 0.0)
                    .and_then(|n| std::time::Duration::try_from_secs_f64(n).ok())
                    .unwrap_or(squad_adapters::PASS_TIMEOUT);
                if let Some(l) = squad_adapters::pass_command(&first, &root, &p, timeout) {
                    println!("{l}");
                }
                let lead = board::lead_with_asleep(&engine, &p, &root);
                let lines = match looping.then(tick_limits) {
                    Some(Ok((load_max, machine))) => {
                        let host = Host {
                            load_max,
                            machine: &machine,
                            ..host
                        };
                        engine.watch_pass(&p, &host, &ops, lead)
                    }
                    Some(Err(_)) => {
                        println!("squad tick {p}: exit 1");
                        engine.watch(&p, &host, &ops, lead)
                    }
                    None => engine.watch(&p, &host, &ops, lead),
                };
                match lines {
                    Ok(lines) => lines.iter().for_each(|l| println!("{l}")),
                    Err(e) => return io_fail(e),
                }
                squad_adapters::gaps::pass(&root, &p)
                    .iter()
                    .for_each(|l| println!("{l}"));
                if chief_ask::heartbeat(&engine, &root, &machine.chief_talk) {
                    println!("squad chief: heartbeat started");
                }
                let more = looping && engine.watch_more(&p).unwrap_or(false);
                if !more || orphaned() {
                    break;
                }
                let every = engine.config_or_default(&p).limits.pass_seconds;
                let until = (wall_now() + every).min(engine.next_schedule(&p));
                while wall_now() < until && !rebuilt(built) && !orphaned() {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                }
                if orphaned() {
                    break;
                }
                if let Some(exe) = exe.as_deref().filter(|_| rebuilt(built)) {
                    let mut seen = build_of(exe);
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(1));
                        let now = build_of(exe);
                        if now == seen {
                            break;
                        }
                        seen = now;
                    }
                    let _ = io::stdout().flush();
                    let e = Command::new(exe).args(env::args_os().skip(1)).exec();
                    eprintln!(
                        "squad: {p}: watch: the new build at {} did not start: {e}",
                        exe.display()
                    );
                    built = build_of(exe);
                }
            }
        }
    }
    ExitCode::SUCCESS
}

use squad_adapters::{
    lease_hook_output, load_machine, machine_file, AdapterForge, CommandLaunch, FileStore,
    SystemClock, SystemLoad, FORGE_TIMEOUT, STATE_DIR,
};
use squad_core::config::Machine;
use squad_core::json::{dumps, Value};
use squad_core::queue::{Host, Load, TICK_SEC};
use squad_core::status::status_text;
use squad_core::{slug, Engine, LEASE_SEC};
use std::env;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let a: Vec<String> = env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("lease") => lease(&a),
        Some("tick") => tick(&a),
        Some("status") => status(&a),
        Some("config") => config(&a),
        _ => {
            eprintln!(
                "usage: squad lease <project> <key> | squad tick <project> [--loop] | squad status <project> [--json] | squad config <project> [--json]"
            );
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
    };
    let mut payload = String::new();
    if !io::stdin().is_terminal() && io::stdin().read_to_string(&mut payload).is_err() {
        payload.clear();
    }
    let secs = match env::var("SQUAD_LEASE_SEC") {
        Ok(s) => match s.trim().parse::<f64>() {
            Ok(n) => n,
            Err(_) => {
                eprintln!("squad: SQUAD_LEASE_SEC is {s:?}, not a number");
                return ExitCode::from(1);
            }
        },
        Err(_) => LEASE_SEC,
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

fn state_root() -> Option<PathBuf> {
    if let Some(r) = env::var_os("SQUAD_ROOT").filter(|r| !r.is_empty()) {
        return Some(PathBuf::from(r));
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
    let load_max = match load_env() {
        Ok(n) => n,
        Err(code) => return code,
    };
    let machine = match machine() {
        Ok(m) => m,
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
    };
    let launch = CommandLaunch {
        root: root.clone(),
        state,
    };
    let forge = AdapterForge {
        root,
        command: env::var("SQUAD_FORGE_COMMAND").ok(),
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
    let json = a.get(2).map(String::as_str) == Some("--json");
    if a.len() < 2 || !slug(&a[1], 61) || a.len() > 3 || a.len() == 3 && !json {
        eprintln!("usage: squad status <project> [--json]");
        return ExitCode::from(2);
    }
    let Some(root) = state_root() else {
        eprintln!(
            "squad: no {STATE_DIR} above this binary or the current directory; set SQUAD_ROOT"
        );
        return ExitCode::from(1);
    };
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
    };
    let forge = AdapterForge {
        root,
        command: None,
        timeout: FORGE_TIMEOUT,
    };
    let p = &a[1];
    match engine.status(p, &forge) {
        Ok(v) if json => println!("{}", dumps(&v, Some(2))),
        Ok(v) => print!("{}", status_text(&v)),
        Err(e) => {
            eprintln!("squad: {p}: status: {e}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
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
    };
    let project = match engine.project(p) {
        Ok(pr) => pr,
        Err(e) => {
            let file = state.join(p).join("squad.yaml");
            eprintln!("{}:{}: {}", file.display(), e.line, e.msg);
            return ExitCode::from(1);
        }
    };
    let set = engine.settings(p, &project, &machine, load_env, SystemLoad.cpus());
    let at = |source: &str, at: &str| match source {
        "project" | "state" => state.join(at).display().to_string(),
        _ => at.to_string(),
    };
    if json {
        let rows = set.iter().map(|s| {
            let row = vec![
                ("value".to_string(), s.value.clone()),
                ("source".to_string(), Value::str(s.source)),
                ("at".to_string(), Value::str(&at(s.source, &s.at))),
            ];
            (s.key.clone(), Value::Obj(row))
        });
        println!("{}", dumps(&Value::Obj(rows.collect()), Some(1)));
        return ExitCode::SUCCESS;
    }
    for s in &set {
        let value = match &s.value {
            Value::Str(t) if !t.is_empty() => t.clone(),
            v => dumps(v, None),
        };
        let at = at(s.source, &s.at);
        let from = if at.is_empty() {
            s.source.to_string()
        } else {
            format!("{} {at}", s.source)
        };
        println!("{}: {value} ({from})", s.key);
    }
    ExitCode::SUCCESS
}

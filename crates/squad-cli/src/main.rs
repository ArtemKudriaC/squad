use squad_adapters::{lease_hook_output, FileStore, SystemClock, STATE_DIR};
use squad_core::{slug, Engine, LEASE_SEC};
use std::env;
use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let a: Vec<String> = env::args().skip(1).collect();
    match a.first().map(String::as_str) {
        Some("lease") => lease(&a),
        _ => {
            eprintln!("usage: squad lease <project> <key>");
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

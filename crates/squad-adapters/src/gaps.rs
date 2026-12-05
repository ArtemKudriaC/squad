use crate::board::mtime;
use crate::desk::SystemDesk;
use crate::lead::Lead;
use crate::{AdapterForge, FORGE_TIMEOUT, STATE_DIR};
use squad_core::json::{parse, Value};
use squad_core::Clock;
use std::fs;
use std::path::Path;

pub fn pass(root: &Path, p: &str) -> Vec<String> {
    let lead = Lead::at(root.to_path_buf());
    let desk = SystemDesk {
        ops: crate::ops::SystemOps {
            root: lead.ops.root.clone(),
            state: lead.ops.state.clone(),
        },
        forge: AdapterForge {
            root: root.to_path_buf(),
            command: std::env::var("SQUAD_FORGE_COMMAND").ok(),
            timeout: FORGE_TIMEOUT,
        },
    };
    let mut out = lead
        .engine
        .card_reworks(p, &desk, &lead.ops)
        .unwrap_or_else(|e| vec![format!("squad: {p}: gaps: {e}")]);
    let now = lead.engine.clock.now();
    match lead.engine.schedules_due(p, now, &lead.ops) {
        Ok(sent) => out.extend(sent),
        Err(e) => out.push(format!("squad: {p}: gaps: {e}")),
    }
    let d = root.join(STATE_DIR).join(p);
    if something_new_while_the_lead_slept(&d) {
        out.push(lead.rouse(p));
    }
    out.retain(|s| !s.is_empty());
    out
}

fn something_new_while_the_lead_slept(d: &Path) -> bool {
    let flag = d.join("lead.asleep");
    if !flag.is_file() {
        return false;
    }
    let slept = mtime(&flag);
    let files = |sub: &str| -> Vec<std::path::PathBuf> {
        fs::read_dir(d.join(sub))
            .map(|r| r.flatten().map(|f| f.path()).collect())
            .unwrap_or_default()
    };
    let finished = files("workers").into_iter().any(|f| {
        let status = fs::read_to_string(&f)
            .ok()
            .and_then(|s| parse(&s).ok())
            .and_then(|w| w.get("status").and_then(Value::as_str).map(String::from));
        f.extension().is_some_and(|x| x == "json")
            && mtime(&f) > slept
            && status.is_some_and(|s| s != "running" && s != "queued")
    });
    let told = files("inbox").into_iter().any(|f| {
        f.extension().is_some_and(|x| x == "md")
            && !f
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            && mtime(&f) > slept
    });
    finished || told
}

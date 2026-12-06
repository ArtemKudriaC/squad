use crate::json::{dumps, parse, py_float, py_repr, py_str, Value};
use crate::Store;
use std::fmt;
use std::io;

pub const FINAL: [&str; 2] = ["done", "cancelled"];
pub const FAILED: [&str; 3] = ["failed", "stalled", "interrupted"];
const RETRY: [&str; 4] = ["queued", "running", "needs_owner", "cancelled"];

pub fn moves(from: Option<&str>) -> Vec<&'static str> {
    match from {
        None => vec!["queued", "running", "cancelled"],
        Some("queued") => vec!["queued", "running", "needs_owner", "stopped", "cancelled"],
        Some("running") => vec![
            "stopping",
            "waits_owner",
            "done",
            "failed",
            "stalled",
            "interrupted",
            "stopped",
            "cancelled",
            "queued",
            "unmet",
            "verified",
        ],
        Some("stopping") => vec![
            "interrupted",
            "stalled",
            "stopped",
            "failed",
            "cancelled",
            "unmet",
            "verified",
        ],
        Some("interrupted") => [&RETRY[..], &["failed"]].concat(),
        Some("failed" | "stalled" | "unmet" | "verified") => RETRY.to_vec(),
        Some("waits_owner") => vec!["done", "stopped", "running", "queued", "cancelled"],
        Some("stopped") => vec!["queued", "running", "cancelled"],
        Some("needs_owner") => vec!["running", "queued", "cancelled"],
        Some(_) => vec![],
    }
}

pub enum Want {
    Is(Value),
    AnyOf(Vec<Value>),
}

#[derive(Debug)]
pub enum FenceError {
    Refused(String),
    Io(io::Error),
}

impl fmt::Display for FenceError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            FenceError::Refused(why) => f.write_str(why),
            FenceError::Io(e) => e.fmt(f),
        }
    }
}

impl From<io::Error> for FenceError {
    fn from(e: io::Error) -> Self {
        FenceError::Io(e)
    }
}

pub fn read<S: Store>(store: &S, path: &str) -> Value {
    let text = store
        .read(path)
        .ok()
        .and_then(|b| String::from_utf8(b).ok());
    match text.map(|t| parse(&t)) {
        Some(Ok(v @ Value::Obj(_))) => v,
        _ => Value::Obj(Vec::new()),
    }
}

fn compare(cur: &Value, expect: &[(&str, Want)]) -> Result<(), FenceError> {
    for (k, want) in expect {
        let have = cur.get(k).unwrap_or(&Value::Null);
        let (choices, shown): (&[Value], String) = match want {
            Want::Is(Value::Arr(a)) => (a, py_repr(&Value::Arr(a.clone()))),
            Want::Is(v) => (std::slice::from_ref(v), py_repr(v)),
            Want::AnyOf(a) => (a, tuple_repr(a)),
        };
        if !choices.iter().any(|c| have.py_eq(c)) {
            return Err(FenceError::Refused(format!(
                "the record's {k} is {}, not {shown}: squad moved on from this attempt",
                py_repr(have)
            )));
        }
    }
    Ok(())
}

fn tuple_repr(a: &[Value]) -> String {
    let items: Vec<String> = a.iter().map(py_repr).collect();
    if items.len() == 1 {
        format!("({},)", items[0])
    } else {
        format!("({})", items.join(", "))
    }
}

pub fn put<S: Store>(
    store: &S,
    path: &str,
    mut data: Value,
    expect: &[(&str, Want)],
) -> Result<Value, FenceError> {
    let _lock = store.lock(path)?;
    let cur = read(store, path);
    compare(&cur, expect)?;
    let null = Value::Null;
    let frm = cur.get("status").unwrap_or(&null);
    let to = data.get("status").unwrap_or(&null).clone();
    if !to.py_eq(frm) {
        let allowed = match frm {
            Value::Null => moves(None),
            Value::Str(s) => moves(Some(s)),
            _ => vec![],
        };
        if !to.as_str().is_some_and(|t| allowed.contains(&t)) {
            let name = if frm.truthy() {
                py_str(frm)
            } else {
                "no record".into()
            };
            let fin = match frm.as_str() {
                Some(s) if FINAL.contains(&s) => format!(" ({s} is final)"),
                _ => String::new(),
            };
            return Err(FenceError::Refused(format!(
                "{name} -> {} is not an allowed move{fin}",
                py_str(&to)
            )));
        }
        let before = cur.get("failures").filter(|v| v.truthy()).cloned();
        let failures = match to.as_str() {
            Some(t) if FAILED.contains(&t) => plus_one(before.as_ref()),
            Some("waits_owner" | "done") => Value::int(0),
            _ => match data.get("failures") {
                Some(v) => v.clone(),
                None => before.unwrap_or(Value::int(0)),
            },
        };
        data.set("failures", failures);
    }
    store.write(path, dumps(&data, Some(1)).as_bytes())?;
    Ok(data)
}

pub fn reopen<S: Store>(store: &S, path: &str, mut data: Value) -> Result<Value, FenceError> {
    let _lock = store.lock(path)?;
    let cur = read(store, path);
    let status = cur.get("status").and_then(Value::as_str);
    if status != Some("done") {
        let name = status.unwrap_or("no record");
        return Err(FenceError::Refused(format!(
            "cannot reopen: status is {name}, expected done"
        )));
    }
    data.set("status", Value::str("queued"));
    let reopens = plus_one(cur.get("reopens").filter(|v| v.truthy()));
    data.set("reopens", reopens);
    if data.get("failures").is_none() {
        let failures = cur
            .get("failures")
            .filter(|v| v.truthy())
            .cloned()
            .unwrap_or_else(|| Value::int(0));
        data.set("failures", failures);
    }
    store.write(path, dumps(&data, Some(1)).as_bytes())?;
    Ok(data)
}

fn plus_one(v: Option<&Value>) -> Value {
    match v {
        None => Value::int(1),
        Some(Value::Bool(_)) => Value::int(2),
        Some(Value::Num(t)) => match t.parse::<i128>() {
            Ok(n) => Value::Num((n + 1).to_string()),
            Err(_) => Value::Num(py_float(v.and_then(Value::as_f64).unwrap_or(0.0) + 1.0)),
        },
        // ponytail: a non-number count restarts at 1 instead of failing.
        Some(_) => Value::int(1),
    }
}

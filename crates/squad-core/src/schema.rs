use crate::epoch;
use crate::json::Value;

pub const NAMES: [&str; 4] = ["verdict", "shipped", "lease", "adapter"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Overall {
    Met,
    MetWithUnverified,
    Unmet,
}

impl Overall {
    // ponytail: the all-met names stay readable for one release; after it only the v1 names pass.
    pub fn parse(s: &str) -> Option<Overall> {
        match s {
            "met" | "all-met" => Some(Overall::Met),
            "met-with-unverified" | "all-met-with-unverified" => Some(Overall::MetWithUnverified),
            "unmet" => Some(Overall::Unmet),
            _ => None,
        }
    }
}

pub fn overall_lets_it_ship(overall: &str) -> bool {
    matches!(
        Overall::parse(overall),
        Some(Overall::Met | Overall::MetWithUnverified)
    )
}

pub fn check(name: &str, v: &Value) -> Result<(), String> {
    match name {
        "verdict" => verdict(v).map(|_| ()),
        "shipped" => shipped_mr_url(v).map(|_| ()),
        "lease" => lease(v),
        "adapter" => adapter_request(v),
        _ => Err(format!("no schema {name}")),
    }
}

pub fn verdict(v: &Value) -> Result<Overall, String> {
    tag(v, "squad.verdict/v1")?;
    filled(v, "task_id")?;
    let o = filled(v, "overall")?;
    let overall = Overall::parse(o)
        .ok_or_else(|| format!("overall is {o}, not met, met-with-unverified or unmet"))?;
    let Some(Value::Arr(criteria)) = v.get("criteria") else {
        return Err("criteria must be a list".into());
    };
    for c in criteria {
        let name = filled(c, "name").map_err(|e| format!("a criterion: {e}"))?;
        match c.get("status").and_then(Value::as_str) {
            Some("MET" | "UNMET" | "not-verified") => {}
            _ => {
                return Err(format!(
                    "criterion {name}: status is not MET, UNMET or not-verified"
                ))
            }
        }
        optional_text(c, "why").map_err(|e| format!("criterion {name}: {e}"))?;
    }
    match v.get("not_verified") {
        None => Ok(overall),
        Some(Value::Arr(items)) if items.iter().all(|i| i.as_str().is_some()) => Ok(overall),
        Some(_) => Err("not_verified must be a list of texts".into()),
    }
}

pub fn shipped_mr_url(v: &Value) -> Result<String, String> {
    tag(v, "squad.shipped/v1")?;
    for k in ["task_id", "branch", "commit"] {
        filled(v, k)?;
    }
    time(v, "ts")?;
    filled(v, "mr_url").map(String::from)
}

pub fn lease(v: &Value) -> Result<(), String> {
    obj(v)?;
    time(v, "until")?;
    time(v, "at")?;
    match v.get("by").map(Value::as_str) {
        None | Some(Some("heartbeat")) => {}
        Some(_) => return Err("by must be heartbeat".into()),
    }
    match v.get("step") {
        None => Ok(()),
        Some(_) => time(v, "step"),
    }
}

pub fn adapter_request(v: &Value) -> Result<(), String> {
    match v.get("contract").and_then(Value::as_str) {
        Some("squad.adapter/v1") => {}
        _ => return Err("contract must be squad.adapter/v1".into()),
    }
    match v.get("role").and_then(Value::as_str) {
        Some("AgentRunner" | "Executor" | "Forge") => {}
        _ => return Err("role must be AgentRunner, Executor or Forge".into()),
    }
    filled(v, "op").map(|_| ())
}

fn obj(v: &Value) -> Result<(), String> {
    match v {
        Value::Obj(_) => Ok(()),
        _ => Err("the document must be a JSON object".into()),
    }
}

fn tag(v: &Value, want: &str) -> Result<(), String> {
    obj(v)?;
    match v.get("schema").map(Value::as_str) {
        None => Ok(()),
        Some(Some(s)) if s == want => Ok(()),
        Some(_) => Err(format!("schema must be {want}")),
    }
}

fn filled<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    match v.get(k).and_then(Value::as_str) {
        Some(s) if !s.is_empty() => Ok(s),
        _ => Err(format!("{k} must be a text that is not empty")),
    }
}

fn optional_text(v: &Value, k: &str) -> Result<(), String> {
    match v.get(k) {
        None | Some(Value::Str(_)) => Ok(()),
        Some(_) => Err(format!("{k} must be a text")),
    }
}

fn time(v: &Value, k: &str) -> Result<(), String> {
    match v.get(k).and_then(Value::as_str).and_then(epoch) {
        Some(_) => Ok(()),
        None => Err(format!("{k} must be a UTC time YYYY-MM-DDTHH:MM:SSZ")),
    }
}

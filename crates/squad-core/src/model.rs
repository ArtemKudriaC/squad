use crate::config::Config;
use crate::json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkKind {
    Card,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    pub adapter: String,
    pub external_id: String,
    pub link: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkItem {
    pub id: String,
    pub kind: WorkKind,
    pub source: Source,
    pub dedupe_key: Option<String>,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    fields: Vec<(String, Value)>,
}

impl Worker {
    pub fn from_json(v: &Value) -> Option<Worker> {
        let Value::Obj(fields) = v else { return None };
        v.get("key")?.as_str()?;
        Some(Worker {
            fields: fields.clone(),
        })
    }

    pub fn to_json(&self) -> Value {
        Value::Obj(self.fields.clone())
    }

    fn text(&self, k: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|(f, _)| f == k)
            .and_then(|(_, v)| v.as_str())
    }

    pub fn key(&self) -> &str {
        self.text("key").unwrap_or_default()
    }

    pub fn status(&self) -> Option<&str> {
        self.text("status")
    }

    pub fn session(&self) -> Option<&str> {
        self.text("session")
    }

    pub fn task_id(&self) -> Option<&str> {
        self.text("task_id")
    }

    pub fn set(&mut self, k: &str, v: Value) {
        match self.fields.iter_mut().find(|(f, _)| f == k) {
            Some(slot) => slot.1 = v,
            None => self.fields.push((k.to_string(), v)),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lease {
    pub project: String,
    pub key: String,
    pub holder: String,
    pub until: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub ts: String,
    pub project: String,
    pub work_item_id: Option<String>,
    pub run_id: Option<String>,
    pub attempt: Option<u32>,
    pub actor: String,
    pub adapter: Option<String>,
    pub kind: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub reason: Option<String>,
    pub data: Vec<(String, Value)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecretRef(pub String);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Limits {
    pub workers_max: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Budget {
    pub run_tokens_weighted: Option<u64>,
    pub run_wall_min: Option<u64>,
    pub day_tokens_weighted: Option<u64>,
    pub hard_tokens_weighted: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectState {
    Active,
    Archived,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub name: String,
    pub limits: Limits,
    pub budget: Budget,
    pub secrets: Vec<(String, SecretRef)>,
    pub merge: Vec<(String, String)>,
    pub state: ProjectState,
}

impl Project {
    pub fn from_config(name: &str, c: &Config) -> Project {
        Project {
            name: name.to_string(),
            limits: Limits {
                workers_max: c.workers_max,
            },
            budget: Budget::default(),
            secrets: c
                .secrets
                .iter()
                .map(|(k, r)| (k.clone(), SecretRef(r.clone())))
                .collect(),
            merge: c.merge.clone(),
            state: ProjectState::Active,
        }
    }

    pub fn owner_merges_only(&self) -> bool {
        self.merge.iter().all(|(_, m)| m == "owner")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touch {
    pub project: String,
    pub repo: String,
    pub key: String,
    pub globs: Vec<String>,
    pub status: String,
}

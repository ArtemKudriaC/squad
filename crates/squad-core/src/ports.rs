pub use crate::engine::Clock;
use crate::json::Value;
use crate::model::{Event, SecretRef, Source, WorkItem};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    Stale {
        key: String,
        expect: Option<u64>,
        have: Option<u64>,
    },
    Busy(String),
    Io(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Versioned {
    pub version: u64,
    pub bytes: Vec<u8>,
}

pub trait Store {
    type Guard;
    fn get(&self, key: &str) -> Result<Option<Versioned>, StoreError>;
    fn put_if(&self, key: &str, expect: Option<u64>, bytes: &[u8]) -> Result<u64, StoreError>;
    fn append_event(&self, event: &Event) -> Result<u64, StoreError>;
    fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError>;
    fn lock(&self, project: &str) -> Result<Self::Guard, StoreError>;
}

pub trait Trigger {
    fn name(&self) -> &str;
    fn poll(&mut self) -> Vec<WorkItem>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretUse {
    Run,
    Forge,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Secret {
    pub reference: SecretRef,
    pub env: String,
    pub value: String,
    pub use_: SecretUse,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub egress: Vec<String>,
    pub secrets: Vec<SecretRef>,
}

impl Capabilities {
    pub fn allows(&self, host: &str) -> bool {
        self.egress.iter().any(|h| h == host)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workspace {
    pub id: String,
    pub env: Vec<(String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExecError {
    Refused(String),
    Io(String),
}

pub trait Executor {
    fn capabilities(&self) -> Capabilities;
    fn open(&mut self, item: &WorkItem, secrets: &[Secret]) -> Result<Workspace, ExecError>;
    fn close(&mut self, ws: &Workspace) -> Result<(), ExecError>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AgentSpec {
    pub work_item_id: String,
    pub prompt: String,
    pub model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub tokens_in: u64,
    pub tokens_out: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentEvent {
    Started { session: String },
    Progress { transcript_bytes: u64 },
    Cost(Usage),
    Text(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentExit {
    pub session: String,
    pub exit: i32,
}

pub trait WorkerLiveness {
    fn lease_note(&self, card: &str, words: &str) -> String;
    fn transcript_since(&self, session: &str, since: f64) -> bool;
    fn transcript_bytes(&self, session: &str) -> u64;
}

pub trait AgentRunner {
    fn run(
        &mut self,
        spec: &AgentSpec,
        ws: &Workspace,
        resume: Option<&str>,
        events: &mut dyn FnMut(AgentEvent),
    ) -> Result<AgentExit, String>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyRequest {
    pub task_id: String,
    pub commands: Vec<(String, Vec<String>)>,
    pub env: Vec<(String, String)>,
}

pub trait Verifier {
    fn verify(&mut self, req: &VerifyRequest) -> Result<Value, String>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeRequestSpec {
    pub repo: String,
    pub branch: String,
    pub target: String,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRequest {
    pub url: String,
    pub number: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MrState {
    Open,
    Merged,
    Closed,
}

pub trait Forge {
    fn open_merge_request(&self, spec: &MergeRequestSpec) -> Result<MergeRequest, String>;
    fn state(&self, repo: &str, url: &str) -> Result<MrState, String>;
    /// The merge request's description and comments, read only; never a write to the forge.
    fn review(&self, repo: &str, url: &str) -> Result<Review, String>;
}

/// One comment on a merge request. `path` and `line` are empty and 0 for a comment on the whole request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewComment {
    pub id: String,
    pub author: String,
    pub body: String,
    pub path: String,
    pub line: u64,
    pub at: String,
    pub resolved: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    pub description: String,
    pub comments: Vec<ReviewComment>,
    /// Markdown and HTML image links of the description and the comments, in order, once each.
    pub images: Vec<String>,
}

impl Review {
    pub fn new(description: String, comments: Vec<ReviewComment>) -> Review {
        let mut images = Vec::new();
        for text in std::iter::once(&description).chain(comments.iter().map(|c| &c.body)) {
            for url in image_links(text) {
                if !images.contains(&url) {
                    images.push(url);
                }
            }
        }
        Review {
            description,
            comments,
            images,
        }
    }

    pub fn to_value(&self) -> Value {
        let s = |k: &str, v: &str| (k.to_string(), Value::str(v));
        let comment = |c: &ReviewComment| {
            Value::Obj(vec![
                s("id", &c.id),
                s("author", &c.author),
                s("body", &c.body),
                s("path", &c.path),
                ("line".into(), Value::int(c.line as i64)),
                s("at", &c.at),
                ("resolved".into(), Value::Bool(c.resolved)),
            ])
        };
        Value::Obj(vec![
            s("description", &self.description),
            (
                "comments".into(),
                Value::Arr(self.comments.iter().map(comment).collect()),
            ),
            (
                "images".into(),
                Value::Arr(self.images.iter().map(|u| Value::str(u)).collect()),
            ),
        ])
    }

    /// Reads what `to_value` wrote, and what an adapter answers; a field left out is empty.
    pub fn from_value(v: &Value) -> Review {
        let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let comments = match v.get("comments") {
            Some(Value::Arr(a)) => a
                .iter()
                .map(|c| ReviewComment {
                    id: text(c, "id"),
                    author: text(c, "author"),
                    body: text(c, "body"),
                    path: text(c, "path"),
                    line: c.get("line").and_then(Value::as_f64).unwrap_or(0.0) as u64,
                    at: text(c, "at"),
                    resolved: matches!(c.get("resolved"), Some(Value::Bool(true))),
                })
                .collect(),
            _ => Vec::new(),
        };
        Review::new(text(v, "description"), comments)
    }
}

/// `https://` image links in a Markdown or HTML text: `![alt](url)` and `<img src="url">`.
pub fn image_links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("![") {
        rest = &rest[at + 2..];
        let Some(open) = rest.find("](") else { break };
        let tail = &rest[open + 2..];
        let end = tail.find(')').unwrap_or(tail.len());
        let url = tail[..end].split_whitespace().next().unwrap_or("");
        out.push(url.trim_matches(['<', '>']).to_string());
        rest = &tail[end..];
    }
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<img") {
        let tag_start = from + at;
        let tag_end = lower[tag_start..]
            .find('>')
            .map_or(lower.len(), |e| tag_start + e);
        let tag = &text[tag_start..tag_end];
        if let Some(s) = lower[tag_start..tag_end].find("src=") {
            let v = &tag[s + 4..];
            let quote = v.chars().next().filter(|c| *c == '"' || *c == '\'');
            let url = match quote {
                Some(q) => v[1..].split(q).next().unwrap_or(""),
                None => v
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .unwrap_or(""),
            };
            out.push(url.to_string());
        }
        from = tag_end;
    }
    // only an https link is fetched: no file:, http:, relative or data: address
    out.retain(|u| u.starts_with("https://") && u.len() > "https://".len());
    out
}

pub trait Notifier {
    fn reply(&self, to: &Source, text: &str) -> Result<(), String>;
}

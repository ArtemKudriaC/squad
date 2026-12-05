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
}

pub trait Notifier {
    fn reply(&self, to: &Source, text: &str) -> Result<(), String>;
}

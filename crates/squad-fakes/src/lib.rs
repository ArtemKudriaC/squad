use squad_core::json::Value;
use squad_core::model::{Event, Source, WorkItem};
use squad_core::ports::{
    AgentEvent, AgentExit, AgentRunner, Capabilities, Clock, ExecError, Executor, Forge,
    MergeRequest, MergeRequestSpec, MrState, Notifier, Review, Secret, SecretUse, Store,
    StoreError, Trigger, Verifier, VerifyRequest, Versioned, Workspace,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::rc::Rc;

#[derive(Default)]
pub struct MemFiles {
    pub files: RefCell<BTreeMap<String, Vec<u8>>>,
    seen: RefCell<Vec<String>>,
}

impl MemFiles {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
        self.files
            .borrow_mut()
            .insert(path.to_string(), bytes.as_ref().to_vec());
    }

    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.files.borrow().get(path).cloned()
    }

    pub fn text(&self, path: &str) -> String {
        String::from_utf8_lossy(&self.get(path).unwrap_or_default()).into_owned()
    }

    pub fn opened(&self) -> Vec<String> {
        self.seen.borrow().clone()
    }

    pub fn forget(&self) {
        self.seen.borrow_mut().clear();
    }

    fn saw(&self, path: &str) {
        self.seen.borrow_mut().push(path.to_string());
    }
}

impl squad_core::Store for MemFiles {
    type Lock = ();

    fn lock(&self, path: &str) -> io::Result<()> {
        self.saw(path);
        Ok(())
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.saw(path);
        self.get(path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_string()))
    }

    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.saw(path);
        self.put(path, bytes);
        Ok(())
    }

    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        self.saw(path);
        Ok(self.files.borrow_mut().remove(path))
    }

    fn is_dir(&self, path: &str) -> bool {
        self.saw(path);
        let dir = format!("{}/", path.trim_end_matches('/'));
        self.files.borrow().keys().any(|k| k.starts_with(&dir))
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        self.saw(dir);
        let dir = format!("{}/", dir.trim_end_matches('/'));
        let mut names: Vec<String> = self
            .files
            .borrow()
            .keys()
            .filter_map(|k| k.strip_prefix(&dir))
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_string())
            .collect();
        names.dedup();
        Ok(names)
    }
}

pub struct FixedClock(pub f64);

impl squad_core::Clock for FixedClock {
    fn now(&self) -> f64 {
        self.0
    }
}

pub struct FakeClock {
    wall: Cell<f64>,
    mono: Cell<f64>,
}

impl FakeClock {
    pub fn at(wall: f64, mono: f64) -> FakeClock {
        FakeClock {
            wall: Cell::new(wall),
            mono: Cell::new(mono),
        }
    }

    pub fn set_wall(&self, t: f64) {
        self.wall.set(t);
    }

    pub fn advance(&self, secs: f64) {
        self.wall.set(self.wall.get() + secs);
        self.mono.set(self.mono.get() + secs);
    }
}

impl Clock for FakeClock {
    fn now(&self) -> f64 {
        self.wall.get()
    }

    fn mono(&self) -> Option<f64> {
        Some(self.mono.get())
    }

    fn sleep(&self, secs: f64) {
        self.advance(secs.max(0.0));
    }
}

#[derive(Default)]
pub struct MemStore {
    values: RefCell<BTreeMap<String, Versioned>>,
    pub events: RefCell<Vec<Event>>,
    locks: Rc<RefCell<HashSet<String>>>,
}

pub struct MemGuard {
    locks: Rc<RefCell<HashSet<String>>>,
    project: String,
}

impl Drop for MemGuard {
    fn drop(&mut self) {
        self.locks.borrow_mut().remove(&self.project);
    }
}

impl Store for MemStore {
    type Guard = MemGuard;

    fn get(&self, key: &str) -> Result<Option<Versioned>, StoreError> {
        Ok(self.values.borrow().get(key).cloned())
    }

    fn put_if(&self, key: &str, expect: Option<u64>, bytes: &[u8]) -> Result<u64, StoreError> {
        let mut values = self.values.borrow_mut();
        let have = values.get(key).map(|v| v.version);
        if have != expect {
            return Err(StoreError::Stale {
                key: key.to_string(),
                expect,
                have,
            });
        }
        let version = have.unwrap_or(0) + 1;
        let bytes = bytes.to_vec();
        values.insert(key.to_string(), Versioned { version, bytes });
        Ok(version)
    }

    fn append_event(&self, event: &Event) -> Result<u64, StoreError> {
        let mut events = self.events.borrow_mut();
        let same_file =
            |e: &&Event| e.project == event.project && e.work_item_id == event.work_item_id;
        let n = events.iter().filter(same_file).count() as u64 + 1;
        events.push(event.clone());
        Ok(n)
    }

    fn list(&self, prefix: &str) -> Result<Vec<String>, StoreError> {
        let values = self.values.borrow();
        Ok(values
            .keys()
            .filter(|k| k.starts_with(prefix))
            .cloned()
            .collect())
    }

    fn lock(&self, project: &str) -> Result<MemGuard, StoreError> {
        if !self.locks.borrow_mut().insert(project.to_string()) {
            return Err(StoreError::Busy(project.to_string()));
        }
        Ok(MemGuard {
            locks: Rc::clone(&self.locks),
            project: project.to_string(),
        })
    }
}

pub struct FakeTrigger {
    pub name: String,
    pending: Vec<WorkItem>,
    seen: HashSet<String>,
}

impl FakeTrigger {
    pub fn new(name: &str) -> FakeTrigger {
        FakeTrigger {
            name: name.to_string(),
            pending: Vec::new(),
            seen: HashSet::new(),
        }
    }

    pub fn push(&mut self, item: WorkItem) {
        self.pending.push(item);
    }
}

impl Trigger for FakeTrigger {
    fn name(&self) -> &str {
        &self.name
    }

    fn poll(&mut self) -> Vec<WorkItem> {
        let seen = &mut self.seen;
        self.pending
            .drain(..)
            .filter(|w| seen.insert(w.dedupe_key.clone().unwrap_or_else(|| w.id.clone())))
            .collect()
    }
}

pub struct FakeExecutor {
    pub caps: Capabilities,
    pub opened: Vec<Workspace>,
    pub ever_opened: usize,
}

impl Executor for FakeExecutor {
    fn capabilities(&self) -> Capabilities {
        self.caps.clone()
    }

    fn open(&mut self, item: &WorkItem, secrets: &[Secret]) -> Result<Workspace, ExecError> {
        let mut env = Vec::new();
        for s in secrets {
            if s.use_ == SecretUse::Forge {
                return Err(ExecError::Refused(format!(
                    "{}: a forge credential never enters a run",
                    s.reference.0
                )));
            }
            if !self.caps.secrets.contains(&s.reference) {
                return Err(ExecError::Refused(format!(
                    "{}: not in the executor's declared secrets",
                    s.reference.0
                )));
            }
            env.push((s.env.clone(), s.value.clone()));
        }
        self.ever_opened += 1;
        let ws = Workspace {
            id: format!("{}-{}", item.id, self.ever_opened),
            env,
        };
        self.opened.push(ws.clone());
        Ok(ws)
    }

    fn close(&mut self, ws: &Workspace) -> Result<(), ExecError> {
        let before = self.opened.len();
        self.opened.retain(|w| w.id != ws.id);
        if self.opened.len() == before {
            return Err(ExecError::Io(format!("{}: not open", ws.id)));
        }
        Ok(())
    }
}

pub struct RunSeen {
    pub prompt: String,
    pub env: Vec<(String, String)>,
    pub resume: Option<String>,
}

pub struct FakeAgentRunner {
    pub script: Vec<AgentEvent>,
    pub exit: i32,
    pub runs: Vec<RunSeen>,
}

impl AgentRunner for FakeAgentRunner {
    fn run(
        &mut self,
        spec: &squad_core::ports::AgentSpec,
        ws: &Workspace,
        resume: Option<&str>,
        events: &mut dyn FnMut(AgentEvent),
    ) -> Result<AgentExit, String> {
        let session =
            resume.map_or_else(|| format!("session-{}", self.runs.len() + 1), String::from);
        self.runs.push(RunSeen {
            prompt: spec.prompt.clone(),
            env: ws.env.clone(),
            resume: resume.map(String::from),
        });
        events(AgentEvent::Started {
            session: session.clone(),
        });
        self.script.iter().cloned().for_each(&mut *events);
        Ok(AgentExit {
            session,
            exit: self.exit,
        })
    }
}

#[derive(Default)]
pub struct FakeVerifier {
    pub exits: Vec<(String, i32)>,
    pub envs: Vec<Vec<(String, String)>>,
}

impl Verifier for FakeVerifier {
    fn verify(&mut self, req: &VerifyRequest) -> Result<Value, String> {
        self.envs.push(req.env.clone());
        let exit = |name: &str| {
            self.exits
                .iter()
                .find(|(n, _)| n == name)
                .map_or(0, |e| e.1)
        };
        let criteria: Vec<Value> = req
            .commands
            .iter()
            .map(|(name, _)| {
                let code = exit(name);
                Value::Obj(vec![
                    ("name".into(), Value::str(name)),
                    (
                        "status".into(),
                        Value::str(if code == 0 { "MET" } else { "UNMET" }),
                    ),
                    ("why".into(), Value::str(&format!("exit {code}"))),
                ])
            })
            .collect();
        let met = criteria
            .iter()
            .all(|c| c.get("status").and_then(Value::as_str) == Some("MET"));
        Ok(Value::Obj(vec![
            ("schema".into(), Value::str("squad.verdict/v1")),
            ("task_id".into(), Value::str(&req.task_id)),
            (
                "overall".into(),
                Value::str(if met { "met" } else { "unmet" }),
            ),
            ("criteria".into(), Value::Arr(criteria)),
        ]))
    }
}

#[derive(Default)]
pub struct FakeForge {
    pub opened: RefCell<Vec<(MergeRequestSpec, MergeRequest, MrState)>>,
    reviews: RefCell<BTreeMap<String, Review>>,
}

impl FakeForge {
    /// What `review` answers for the merge request at `url`.
    pub fn set_review(&self, url: &str, review: Review) {
        self.reviews.borrow_mut().insert(url.to_string(), review);
    }

    pub fn set_state(&self, url: &str, state: MrState) {
        for mr in self.opened.borrow_mut().iter_mut() {
            if mr.1.url == url {
                mr.2 = state;
            }
        }
    }
}

impl Forge for FakeForge {
    fn open_merge_request(&self, spec: &MergeRequestSpec) -> Result<MergeRequest, String> {
        let mut opened = self.opened.borrow_mut();
        if let Some(mr) = opened
            .iter()
            .find(|m| m.0.repo == spec.repo && m.0.branch == spec.branch && m.2 == MrState::Open)
        {
            return Ok(mr.1.clone());
        }
        let number = opened.len() as u64 + 1;
        let mr = MergeRequest {
            url: format!("fake-forge:{}/{number}", spec.repo),
            number,
        };
        opened.push((spec.clone(), mr.clone(), MrState::Open));
        Ok(mr)
    }

    fn review(&self, repo: &str, url: &str) -> Result<Review, String> {
        self.state(repo, url)?;
        Ok(self.reviews.borrow().get(url).cloned().unwrap_or_default())
    }

    fn state(&self, repo: &str, url: &str) -> Result<MrState, String> {
        self.opened
            .borrow()
            .iter()
            .find(|m| m.0.repo == repo && m.1.url == url)
            .map(|m| m.2)
            .ok_or_else(|| format!("{repo}: no merge request {url}"))
    }
}

#[derive(Default)]
pub struct FakeNotifier {
    pub sent: RefCell<Vec<(Source, String)>>,
}

impl Notifier for FakeNotifier {
    fn reply(&self, to: &Source, text: &str) -> Result<(), String> {
        self.sent.borrow_mut().push((to.clone(), text.to_string()));
        Ok(())
    }
}

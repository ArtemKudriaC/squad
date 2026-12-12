use crate::engine::{Clock, Engine, Store};
use crate::json::Value;

pub const TRACKER_USAGE: &str =
    "usage: squad tracker comment <project> <draft-id> [--text-file <f>] [--status in-progress]";

pub const QUEUE_MOVE_USAGE: &str =
    "usage: squad queue move <project> <key> --top | --before <key> | --after <key> [--json]";

/// `squad queue move`: put `key` first, or next to `before` or `after`. Exactly one of the three is set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueMove {
    pub project: String,
    pub key: String,
    pub top: bool,
    pub before: Option<String>,
    pub after: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub text: String,
    pub json: Option<Value>,
    pub exit: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    Unimplemented(&'static str),
    Usage(String),
    Failed(String),
    Refused(String),
}

macro_rules! api {
    ($($name:ident: $req:ident { $($field:ident: $ty:ty),* $(,)? } -> $resp:ident;)*) => {
        $(
            #[derive(Clone, Debug, Default, PartialEq)]
            pub struct $req { $(pub $field: $ty),* }
            pub type $resp = Reply;
        )*

        pub trait Api {
            $(
                fn $name(&self, req: $req) -> Result<$resp, ApiError> {
                    let _ = req;
                    Err(ApiError::Unimplemented(stringify!($name)))
                }
            )*
        }

        pub const SUBCOMMANDS: &[&str] = &[$(stringify!($name)),*];

        pub fn unimplemented<A: Api + ?Sized>(a: &A) -> Vec<&'static str> {
            let mut out = Vec::new();
            $(
                if let Err(ApiError::Unimplemented(n)) = a.$name($req::default()) {
                    out.push(n);
                }
            )*
            out
        }
    };
}

api! {
    queue: QueueRequest { json: bool, mv: Option<QueueMove> } -> QueueResponse;
    decide: DecideRequest { id: String, verb: String, words: Vec<String>, request_id: Option<String> } -> DecideResponse;
    propose: ProposeRequest { repo: String, slug: String, title: String, text: Option<String> } -> ProposeResponse;
    start: StartRequest { project: String, repos: Vec<String>, fresh: bool, why: String, session: String } -> StartResponse;
    lead: LeadRequest { project: Option<String>, repos: Vec<String>, session: String, stop: bool } -> LeadResponse;
    stop: StopRequest { project: String } -> StopResponse;
    run: RunRequest { project: String, keys: Vec<String> } -> RunResponse;
    watch: WatchRequest { project: String, looping: bool } -> WatchResponse;
    status: StatusRequest { project: Option<String>, json: bool, idle: bool } -> StatusResponse;
    report: ReportRequest { project: String, label: String, batch: Option<String>, lines: Vec<String> } -> ReportResponse;
    tell: TellRequest { project: String, text: String, request_id: Option<String> } -> TellResponse;
    wait: WaitRequest { project: String } -> WaitResponse;
    inbox: InboxRequest { project: String } -> InboxResponse;
    context: ContextRequest { project: String, json: bool } -> ContextResponse;
    commands: CommandsRequest { json: bool } -> CommandsResponse;
    model: ModelRequest { project: String, model: Option<String>, effort: Option<String>, runner: Option<String>, workers: Option<String> } -> ModelResponse;
    revive: ReviveRequest { project: Option<String> } -> ReviveResponse;
    rename: RenameRequest { project: String, name: String } -> RenameResponse;
    archive: ArchiveRequest { project: String } -> ArchiveResponse;
    unarchive: UnarchiveRequest { project: String } -> UnarchiveResponse;
    post: PostRequest { project: String, thread: String, text: String, attach: Vec<String>, schema: Option<String>, data: Option<String> } -> PostResponse;
    read: ReadRequest { project: String, thread: String, message: Option<String> } -> ReadResponse;
    unread: UnreadRequest { project: String, thread: String, message: String } -> UnreadResponse;
    react: ReactRequest { project: String, thread: String, message: String, reaction: String } -> ReactResponse;
    resolve: ResolveRequest { project: String, thread: String } -> ResolveResponse;
    settle: SettleRequest { project: String, thread: String } -> SettleResponse;
    snooze: SnoozeRequest { project: String, thread: String, until: Option<String> } -> SnoozeResponse;
    schedule: ScheduleRequest { project: String, action: String, args: Vec<String> } -> ScheduleResponse;
    end: EndRequest { project: String, card: String, outcome: String, reason: String } -> EndResponse;
    channel: ChannelRequest { project: String, instruction: String, responder: Option<String> } -> ChannelResponse;
    lease: LeaseRequest { project: String, key: String, payload: String } -> LeaseResponse;
    intake: IntakeRequest { project: String, json: bool, dry_run: bool } -> IntakeResponse;
    tracker: TrackerRequest { project: String, action: String, draft: String, text_file: Option<String>, status: Option<String> } -> TrackerResponse;
}

impl<S: Store, C: Clock> Api for Engine<S, C> {}

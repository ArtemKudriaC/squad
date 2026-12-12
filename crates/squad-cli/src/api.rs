use squad_core::api::*;
use squad_core::json::dumps;
use std::io::{IsTerminal, Read};
use std::process::ExitCode;

fn stdin_lines() -> Vec<String> {
    let mut input = String::new();
    if !std::io::stdin().is_terminal() {
        let _ = std::io::stdin().read_to_string(&mut input);
    }
    input.lines().map(String::from).collect()
}

pub const ROUTED: [&str; 21] = [
    "queue",
    "decide",
    "start",
    "lead",
    "stop",
    "report",
    "wait",
    "model",
    "revive",
    "rename",
    "archive",
    "unarchive",
    "post",
    "read",
    "unread",
    "react",
    "resolve",
    "settle",
    "snooze",
    "schedule",
    "channel",
];

struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        let had = self.0.iter().any(|a| a == name);
        self.0.retain(|a| a != name);
        had
    }

    fn opt(&mut self, name: &str) -> Result<Option<String>, String> {
        let eq = format!("{name}=");
        if let Some(i) = self.0.iter().position(|a| a.starts_with(&eq)) {
            return Ok(Some(self.0.remove(i)[eq.len()..].to_string()));
        }
        let Some(i) = self.0.iter().position(|a| a == name) else {
            return Ok(None);
        };
        if i + 1 == self.0.len() {
            return Err(format!("squad: {name} needs a value"));
        }
        self.0.remove(i);
        Ok(Some(self.0.remove(i)))
    }

    fn opts(&mut self, name: &str) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        while let Some(v) = self.opt(name)? {
            out.push(v);
        }
        Ok(out)
    }

    fn at(&self, i: usize) -> String {
        self.0.get(i).cloned().unwrap_or_default()
    }

    fn rest(&self, from: usize) -> Vec<String> {
        self.0.get(from..).unwrap_or_default().to_vec()
    }

    fn words(&self, from: usize) -> String {
        self.rest(from).join(" ")
    }
}

fn list(s: Option<String>) -> Vec<String> {
    s.map(|s| {
        s.split(',')
            .filter(|r| !r.is_empty())
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

pub fn call(e: &dyn Api, argv: &[String]) -> ExitCode {
    let cmd = argv[0].clone();
    match request(e, Args(argv.to_vec())) {
        Ok(r) => print(&cmd, r),
        Err(missing_value) => {
            eprintln!("{missing_value}");
            ExitCode::from(1)
        }
    }
}

fn request(e: &dyn Api, mut a: Args) -> Result<Result<Reply, ApiError>, String> {
    Ok(match a.at(0).as_str() {
        "queue" => {
            let json = a.flag("--json");
            if a.at(1) != "move" {
                return Ok(e.queue(QueueRequest { json, mv: None }));
            }
            let (top, before, after) = (a.flag("--top"), a.opt("--before")?, a.opt("--after")?);
            let one =
                usize::from(top) + usize::from(before.is_some()) + usize::from(after.is_some());
            if a.0.len() != 4 || one != 1 {
                return Ok(Err(ApiError::Usage(QUEUE_MOVE_USAGE.into())));
            }
            let mv = QueueMove {
                project: a.at(2),
                key: a.at(3),
                top,
                before,
                after,
            };
            e.queue(QueueRequest { json, mv: Some(mv) })
        }
        "decide" => {
            let request_id = a.opt("--request-id")?;
            e.decide(DecideRequest {
                id: a.at(1),
                verb: a.at(2),
                words: a.rest(3),
                request_id,
            })
        }
        "start" => {
            let repos = list(a.opt("--repos")?);
            let (fresh, why) = (a.flag("--fresh"), a.opt("--why")?.unwrap_or_default());
            let session = a.opt("--session")?.unwrap_or_default();
            e.start(StartRequest {
                project: a.at(1),
                repos,
                fresh,
                why,
                session,
            })
        }
        "lead" => {
            let (stop, session) = (a.flag("--stop"), a.opt("--session")?.unwrap_or_default());
            let repos = list(a.opt("--repos")?);
            e.lead(LeadRequest {
                project: a.0.get(1).cloned(),
                repos,
                session,
                stop,
            })
        }
        "stop" => e.stop(StopRequest { project: a.at(1) }),
        "report" => {
            let batch = a.opt("--batch")?;
            let lines = if batch.is_some() {
                stdin_lines()
            } else {
                Vec::new()
            };
            e.report(ReportRequest {
                project: a.at(1),
                label: a.words(2),
                batch,
                lines,
            })
        }
        "wait" => e.wait(WaitRequest { project: a.at(1) }),
        "intake" => {
            let (json, dry_run) = (a.flag("--json"), a.flag("--dry-run"));
            if a.0.len() != 2 {
                return Ok(Err(ApiError::Usage(
                    "usage: squad intake <project> [--json] [--dry-run]".into(),
                )));
            }
            e.intake(IntakeRequest {
                project: a.at(1),
                json,
                dry_run,
            })
        }
        "tracker" => {
            let (text_file, status) = (a.opt("--text-file")?, a.opt("--status")?);
            if a.0.len() != 4 {
                return Ok(Err(ApiError::Usage(TRACKER_USAGE.into())));
            }
            e.tracker(TrackerRequest {
                action: a.at(1),
                project: a.at(2),
                draft: a.at(3),
                text_file,
                status,
            })
        }
        "model" => {
            let (effort, runner) = (a.opt("--effort")?, a.opt("--runner")?);
            let workers = a.opt("--workers")?;
            e.model(ModelRequest {
                project: a.at(1),
                model: a.0.get(2).cloned(),
                effort,
                runner,
                workers,
            })
        }
        "revive" => e.revive(ReviveRequest {
            project: a.0.get(1).cloned(),
        }),
        "rename" => e.rename(RenameRequest {
            project: a.at(1),
            name: a.words(2),
        }),
        "archive" => e.archive(ArchiveRequest { project: a.at(1) }),
        "unarchive" => e.unarchive(UnarchiveRequest {
            project: if a.0.len() == 2 {
                a.at(1)
            } else {
                String::new()
            },
        }),
        "post" => {
            let (attach, schema, data) =
                (a.opts("--attach")?, a.opt("--schema")?, a.opt("--data")?);
            e.post(PostRequest {
                project: a.at(1),
                thread: a.at(2),
                text: a.words(3),
                attach,
                schema,
                data,
            })
        }
        "read" => e.read(ReadRequest {
            project: a.at(1),
            thread: a.at(2),
            message: a.0.get(3).cloned(),
        }),
        "unread" => e.unread(UnreadRequest {
            project: a.at(1),
            thread: a.at(2),
            message: a.at(3),
        }),
        "react" => e.react(ReactRequest {
            project: a.at(1),
            thread: a.at(2),
            message: a.at(3),
            reaction: a.at(4),
        }),
        "resolve" => e.resolve(ResolveRequest {
            project: a.at(1),
            thread: a.at(2),
        }),
        "settle" => e.settle(SettleRequest {
            project: a.at(1),
            thread: a.at(2),
        }),
        "snooze" => e.snooze(SnoozeRequest {
            project: a.at(1),
            thread: a.at(2),
            until: a.0.get(3).cloned(),
        }),
        "schedule" => e.schedule(ScheduleRequest {
            project: a.at(1),
            action: a.at(2),
            args: a.rest(3),
        }),
        "channel" => {
            let responder = a.opt("--responder")?;
            a.flag("--json");
            e.channel(ChannelRequest {
                project: a.at(1),
                instruction: a.words(2),
                responder,
            })
        }
        other => unreachable!("{other} is not a routed subcommand"),
    })
}

fn print(cmd: &str, r: Result<Reply, ApiError>) -> ExitCode {
    match r {
        Ok(reply) => {
            match &reply.json {
                Some(v) => println!("{}", dumps(v, None)),
                None => println!("{}", reply.text),
            }
            ExitCode::from(reply.exit)
        }
        Err(ApiError::Unimplemented(name)) => {
            eprintln!("squad: {name}: not supported by this binary");
            ExitCode::from(2)
        }
        Err(ApiError::Usage(text)) => {
            eprintln!("{text}");
            ExitCode::from(2)
        }
        Err(ApiError::Refused(text)) => {
            eprintln!("{text}");
            ExitCode::from(1)
        }
        Err(ApiError::Failed(text)) => {
            eprintln!("squad: {cmd}: {text}");
            ExitCode::from(1)
        }
    }
}

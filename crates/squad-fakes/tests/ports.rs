use squad_core::json::dumps;
use squad_core::model::{Event, SecretRef, Source, WorkItem, WorkKind, Worker};
use squad_core::ports::{
    AgentEvent, AgentRunner, AgentSpec, Capabilities, Clock, ExecError, Executor, Forge,
    MergeRequestSpec, MrState, Notifier, Secret, SecretUse, Store, StoreError, Trigger, Usage,
    Verifier, VerifyRequest,
};
use squad_core::{json, schema};
use squad_fakes::{
    FakeAgentRunner, FakeClock, FakeExecutor, FakeForge, FakeNotifier, FakeTrigger, FakeVerifier,
    MemStore,
};

fn item(id: &str, dedupe: Option<&str>) -> WorkItem {
    WorkItem {
        id: id.into(),
        kind: WorkKind::Card,
        source: Source {
            adapter: "inbox".into(),
            external_id: format!("msg-{id}"),
            link: Some("thread-7".into()),
        },
        dedupe_key: dedupe.map(String::from),
        title: id.into(),
        body: String::new(),
    }
}

#[test]
fn store_put_if_refuses_a_stale_expect_and_keeps_the_old_bytes() {
    let s = MemStore::default();
    assert_eq!(s.put_if("p/workers/a.json", None, b"one"), Ok(1));
    assert_eq!(s.put_if("p/workers/a.json", Some(1), b"two"), Ok(2));
    let stale = s.put_if("p/workers/a.json", Some(1), b"three");
    assert_eq!(
        stale,
        Err(StoreError::Stale {
            key: "p/workers/a.json".into(),
            expect: Some(1),
            have: Some(2)
        })
    );
    let have = s.get("p/workers/a.json").unwrap().unwrap();
    assert_eq!((have.version, have.bytes), (2, b"two".to_vec()));
    assert!(matches!(
        s.put_if("p/workers/a.json", None, b"new"),
        Err(StoreError::Stale { .. })
    ));
    assert!(matches!(
        s.put_if("p/workers/b.json", Some(1), b"x"),
        Err(StoreError::Stale { have: None, .. })
    ));
}

#[test]
fn store_lists_by_prefix_and_numbers_events_per_file() {
    let s = MemStore::default();
    for k in ["p/workers/b.json", "p/workers/a.json", "q/workers/c.json"] {
        s.put_if(k, None, b"{}").unwrap();
    }
    assert_eq!(
        s.list("p/workers/").unwrap(),
        ["p/workers/a.json", "p/workers/b.json"]
    );
    let ev = |item: Option<&str>| Event {
        project: "p".into(),
        work_item_id: item.map(String::from),
        kind: "fence.move".into(),
        ..Event::default()
    };
    assert_eq!(s.append_event(&ev(Some("a"))), Ok(1));
    assert_eq!(s.append_event(&ev(Some("a"))), Ok(2));
    assert_eq!(s.append_event(&ev(None)), Ok(1));
    assert_eq!(s.events.borrow().len(), 3);
}

#[test]
fn store_lock_is_one_writer_per_project_until_the_guard_drops() {
    let s = MemStore::default();
    let g = s.lock("p").unwrap();
    assert_eq!(s.lock("p").err(), Some(StoreError::Busy("p".into())));
    assert!(s.lock("q").is_ok());
    drop(g);
    assert!(s.lock("p").is_ok());
}

#[test]
fn clock_wall_and_monotonic_are_settable_and_sleep_moves_both() {
    let c = FakeClock::at(1000.0, 5.0);
    assert_eq!((c.now(), c.mono()), (1000.0, Some(5.0)));
    c.sleep(60.0);
    assert_eq!((c.now(), c.mono()), (1060.0, Some(65.0)));
    c.set_wall(5000.0);
    assert_eq!((c.now(), c.mono()), (5000.0, Some(65.0)));
}

#[test]
fn trigger_yields_work_items_once_per_dedupe_key() {
    let mut t = FakeTrigger::new("inbox");
    t.push(item("a", Some("req-1")));
    t.push(item("b", Some("req-1")));
    t.push(item("c", None));
    let ids: Vec<String> = t.poll().into_iter().map(|w| w.id).collect();
    assert_eq!(ids, ["a", "c"]);
    t.push(item("a2", Some("req-1")));
    t.push(item("c", None));
    assert!(t.poll().is_empty());
    assert_eq!(t.name(), "inbox");
}

fn executor() -> FakeExecutor {
    FakeExecutor {
        caps: Capabilities {
            egress: vec!["api.example".into()],
            secrets: vec![SecretRef("env:API_KEY".into())],
        },
        opened: Vec::new(),
        ever_opened: 0,
    }
}

fn secret(r: &str, use_: SecretUse) -> Secret {
    Secret {
        reference: SecretRef(r.into()),
        env: "API_KEY".into(),
        value: "s3cret".into(),
        use_,
    }
}

#[test]
fn executor_declares_egress_and_injects_declared_secrets_at_open() {
    let mut x = executor();
    assert!(x.capabilities().allows("api.example"));
    assert!(!x.capabilities().allows("elsewhere.example"));
    let ws = x
        .open(&item("a", None), &[secret("env:API_KEY", SecretUse::Run)])
        .unwrap();
    assert_eq!(ws.env, [("API_KEY".to_string(), "s3cret".to_string())]);
    let second = x.open(&item("a", None), &[]).unwrap();
    assert!(x.close(&ws).is_ok());
    assert!(x.close(&ws).is_err());
    let third = x.open(&item("a", None), &[]).unwrap();
    assert_ne!(third.id, second.id);
    assert_eq!(x.opened.len(), 2);
}

#[test]
fn executor_refuses_a_forge_credential_and_an_undeclared_secret() {
    let mut x = executor();
    let forge = x.open(&item("a", None), &[secret("env:API_KEY", SecretUse::Forge)]);
    assert!(matches!(forge, Err(ExecError::Refused(m)) if m.contains("forge credential")));
    let other = x.open(&item("a", None), &[secret("env:OTHER", SecretUse::Run)]);
    assert!(matches!(other, Err(ExecError::Refused(m)) if m.contains("not in")));
    assert!(x.opened.is_empty());
}

#[test]
fn agent_runner_takes_spec_env_and_resume_and_streams_progress_cost_and_exit() {
    let usage = Usage {
        tokens_in: 10,
        tokens_out: 20,
        cache_read: 30,
        cache_write: 0,
    };
    let mut r = FakeAgentRunner {
        script: vec![
            AgentEvent::Progress {
                transcript_bytes: 512,
            },
            AgentEvent::Cost(usage.clone()),
        ],
        exit: 3,
        runs: Vec::new(),
    };
    let ws = executor()
        .open(&item("a", None), &[secret("env:API_KEY", SecretUse::Run)])
        .unwrap();
    let spec = AgentSpec {
        work_item_id: "a".into(),
        prompt: "do a".into(),
        model: None,
    };
    let mut seen = Vec::new();
    let first = r.run(&spec, &ws, None, &mut |e| seen.push(e)).unwrap();
    assert_eq!(first.exit, 3);
    assert_eq!(
        seen,
        [
            AgentEvent::Started {
                session: first.session.clone()
            },
            AgentEvent::Progress {
                transcript_bytes: 512
            },
            AgentEvent::Cost(usage),
        ]
    );
    let again = r
        .run(&spec, &ws, Some(&first.session), &mut |_| {})
        .unwrap();
    assert_eq!(again.session, first.session);
    assert_eq!(r.runs[1].resume.as_deref(), Some(first.session.as_str()));
    assert_eq!(r.runs[0].env, ws.env);
    assert_eq!(r.runs[0].prompt, "do a");
}

#[test]
fn verifier_turns_command_results_into_a_v1_verdict_in_a_clean_env() {
    let mut v = FakeVerifier {
        exits: vec![("test".into(), 1)],
        envs: Vec::new(),
    };
    let req = VerifyRequest {
        task_id: "2026-12-04-p-1".into(),
        commands: vec![
            ("fmt".into(), vec!["fmt".into(), "--check".into()]),
            ("test".into(), vec!["test".into()]),
        ],
        env: vec![("PATH".into(), "/usr/bin".into())],
    };
    let verdict = v.verify(&req).unwrap();
    assert_eq!(schema::verdict(&verdict), Ok(schema::Overall::Unmet));
    let text = dumps(&verdict, None);
    assert!(
        text.contains(r#""name": "test", "status": "UNMET""#),
        "{text}"
    );
    assert_eq!(v.envs.len(), 1);
    assert_eq!(v.envs[0], req.env);
    v.exits.clear();
    assert_eq!(
        schema::verdict(&v.verify(&req).unwrap()),
        Ok(schema::Overall::Met)
    );
}

#[test]
fn forge_opens_one_merge_request_per_branch_and_reads_its_state() {
    let f = FakeForge::default();
    let spec = MergeRequestSpec {
        repo: "app".into(),
        branch: "feat/a".into(),
        target: "main".into(),
        title: "feat: a".into(),
        body: String::new(),
    };
    let mr = f.open_merge_request(&spec).unwrap();
    assert_eq!(f.open_merge_request(&spec).unwrap(), mr);
    assert_eq!(f.state("app", &mr.url), Ok(MrState::Open));
    f.set_state(&mr.url, MrState::Merged);
    assert_eq!(f.state("app", &mr.url), Ok(MrState::Merged));
    assert!(f.state("other", &mr.url).is_err());
}

#[test]
fn fake_forge_answers_a_set_review_and_refuses_an_unknown_merge_request() {
    let f = FakeForge::default();
    let spec = MergeRequestSpec {
        repo: "app".into(),
        branch: "feat/a".into(),
        target: "main".into(),
        title: "feat: a".into(),
        body: String::new(),
    };
    let mr = f.open_merge_request(&spec).unwrap();
    assert_eq!(
        f.review("app", &mr.url),
        Ok(squad_core::ports::Review::default())
    );
    let r = squad_core::ports::Review::new("![a](u)".into(), vec![]);
    f.set_review(&mr.url, r.clone());
    assert_eq!(f.review("app", &mr.url), Ok(r));
    assert!(f.review("app", "nope").is_err());
}

#[test]
fn the_forge_port_has_no_merge_method() {
    let src = include_str!("../../squad-core/src/ports.rs");
    let body = src.split("pub trait Forge {").nth(1).unwrap();
    let body = body.split("\n}").next().unwrap();
    let methods: Vec<&str> = body
        .split("fn ")
        .skip(1)
        .map(|s| s.split('(').next().unwrap())
        .collect();
    assert_eq!(methods, ["open_merge_request", "state", "review"]);
}

#[test]
fn notifier_replies_to_the_work_items_own_source() {
    let n = FakeNotifier::default();
    let w = item("a", None);
    n.reply(&w.source, "started a").unwrap();
    let sent = n.sent.borrow();
    assert_eq!(sent[0].0, w.source);
    assert_eq!(sent[0].0.link.as_deref(), Some("thread-7"));
    assert_eq!(sent[0].1, "started a");
}

#[test]
fn a_worker_record_keeps_every_field_in_its_place() {
    let text =
        r#"{"zeta": 1, "key": "a", "session": null, "alpha": {"x": [1, 2]}, "status": "running"}"#;
    let mut w = Worker::from_json(&json::parse(text).unwrap()).unwrap();
    assert_eq!(dumps(&w.to_json(), None), text);
    assert_eq!(
        (w.key(), w.status(), w.session()),
        ("a", Some("running"), None)
    );
    w.set("status", json::Value::str("done"));
    w.set("finished", json::Value::str("2026-12-04T00:00:00Z"));
    assert_eq!(
        dumps(&w.to_json(), None),
        r#"{"zeta": 1, "key": "a", "session": null, "alpha": {"x": [1, 2]}, "status": "done", "finished": "2026-12-04T00:00:00Z"}"#
    );
    let no_status = Worker::from_json(&json::parse(r#"{"key": "b"}"#).unwrap()).unwrap();
    assert_eq!(dumps(&no_status.to_json(), None), r#"{"key": "b"}"#);
    assert!(Worker::from_json(&json::parse(r#"{"key": 1}"#).unwrap()).is_none());
}

use crate::agent::{self, ClaudeCode, LIMIT_EXIT};
use crate::denied;
use crate::evidence::{self, RepoChecks, TIMED_OUT};
use crate::forge::{cli_at, origin_of};
use crate::ship::{hold_globs, merge_check, needs_review, risk_by_code, Run};
use crate::telemetry::{self, Tel};
use crate::{card_prompt, jail, review, strict, wall_now, FileStore, Held, SystemClock, STATE_DIR};
use squad_core::card::Card;
use squad_core::feed::{Ask, AskState};
use squad_core::fence::{self, Want};
use squad_core::json::{dumps, Value};
use squad_core::ports::{AgentEvent, AgentRunner, AgentSpec, Usage, Workspace};
use squad_core::result::by_verdict;
use squad_core::{iso, Engine, Store};
use std::cell::{Cell, RefCell};
use std::env;
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Instant;

const NO_FORGE: &str =
    "ship stopped: neither gh nor glab is on PATH; install one, then run the card again";
const TAIL_LINES: usize = 20;
const FIX_LINES: usize = 80;
const STEP_BUDGET: usize = 100;

type End = (&'static str, Vec<(&'static str, Value)>);

struct Worker<'a> {
    root: &'a Path,
    engine: Engine<FileStore, SystemClock>,
    p: &'a str,
    key: &'a str,
    dispatch: String,
    task: String,
    resume: Option<(String, PathBuf)>,
    tel: RefCell<Tel>,
    written: Cell<bool>,
    granted: RefCell<Vec<String>>,
}

pub fn print_prompt(root: &Path, p: &str, key: &str) -> ExitCode {
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: crate::yaml::node,
    };
    match card_prompt::read(&engine, p, key) {
        Ok(card) => {
            println!("{}", card_prompt::prompt(&engine, p, key, &card));
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("squad work: {p}/{key}: {why}");
            ExitCode::from(1)
        }
    }
}

pub fn work(root: &Path, p: &str, key: &str) -> ExitCode {
    let tel = RefCell::new(Tel::default());
    let dispatch = env::var("SQUAD_DISPATCH").unwrap_or_default();
    let stamp = match dispatch.as_str() {
        "" => format!("{}", wall_now() as u64),
        d => d.to_string(),
    };
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: crate::yaml::node,
    };
    let old = fence::read(&engine.store, &format!("{p}/workers/{key}.json"));
    let field = |k: &str| old.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let (sid, prior) = (
        field("agent_session"),
        PathBuf::from(field("agent_worktree")),
    );
    let resume = (!sid.is_empty() && prior.is_absolute() && prior.join(".git").exists())
        .then_some((sid, prior));
    let task = match resume.as_ref().and_then(|(_, wt)| wt.parent()?.file_name()) {
        Some(name) => name.to_string_lossy().into_owned(),
        None => format!("{}-{stamp}", key.chars().take(100).collect::<String>()),
    };
    let w = Worker {
        root,
        engine,
        p,
        key,
        dispatch,
        task,
        resume,
        tel,
        written: Cell::new(false),
        granted: RefCell::new(Vec::new()),
    };
    let _finally = telemetry::Finally(|| w.telemetry("failed"));
    let (status, mut fields) = w
        .go()
        .unwrap_or_else(|why| ("failed", vec![("reason", Value::Str(why))]));
    w.telemetry(status);
    fields.push(("pid", Value::Null));
    if status != "queued" {
        fields.push(("finished", Value::str(&iso(wall_now()))));
    }
    let reason = fields
        .iter()
        .find(|(k, _)| *k == "reason")
        .and_then(|(_, v)| v.as_str())
        .unwrap_or("")
        .to_string();
    eprintln!("squad work: {key}: {status}: {reason}");
    match w.record(Some(status), fields) {
        Ok(()) if status == "queued" => ExitCode::from(LIMIT_EXIT),
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("squad work: {p}/{key}: {e}");
            ExitCode::from(1)
        }
    }
}

impl Worker<'_> {
    fn project_rules(&self) -> Vec<String> {
        let file = format!("{}/{ALLOW_FILE}", self.p);
        let text = self.engine.text_of(&file);
        denied::read_rules(&text)
    }

    fn stored(&self, field: &str) -> Vec<String> {
        let path = format!("{}/workers/{}.json", self.p, self.key);
        strings(fence::read(&self.engine.store, &path).get(field))
    }

    fn allowed(&self) -> Vec<String> {
        denied::union(self.project_rules(), &self.stored("allow_once"))
    }

    fn settings_file(&self, base: &str, wt: &Path) -> Result<String, String> {
        let rules = self.allowed();
        if rules.is_empty() {
            return Ok(base.to_string());
        }
        let text = match base.trim() {
            "" => String::new(),
            t if t.starts_with('{') => t.to_string(),
            t => {
                let file = wt.join(t);
                fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?
            }
        };
        let merged = denied::merged_settings(&text, &rules)?;
        let rel = format!("{}/settings/{}.json", self.p, self.key);
        self.engine
            .store
            .write(&rel, merged.as_bytes())
            .map_err(|e| format!("{rel}: {e}"))?;
        Ok(self
            .root
            .join(STATE_DIR)
            .join(rel)
            .to_string_lossy()
            .into_owned())
    }

    fn ask_denials(
        &self,
        log: &str,
        card: &Card,
        cfg: &squad_core::config::Config,
        run: &Path,
    ) -> Result<Option<End>, String> {
        let repo = card_repo(card, cfg).unwrap_or_else(|| self.p.to_string());
        let known = self.allowed();
        let found: Vec<denied::Denied> = denied::from_log(log, &repo)
            .into_iter()
            .filter(|d| !known.contains(&d.rule))
            .collect();
        if found.is_empty() {
            return Ok(None);
        }
        let all: Vec<String> = found.iter().map(|d| d.line.clone()).collect();
        let found = denied::fit(found);
        if found.is_empty() {
            let said: String = denied::question(&all).chars().take(200).collect();
            return Err(format!("the worker was denied: {said}"));
        }
        let lines: Vec<String> = found.iter().map(|d| d.line.clone()).collect();
        let rules: Vec<String> = found.iter().map(|d| d.rule.clone()).collect();
        let question = denied::question(&lines);
        let made = self
            .engine
            .ask(&Ask {
                project: self.p.to_string(),
                card: self.key.to_string(),
                question: question.clone(),
                options: denied::OPTIONS.iter().map(|o| o.to_string()).collect(),
                default: denied::NO.to_string(),
                kind: squad_core::feed::PERMISSION.to_string(),
                ..Ask::default()
            })
            .map_err(|e| format!("the ask for a denied action: {e}"))?;
        let id = made.get("id").and_then(Value::as_str).unwrap_or("");
        let doc = Value::Obj(vec![
            ("ask".into(), Value::str(id)),
            (
                "rules".into(),
                Value::Arr(rules.iter().map(|r| Value::str(r)).collect()),
            ),
            (
                "lines".into(),
                Value::Arr(lines.iter().map(|l| Value::str(l)).collect()),
            ),
        ]);
        let file = run.join(DENIED_FILE);
        fs::write(&file, dumps(&doc, Some(1))).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Some(asking(id, &question, &rules, &lines)))
    }

    fn settle_denied(&self, run: &Path) -> Result<Option<End>, String> {
        let path = format!("{}/workers/{}.json", self.p, self.key);
        let rec = fence::read(&self.engine.store, &path);
        let id = rec
            .get("ask")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if id.is_empty() {
            return Ok(None);
        }
        let (rules, lines) = (self.stored("ask_rules"), self.stored("ask_lines"));
        let said = match self.engine.ask_state(&id).map_err(|e| e.to_string())? {
            AskState::Open => {
                return Ok(Some(asking(&id, &denied::question(&lines), &rules, &lines)))
            }
            AskState::Answered(said) => denied::answer(&said),
            AskState::Closed(_) | AskState::Missing => denied::Answer::No(None),
        };
        let _ = fs::remove_file(run.join(DENIED_FILE));
        let mut clear = vec![
            ("ask", Value::Null),
            ("ask_rules", Value::Null),
            ("ask_lines", Value::Null),
        ];
        let arr = |a: &[String]| Value::Arr(a.iter().map(|r| Value::str(r)).collect());
        match said {
            denied::Answer::No(more) => {
                self.record(None, clear)?;
                let mut why = format!("the owner denied: {}", lines.join("; "));
                if let Some(words) = more {
                    why += &format!(" (the owner wrote: {words})");
                }
                Err(why)
            }
            denied::Answer::Once => {
                let all = denied::union(self.stored("allow_once"), &rules);
                let _ = fs::write(run.join(ONCE_FILE), denied::rules_json(&all));
                clear.push(("allow_once", arr(&all)));
                self.record(None, clear)?;
                *self.granted.borrow_mut() = lines;
                Ok(None)
            }
            denied::Answer::Always => {
                let all = denied::union(self.project_rules(), &rules);
                self.engine
                    .store
                    .write(
                        &format!("{}/{ALLOW_FILE}", self.p),
                        denied::rules_json(&all).as_bytes(),
                    )
                    .map_err(|e| format!("{ALLOW_FILE}: {e}"))?;
                self.record(None, clear)?;
                *self.granted.borrow_mut() = lines;
                Ok(None)
            }
        }
    }

    fn telemetry(&self, status: &str) {
        let Ok(cfg) = self.engine.config(self.p) else {
            return;
        };
        let Ok(tel) = self.tel.try_borrow() else {
            return;
        };
        if cfg.telemetry && status != "queued" && !self.written.replace(true) {
            let line = tel.line(&self.task, self.p, self.key, status, &iso(wall_now()));
            telemetry::append(&telemetry::path(self.root, self.p, &cfg), &line);
        }
    }

    fn record(&self, status: Option<&str>, fields: Vec<(&str, Value)>) -> Result<(), String> {
        let path = format!("{}/workers/{}.json", self.p, self.key);
        let store = &self.engine.store;
        let _held = store.lock(&path).map_err(|e| e.to_string())?;
        let mut data = fence::read(store, &path);
        data.set("task_id", Value::str(&self.task));
        if let Some(s) = status {
            data.set("status", Value::str(s));
        }
        for (k, v) in fields {
            data.set(k, v);
        }
        let mut expect = vec![("status", Want::Is(Value::str("running")))];
        if !self.dispatch.is_empty() {
            expect.push(("dispatch", Want::Is(Value::str(&self.dispatch))));
        }
        fence::put(&Held(store), &path, data, &expect)
            .map(|_| ())
            .map_err(|e| format!("transition refused: {e}"))
    }

    fn go(&self) -> Result<End, String> {
        let (p, key) = (self.p, self.key);
        let card_file = format!("{p}/cards/{key}.md");
        let card = Card::parse(&self.engine.text_of(&card_file))
            .ok_or_else(|| format!("no card {card_file} with front matter"))?;
        let cfg = self.engine.config(p).map_err(|e| e.to_string())?;
        self.tel.borrow_mut().repo = card_repo(&card, &cfg).unwrap_or_default();
        let src = self.checkout(&card, &cfg)?;
        let (jc, a) = match self.engine.applied(p).map_err(|e| e.to_string())? {
            Some((text, _)) => (
                squad_core::config::jail(crate::yaml::node, &text).map_err(|e| e.to_string())?,
                squad_core::config::agent(crate::yaml::node, &text).map_err(|e| e.to_string())?,
            ),
            None => Default::default(),
        };
        let linux = cfg!(target_os = "linux");
        let jailer = jail::tool(jc.on, linux, &jail::search_dirs())?;
        let runs = self.root.join(self.engine.pipeline(p).runs);
        let run = runs.join(&self.task);
        fs::create_dir_all(&run).map_err(|e| format!("{}: {e}", run.display()))?;
        self.record(None, Vec::new())?;
        match self.resume.is_some() {
            true => {
                if let Some(end) = self.settle_denied(&run)? {
                    return Ok(end);
                }
            }
            false if !self.stored("allow_once").is_empty() => {
                self.record(None, vec![("allow_once", Value::Null)])?
            }
            false => {}
        }

        let prefix = match &jailer {
            Some(b) => {
                let home = PathBuf::from(env::var_os("HOME").unwrap_or_default());
                let hidden: Vec<PathBuf> = jail::tracked(&src, &jc.hide)?
                    .into_iter()
                    .map(|f| src.join(f))
                    .collect();
                let scope = jail::Scope {
                    home: &home,
                    project: self.root,
                    runs: &runs,
                    run: &run,
                    writable: &agent::state_paths(&home, &a.drop_env),
                    hidden: &hidden,
                };
                jail::args(b, &scope)
            }
            None => Vec::new(),
        };
        let (wt, branch) = (run.join("worktree"), format!("squad/{}", self.task));
        let wt_s = wt.to_string_lossy().into_owned();
        let base = match git(&src, &["rev-parse", "--verify", "-q", "origin/HEAD"]) {
            Ok(_) => "origin/HEAD",
            Err(_) => "HEAD",
        };
        if self.resume.is_none() {
            let lean = !jc.hide.is_empty();
            let mut add = vec!["worktree", "add", "-q", "-b", &branch, &wt_s, base];
            if lean {
                add.insert(2, "--no-checkout");
            }
            git(&src, &add).map_err(|e| format!("git worktree add failed: {e}"))?;
            if lean {
                git(&wt, &["reset", "-q"])?;
                let files = jail::tracked(&wt, &jc.hide)?;
                let names = files.iter().map(|f| f.to_string_lossy());
                let mut skip = vec![
                    "update-index".to_string(),
                    "--skip-worktree".into(),
                    "--".into(),
                ];
                skip.extend(names.map(String::from));
                if !files.is_empty() {
                    git(&wt, &skip.iter().map(String::as_str).collect::<Vec<_>>())?;
                }
                git(&wt, &["checkout", "-q", "--", "."])?;
            }
        }
        eprintln!("{}", jail::note(key, jailer.as_deref()));
        let end = self.in_worktree(&src, &wt, &branch, &card, prefix, &cfg, &run);
        let asking = matches!(&end, Ok(("queued", f)) if f.iter().any(|(k, v)| *k == "hold" && v.as_str() == Some("ask")));
        if end.is_ok() && !asking {
            let _ = git(&src, &["worktree", "remove", "--force", &wt_s]);
            let ahead = git(&src, &["rev-list", "--count", &format!("{base}..{branch}")]);
            if ahead.is_ok_and(|n| n.trim() == "0") {
                let _ = git(&src, &["branch", "-D", &branch]);
            }
        }
        end
    }

    #[allow(clippy::too_many_arguments)]
    fn in_worktree(
        &self,
        src: &Path,
        wt: &Path,
        branch: &str,
        card: &Card,
        jail: Vec<String>,
        cfg: &squad_core::config::Config,
        run: &Path,
    ) -> Result<End, String> {
        let title = card.get("title").unwrap_or(self.key);
        let test_command = &cfg.test_command;
        let mut test = test_command.join(" ");
        let checks = match cfg.test_steps {
            true => Some(self.repo_checks(card)?),
            false => None,
        };
        if let Some(Ok((_, c))) = &checks {
            test = c
                .steps
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
        }
        let after = match (test.as_str(), &checks) {
            ("", _) => "squad commits your changes and opens a pull request.".to_string(),
            (t, Some(_)) => {
                format!("squad then runs the repo's checks ({t}) here and opens a pull request when they pass.")
            }
            (t, None) => {
                format!("squad then runs `{t}` here and opens a pull request when it passes.")
            }
        };
        let task = match card_prompt::read(&self.engine, self.p, self.key) {
            Ok(full) => card_prompt::prompt(&self.engine, self.p, self.key, &full),
            Err(_) => format!("{title}\n\n{}", card.body),
        };
        let ask = match cfg.ship_sections {
            true => format!(" {}", card_prompt::SUMMARY_ASK),
            false => String::new(),
        };
        let mut prompt = format!(
            "{task}\nWork in this directory, a git worktree of the repo, and do not commit or push: {after}{ask}"
        );
        let granted = self.granted.borrow().join("; ");
        if !granted.is_empty() {
            prompt += &format!(
                "\n\nThe owner has now allowed what was denied before: {granted}. Do it now and finish the card."
            );
        }
        let a = match self.engine.applied(self.p).map_err(|e| e.to_string())? {
            Some((text, _)) => {
                squad_core::config::agent(crate::yaml::node, &text).map_err(|e| e.to_string())?
            }
            None => squad_core::config::Agent::default(),
        };
        let settings = self.settings_file(&a.settings, wt)?;
        let (env, notes) = agent_env(cfg, &a, self.p);
        for note in &notes {
            eprintln!("{note}");
            let _ = self.engine.journal_event(
                self.p,
                self.key,
                "note",
                "squad",
                Value::str(note),
                Vec::new(),
            );
        }
        let mut runner = ClaudeCode {
            permission_mode: a.permission_mode.clone(),
            settings,
            timeout_minutes: a.timeout_minutes,
            drop_env: a.drop_env.clone(),
            env,
            notes,
            effort: env::var("SQUAD_EFFORT").ok(),
            log: run.join("claude.log"),
            jail,
            readonly: None,
        };
        let spec = AgentSpec {
            work_item_id: format!("{}/{}", self.p, self.key),
            prompt,
            model: env::var("SQUAD_MODEL").ok(),
        };
        let ws = Workspace {
            id: wt.to_string_lossy().into_owned(),
            env: Vec::new(),
        };
        let (t0, mut text, mut usage, mut noted) =
            (wall_now(), String::new(), Usage::default(), Ok(()));
        let resume = self.resume.as_ref().map(|(sid, _)| sid.as_str());
        let before = agent::tree_state(wt);
        let began = Instant::now();
        self.tel.borrow_mut().setup_end();
        let exit = runner.run(&spec, &ws, resume, &mut |e| match e {
            AgentEvent::Started { session } => {
                noted = self.record(
                    None,
                    vec![
                        ("agent_session", Value::str(&session)),
                        ("agent_worktree", Value::str(&ws.id)),
                    ],
                )
            }
            AgentEvent::Text(t) => text = t,
            AgentEvent::Cost(u) => usage = u,
            AgentEvent::Progress { .. } => {}
        });
        self.tel.borrow_mut().agent_initial(began, &text);
        noted?;
        let exit = exit?;
        let cost = agent::cost_record((wall_now() - t0) / 60.0, &usage);
        fs::write(run.join("cost.json"), dumps(&cost, Some(1)))
            .map_err(|e| format!("cost.json: {e}"))?;
        self.record(None, vec![("cost", cost)])?;
        let idle = before.is_some() && agent::tree_state(wt) == before;
        if exit.exit != 0 && agent::limit_hit(&text) && idle {
            let attempt = fence::read(
                &self.engine.store,
                &format!("{}/workers/{}.json", self.p, self.key),
            )
            .get("attempt")
            .and_then(Value::as_f64)
            .unwrap_or(1.0) as u32;
            let hold = self
                .engine
                .config(self.p)
                .map_err(|e| e.to_string())?
                .limits
                .usage_limit_hold_seconds;
            let until = iso(agent::limit_until(
                &text,
                wall_now(),
                attempt,
                hold,
                &agent::zone_offset,
            ));
            return Ok((
                "queued",
                vec![
                    ("hold", Value::str("limit")),
                    ("until", Value::str(&until)),
                    ("prior_status", Value::str("queued")),
                    ("queued_at", Value::str(&iso(t0))),
                    ("agent_session", Value::Null),
                    ("agent_worktree", Value::Null),
                    (
                        "reason",
                        Value::Str(format!(
                            "the usage limit before any work; it starts again after {until}"
                        )),
                    ),
                ],
            ));
        }
        if exit.exit != 0 {
            self.record(None, vec![("agent_session", Value::Null)])?;
            return Err(format!("claude {}", ended(Some(exit.exit))));
        }
        if let Some(end) = self.ask_denials(&text, card, cfg, run)? {
            return Ok(end);
        }

        git(wt, &["add", "-A"])?;
        if let Some(var) = leaked(wt, &runner.env)? {
            return Err(format!("the worker wrote a secret ({var}) into the change"));
        }
        let judge = || {
            let began = Instant::now();
            let mut judged = self.judge(src, wt, run, test_command, &test, checks.as_ref())?;
            self.tel.borrow_mut().checks_done(began);
            let began = Instant::now();
            self.strict(src, wt, run, card, cfg, &mut judged)?;
            self.tel.borrow_mut().add(telemetry::DIFF_GATES, began);
            Ok::<Judged, String>(judged)
        };
        let mut judged = judge()?;
        let mut summary = summary_block(&text);
        let (mut rounds, mut spent) = (0u32, usage.clone());
        while rounds < cfg.test_fix_rounds {
            let Some(message) = judged.red.take() else {
                break;
            };
            let fix = AgentSpec {
                prompt: match cfg.ship_sections {
                    true => format!("{message} {}", card_prompt::SUMMARY_ASK),
                    false => message,
                },
                ..spec.clone()
            };
            let mut more = Usage::default();
            let mut said = String::new();
            let began = Instant::now();
            let again = runner.run(&fix, &ws, Some(&exit.session), &mut |e| match e {
                AgentEvent::Cost(u) => more = u,
                AgentEvent::Text(t) => said = t,
                _ => {}
            });
            self.tel.borrow_mut().agent_retry(began, &said);
            summary = summary_block(&said).or(summary);
            spent = Usage {
                tokens_in: spent.tokens_in + more.tokens_in,
                tokens_out: spent.tokens_out + more.tokens_out,
                cache_read: spent.cache_read + more.cache_read,
                cache_write: spent.cache_write + more.cache_write,
            };
            if !again.is_ok_and(|x| x.exit == 0) {
                break;
            }
            rounds += 1;
            git(wt, &["add", "-A"])?;
            if let Some(var) = leaked(wt, &runner.env)? {
                return Err(format!("the worker wrote a secret ({var}) into the change"));
            }
            judged = judge()?;
        }
        let mut fields = Vec::new();
        if cfg.test_fix_rounds > 0 {
            fields.push(("fix_rounds", Value::int(rounds.into())));
        }
        if spent != usage {
            let cost = agent::cost_record((wall_now() - t0) / 60.0, &spent);
            fs::write(run.join("cost.json"), dumps(&cost, Some(1)))
                .map_err(|e| format!("cost.json: {e}"))?;
            fields.push(("cost", cost));
        }
        if !fields.is_empty() {
            self.record(None, fields)?;
        }
        let changed = git(wt, &["diff", "--cached", "--quiet"]).is_err();
        let change = match changed {
            true => criterion("change", "MET", "the worker changed files"),
            false => criterion("change", "UNMET", "the worker changed no file"),
        };
        let mut criteria = vec![change];
        criteria.append(&mut judged.criteria);
        let mut verdict = self.verdict(criteria, judged.unverified);
        self.tel.borrow_mut().judged(&verdict);
        if cfg.test_fix_rounds > 0 {
            verdict.set("fix_rounds", Value::int(rounds.into()));
        }
        if changed {
            git(wt, &["commit", "-q", "-m", title]).map_err(|e| {
                format!(
                    "git commit failed; the change stays in {}: {e}",
                    wt.display()
                )
            })?;
        }
        fs::write(run.join("verdict.json"), dumps(&verdict, Some(1)))
            .map_err(|e| format!("verdict.json: {e}"))?;
        match by_verdict(&verdict, "") {
            Some(("verified", _)) => {}
            Some((end, why)) => return Ok((end, vec![("reason", Value::Str(why))])),
            None => return Err("the verdict has no overall".into()),
        }
        let scored = (cfg.ship_merge || cfg.ship_review).then(|| {
            let (lines, files) = changed_size(wt);
            let scored = risk_by_code(&verdict, lines, files);
            self.tel.borrow_mut().scored(&verdict, scored.0);
            scored
        });
        let risk = scored.clone().filter(|_| cfg.ship_merge);
        let review = match (&scored, cfg.ship_review) {
            (Some(scored), true) => {
                self.review(src, wt, run, card, &runner, &spec, &ws, scored, rounds)?
            }
            _ => None,
        };
        let began = Instant::now();
        let sections = cfg.ship_sections.then(|| {
            let stat = git(wt, &["show", "--stat", "--format=", "HEAD"]).unwrap_or_default();
            pr_sections(&Pr {
                card,
                key: format!("{}/{}", self.p, self.key),
                task: &self.task,
                verdict: &verdict,
                summary: summary.as_deref(),
                stat: &last_lines(&stat, TAIL_LINES),
                rounds,
                risk: risk.as_ref().map(|r| r.1.as_str()),
            })
        });
        let mut body = match (sections, test.as_str()) {
            (Some(b), _) => b,
            (None, "") => format!(
                "{}\nOpened by squad's built-in pipeline; no test command ran.",
                card.body
            ),
            (None, t) => format!(
                "{}\nOpened by squad's built-in pipeline after `{t}` passed.",
                card.body
            ),
        };
        if let Some(block) = &review {
            body = format!("{body}\n\n{block}\n");
        }
        let end = self.ship(wt, branch, title, &body, run, risk.map(|r| (r, verdict)));
        self.tel.borrow_mut().add(telemetry::PUBLISH, began);
        end
    }

    fn strict(
        &self,
        src: &Path,
        wt: &Path,
        run: &Path,
        card: &Card,
        cfg: &squad_core::config::Config,
        judged: &mut Judged,
    ) -> Result<(), String> {
        if !cfg.test_diff_gates && !cfg.test_red_green {
            return Ok(());
        }
        let base = evidence::base_of(src, wt)?;
        let patch = git(
            wt,
            &[
                "-c",
                "core.quotepath=off",
                "diff",
                "-U0",
                "--no-color",
                "--no-ext-diff",
                "--no-renames",
                &base,
            ],
        )?;
        let diffs = strict::parse_diff(&patch);
        if cfg.test_diff_gates {
            let touches: Vec<String> = card
                .get("touches")
                .unwrap_or("")
                .split(',')
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            let allow = strict::Allow {
                touches: &touches,
                removes: card_flag(card, "removes"),
            };
            let found = strict::gates(&diffs, &allow);
            match found.is_empty() {
                true => judged.criteria.push(criterion(
                    "gate:diff",
                    "MET",
                    "no new suppression, no tool config change, no removed assertion",
                )),
                false => {
                    self.tel.borrow_mut().gate_failures.extend(found.clone());
                    judged
                        .criteria
                        .push(criterion("gate:diff", "UNMET", &found.join("\n")));
                    more_red(judged, strict::gate_message(&found));
                }
            }
        }
        let unmet = judged
            .criteria
            .iter()
            .any(|c| c.get("status").and_then(Value::as_str) == Some("UNMET"));
        if !cfg.test_red_green || unmet {
            return Ok(());
        }
        let files = strict::test_files(&diffs);
        let refactor = ["category", "kind"]
            .iter()
            .any(|k| card.get(k) == Some("refactor"));
        let template = match (card_repo(card, cfg), files.is_empty() || refactor) {
            (Some(repo), false) => self.test_files_command(&repo)?,
            _ => None,
        };
        let on_base = |cmd: &str| strict::run_on_base(wt, &base, run, &files, cmd);
        match strict::red_green(refactor, &files, template.as_deref(), on_base) {
            strict::RedGreen::Off => {}
            strict::RedGreen::Unverified(why) => {
                judged
                    .criteria
                    .push(criterion("gate:redgreen", "not-verified", &why));
                judged.unverified = Some(match judged.unverified.take() {
                    Some(u) => format!("{u}; {why}"),
                    None => why,
                });
            }
            strict::RedGreen::Red(why) => judged.criteria.push(criterion(
                "gate:redgreen",
                "MET",
                &format!("the new tests fail on the base commit: {why}"),
            )),
            strict::RedGreen::Passes(cmd) => {
                let message = strict::passes_on_base(&files, &cmd);
                let names = files.join(", ");
                self.tel.borrow_mut().gate_failures.push(format!(
                    "gate:redgreen: the new tests pass on the base commit: {names}"
                ));
                judged
                    .criteria
                    .push(criterion("gate:redgreen", "UNMET", &message));
                more_red(judged, message);
            }
        }
        Ok(())
    }

    fn test_files_command(&self, repo: &str) -> Result<Option<String>, String> {
        let file = evidence::repo_file(self.root, self.p, repo);
        let Ok(text) = fs::read_to_string(&file) else {
            return Ok(None);
        };
        squad_core::config::test_files_command(crate::yaml::node, &text)
            .map_err(|e| e.in_file(file.display().to_string()).to_string())
    }

    #[allow(clippy::too_many_arguments)]
    fn review(
        &self,
        src: &Path,
        wt: &Path,
        run: &Path,
        card: &Card,
        runner: &ClaudeCode,
        spec: &AgentSpec,
        ws: &Workspace,
        scored: &(&str, String),
        rounds: u32,
    ) -> Result<Option<String>, String> {
        let base = evidence::base_of(src, wt);
        let files: Vec<String> = base
            .as_ref()
            .ok()
            .and_then(|b| git(wt, &["diff", "--name-only", b, "HEAD"]).ok())
            .map(|out| out.lines().map(String::from).collect())
            .unwrap_or_default();
        let custom = card_repo(
            card,
            &self.engine.config(self.p).map_err(|e| e.to_string())?,
        )
        .and_then(|repo| {
            let text = fs::read_to_string(evidence::repo_file(self.root, self.p, &repo)).ok()?;
            squad_core::config::merge_rules(crate::yaml::node, &text).ok()?
        })
        .map(|r| r.hold)
        .unwrap_or_default();
        let Some(why) = needs_review(scored, &files, &hold_globs(&custom), rounds) else {
            self.record(None, vec![("review", Value::str("not needed"))])?;
            return Ok(None);
        };
        {
            let mut tel = self.tel.borrow_mut();
            tel.review_triggered = true;
            tel.risk_score += i64::from(scored.0 == "low");
        }
        let began = Instant::now();
        let outcome = base.and_then(|b| {
            let diff = git(wt, &["diff", &format!("{b}..HEAD")])?;
            let card_text = self
                .engine
                .text_of(&format!("{}/cards/{}.md", self.p, self.key));
            let mut reviewer = ClaudeCode {
                permission_mode: "plan".into(),
                settings: runner.settings.clone(),
                timeout_minutes: review::TIMEOUT_MINUTES,
                drop_env: runner.drop_env.clone(),
                env: Vec::new(),
                notes: Vec::new(),
                effort: runner.effort.clone(),
                log: run.join("review.log"),
                jail: runner.jail.clone(),
                readonly: Some(agent::Readonly {
                    tools: review::TOOLS.into(),
                    system_prompt: card_prompt::template_text(&self.engine, self.p, "reviewer.md"),
                    schema: review::SCHEMA.into(),
                }),
            };
            let ask = AgentSpec {
                prompt: review::input(&card_text, &diff),
                ..spec.clone()
            };
            let mut said = String::new();
            let asked = Instant::now();
            let ran = reviewer.run(&ask, ws, None, &mut |e| {
                if let AgentEvent::Text(t) = e {
                    said = t
                }
            });
            self.tel.borrow_mut().call("review", asked, &said);
            let exit = ran?;
            match exit.exit {
                0 => review::findings(&said, &files),
                n => Err(format!("claude {}", ended(Some(n)))),
            }
        });
        {
            let mut tel = self.tel.borrow_mut();
            tel.add(telemetry::AI_REVIEW, began);
            tel.review_issues = outcome.as_ref().map_or(0, |f| f.len() as i64);
        }
        let ran = outcome.as_ref().map_or("failed", |_| "ran");
        self.record(
            None,
            vec![("review", Value::str(ran)), ("review_why", Value::Str(why))],
        )?;
        Ok(Some(review::block(outcome)))
    }

    fn checkout(&self, card: &Card, cfg: &squad_core::config::Config) -> Result<PathBuf, String> {
        let Some(repo) = card_repo(card, cfg).filter(|_| cfg.worktree_repo) else {
            return Ok(self.root.to_path_buf());
        };
        if repo.is_empty() || repo.contains('/') || repo.starts_with('.') {
            return Err(format!("repo {repo:?} is not a plain name"));
        }
        if self.root.file_name().is_some_and(|n| n == repo.as_str()) {
            return Ok(self.root.to_path_buf());
        }
        let dir = self.root.parent().unwrap_or(self.root).join(&repo);
        match dir.join(".git").exists() {
            true => Ok(dir),
            false => Err(format!(
                "repo {repo}: no git checkout at {}; squad looks for a sibling folder of {} named like the repo",
                dir.display(),
                self.root.display()
            )),
        }
    }

    /// The repo file's checks for this card's repo: `Err` is a file that is unusable (the card fails before
    /// the worker starts), the inner `Err` a file that is missing or lists no steps (the card is not-verified).
    fn repo_checks(&self, card: &Card) -> Result<Result<(String, RepoChecks), String>, String> {
        let cfg = self.engine.config(self.p).map_err(|e| e.to_string())?;
        let Some(repo) = card_repo(card, &cfg) else {
            return Err("spec.test.steps: the card names no repo: line".into());
        };
        if repo.is_empty() || repo.contains('/') || repo.starts_with('.') {
            return Err(format!("repo {repo:?} is not a plain name"));
        }
        let file = evidence::repo_file(self.root, self.p, &repo);
        let shown = format!("{STATE_DIR}/{}/repos/{repo}.yaml", self.p);
        let Ok(text) = fs::read_to_string(&file) else {
            return Ok(Err(format!(
                "no {shown}: its `verify:` list names the repo's checks"
            )));
        };
        let checks = evidence::parse_repo(Path::new(&shown), &text)?;
        match checks.steps.is_empty() {
            true => Ok(Err(format!("{shown} lists no `verify:` steps"))),
            false => Ok(Ok((repo, checks))),
        }
    }

    /// Runs what judges the card, once: the test command, or the repo file's steps and control-file gates.
    fn judge(
        &self,
        src: &Path,
        wt: &Path,
        run: &Path,
        command: &[String],
        shown: &str,
        checks: Option<&Result<(String, RepoChecks), String>>,
    ) -> Result<Judged, String> {
        let (repo, checks) = match checks {
            None => {
                let log = run.join("test.log");
                let began = Instant::now();
                let (status, why, exit) = run_test(command, wt, &log);
                if let Some(exit) = exit {
                    self.tel.borrow_mut().check("test", began, exit);
                }
                let red = (status == "UNMET")
                    .then(|| fix_message(shown, &fs::read_to_string(&log).unwrap_or_default()));
                let unverified = (status == "not-verified")
                    .then(|| "test: no spec.test.command in squad.yaml".to_string());
                return Ok(Judged {
                    criteria: vec![criterion("test", status, &why)],
                    red,
                    unverified,
                });
            }
            Some(Err(why)) => {
                return Ok(Judged {
                    criteria: vec![criterion("verify", "not-verified", why)],
                    red: None,
                    unverified: Some(format!("verify: {why}")),
                })
            }
            Some(Ok(found)) => found,
        };
        let base = evidence::base_of(src, wt)?;
        let (failed, _) =
            evidence::control_files(wt, &base, &checks.protected, &checks.immutable, repo, &[])?;
        let logs = run.join("verify");
        fs::create_dir_all(&logs).map_err(|e| format!("{}: {e}", logs.display()))?;
        let (mut criteria, mut red) = (Vec::new(), Vec::new());
        for s in &checks.steps {
            let log = logs.join(format!("{}.log", s.name));
            let began = Instant::now();
            let r = evidence::step(&s.run, wt, &log, s.timeout_s)?;
            self.tel.borrow_mut().check(&s.name, began, r.exit);
            let text = fs::read_to_string(&log).unwrap_or_default();
            if r.exit == 0 {
                criteria.push(criterion(&s.name, "MET", &format!("`{}` exited 0", s.run)));
                continue;
            }
            let how = match r.timed_out {
                true => format!(
                    "timed out after {}s and was killed (exit {TIMED_OUT})",
                    s.timeout_s
                ),
                false => format!("exited {}", r.exit),
            };
            let why = format!("`{}` {how}; its last lines:\n{}", s.run, tail(&text));
            criteria.push(criterion(&s.name, "UNMET", &why));
            red.push((s, how, text));
        }
        for (gate, _, detail) in &failed {
            criteria.push(criterion(&format!("gate:{gate}"), "UNMET", detail));
        }
        let lines = (STEP_BUDGET / red.len().max(1)).saturating_sub(4).max(1);
        let parts: Vec<String> = red
            .iter()
            .map(|(s, how, text)| {
                format!(
                    "Step `{}`: `{}` {how}. Its last {lines} lines:\n{}",
                    s.name,
                    s.run,
                    last_lines(text, lines)
                )
            })
            .collect();
        let red = (!parts.is_empty()).then(|| {
            format!(
                "The repo's checks failed after your change. Only the failed steps are shown.\n\n{}\n\nFix the cause, then stop. Do not commit or push; squad runs all the checks again.",
                parts.join("\n\n")
            )
        });
        Ok(Judged {
            criteria,
            red,
            unverified: None,
        })
    }

    fn verdict(&self, criteria: Vec<Value>, unverified: Option<String>) -> Value {
        let untested = unverified.is_some();
        let unmet = criteria
            .iter()
            .any(|c| c.get("status").and_then(Value::as_str) == Some("UNMET"));
        let overall = match (unmet, untested) {
            (true, _) => "unmet",
            (false, true) => "met-with-unverified",
            (false, false) => "met",
        };
        let not_verified: Vec<Value> = unverified.iter().map(|u| Value::str(u)).collect();
        Value::Obj(vec![
            ("schema".into(), Value::str("squad.verdict/v1")),
            ("task_id".into(), Value::str(&self.task)),
            ("overall".into(), Value::str(overall)),
            ("criteria".into(), Value::Arr(criteria)),
            ("not_verified".into(), Value::Arr(not_verified)),
        ])
    }

    fn ship(
        &self,
        wt: &Path,
        branch: &str,
        title: &str,
        body: &str,
        run: &Path,
        merge: Option<((&str, String), Value)>,
    ) -> Result<End, String> {
        let sha = git(wt, &["rev-parse", "HEAD"])?.trim().to_string();
        let stop = |why: String| Ok(("verified", vec![("reason", Value::Str(why))]));
        let path = env::var_os("PATH").unwrap_or_default();
        // The origin names the forge (as `squad ship` reads it); only an origin that says nothing falls back to PATH.
        let named = origin_of(wt, &path).and_then(|o| cli_at(wt, &path, &o));
        let forge = match named {
            Ok(f) if on_path(f.program()) => f.program(),
            Ok(f) => {
                let prog = f.program();
                return stop(format!(
                    "ship stopped: origin is a {} repo but {prog} is not on PATH; install {prog}, then run the card again",
                    if prog == "gh" { "GitHub" } else { "GitLab" }
                ));
            }
            Err(_) => match ["gh", "glab"].into_iter().find(|n| on_path(n)) {
                Some(f) => f,
                None => return stop(NO_FORGE.to_string()),
            },
        };
        if let Err(e) = git(wt, &["push", "-q", "-u", "origin", branch]) {
            return stop(format!("ship stopped: git push failed: {e}"));
        }
        let args: Vec<&str> = match forge {
            "gh" => vec![
                "pr", "create", "--head", branch, "--title", title, "--body", &body,
            ],
            _ => vec![
                "mr",
                "create",
                "--source-branch",
                branch,
                "--title",
                title,
                "--description",
                &body,
                "--yes",
            ],
        };
        let out = run_out(Command::new(forge).args(&args).current_dir(wt))
            .map_err(|e| format!("ship stopped: {forge} {} {} failed: {e}", args[0], args[1]));
        let url = match out {
            Ok(text) => text
                .split_whitespace()
                .rfind(|w| w.starts_with("http"))
                .map(String::from),
            Err(why) => return stop(why),
        };
        let Some(url) = url else {
            return stop(format!("ship stopped: {forge} printed no pull request URL"));
        };
        let mut shipped = Value::Obj(vec![
            ("schema".into(), Value::str("squad.shipped/v1")),
            ("task_id".into(), Value::str(&self.task)),
            ("branch".into(), Value::str(branch)),
            ("commit".into(), Value::str(&sha)),
            ("ts".into(), Value::str(&iso(wall_now()))),
            ("mr_url".into(), Value::str(&url)),
        ]);
        let mut fields = vec![("mr_url", Value::str(&url))];
        let mut reason = format!("opened {url}");
        if let Some(((level, why), verdict)) = &merge {
            let target = default_branch(wt);
            for (k, v) in [
                ("risk", *level),
                ("risk_why", why.as_str()),
                ("target", target.as_str()),
            ] {
                shipped.set(k, Value::str(v));
            }
            fields.push(("risk", Value::str(level)));
            fields.push(("risk_why", Value::str(why)));
            let overall = verdict.get("overall").and_then(Value::as_str).unwrap_or("");
            let held = match target.is_empty() {
                true => Some("origin has no default branch (no origin/HEAD), so the changed paths are unknown".to_string()),
                false => merge_check(
                    &self.engine,
                    self.root,
                    &Run {
                        p: self.p,
                        run_id: &self.task,
                        overall,
                        commit: &sha,
                        target: &target,
                        dir: run,
                        repo: None,
                        risk: Some(level),
                    },
                    &url,
                    &path,
                ),
            };
            shipped.set(
                "merge_state",
                Value::str(if held.is_none() { "merged" } else { "held" }),
            );
            shipped.set("merge_why", Value::str(held.as_deref().unwrap_or("")));
            reason = match held {
                None => format!("merged {url} by squad rules ({why})"),
                Some(w) => format!("opened {url}, not merged: {w} ({why})"),
            };
        }
        fs::write(run.join("SHIPPED.json"), dumps(&shipped, Some(1)))
            .map_err(|e| format!("SHIPPED.json: {e}"))?;
        fields.push(("reason", Value::Str(reason)));
        Ok(("waits_owner", fields))
    }
}

const MIN_SECRET: usize = 8;
const ALLOW_FILE: &str = "worker-allow.json";
const ONCE_FILE: &str = "allow-once.json";
const DENIED_FILE: &str = "denied.json";

fn asking(id: &str, question: &str, rules: &[String], lines: &[String]) -> End {
    let arr = |a: &[String]| Value::Arr(a.iter().map(|r| Value::str(r)).collect());
    (
        "queued",
        vec![
            ("hold", Value::str("ask")),
            ("ask", Value::str(id)),
            ("ask_rules", arr(rules)),
            ("ask_lines", arr(lines)),
            ("prior_status", Value::str("queued")),
            ("queued_at", Value::str(&iso(wall_now()))),
            (
                "reason",
                Value::Str(format!(
                    "waiting for the owner's answer to {id}: {question}"
                )),
            ),
        ],
    )
}

fn strings(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Arr(a)) => a
            .iter()
            .filter_map(|x| x.as_str().map(String::from))
            .collect(),
        _ => Vec::new(),
    }
}

fn agent_env(
    cfg: &squad_core::config::Config,
    a: &squad_core::config::Agent,
    project: &str,
) -> (Vec<(String, String)>, Vec<String>) {
    let (mut env, mut notes) = (Vec::new(), Vec::new());
    for (var, secret) in &a.env {
        let refs = cfg
            .secrets
            .iter()
            .find(|(name, _)| name == secret)
            .map_or("", |(_, r)| r.as_str());
        match squad_core::config::resolve_secret(refs, &crate::intake::secret_value) {
            Some((_, v)) if v.chars().count() >= MIN_SECRET => env.push((var.clone(), v)),
            Some(_) => notes.push(format!(
                "secret {secret} for {var} is shorter than {MIN_SECRET} characters, so it is not passed to the worker"
            )),
            None => {
                let hint = match squad_core::config::secret_refs(refs)
                    .iter()
                    .find_map(|r| r.strip_prefix("keychain:"))
                {
                    Some(name) => {
                        format!("add it with security add-generic-password -s {name} -a {project} -w")
                    }
                    None => format!(
                        "set {} in the environment squad runs in",
                        refs.trim_start_matches("env:")
                    ),
                };
                notes.push(format!("secret {secret} for {var} did not resolve: {hint}"));
            }
        }
    }
    (env, notes)
}

fn git_bytes(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    match o.status.success() {
        true => Ok(o.stdout),
        false => Err(format!(
            "{}: {}",
            ended(o.status.code()),
            tail(&String::from_utf8_lossy(&o.stderr))
        )),
    }
}

fn has(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn leaked(wt: &Path, env: &[(String, String)]) -> Result<Option<String>, String> {
    if env.is_empty() {
        return Ok(None);
    }
    let unchecked = |e: String| format!("could not check the change for secrets: {e}");
    let mut hay = vec![git_bytes(
        wt,
        &[
            "diff",
            "--cached",
            "--binary",
            "--no-color",
            "--no-ext-diff",
        ],
    )
    .map_err(unchecked)?];
    let names = git_bytes(
        wt,
        &[
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--diff-filter=ACMR",
        ],
    )
    .map_err(unchecked)?;
    for name in names.split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let name = String::from_utf8_lossy(name).into_owned();
        let blob = git_bytes(wt, &["show", &format!(":{name}")]).map_err(unchecked)?;
        hay.push(blob);
    }
    Ok(env
        .iter()
        .find(|(_, v)| {
            agent::forms(v)
                .iter()
                .any(|f| hay.iter().any(|h| has(h, f.as_bytes())))
        })
        .map(|(var, _)| var.clone()))
}

fn card_repo(card: &Card, cfg: &squad_core::config::Config) -> Option<String> {
    match (card.get("repo"), &cfg.repos[..]) {
        (Some(r), _) => Some(r.to_string()),
        (None, [only]) => Some(only.clone()),
        _ => None,
    }
}

fn card_flag(card: &Card, key: &str) -> bool {
    matches!(card.get(key), Some("true" | "yes"))
}

fn more_red(judged: &mut Judged, message: String) {
    judged.red = Some(match judged.red.take() {
        Some(red) => format!("{red}\n\n{message}"),
        None => message,
    });
}

fn changed_size(wt: &Path) -> (u64, u64) {
    let out = git(wt, &["show", "--numstat", "--format=", "HEAD"]).unwrap_or_default();
    out.lines().fold((0, 0), |(lines, files), l| {
        let n: Vec<&str> = l.split('\t').collect();
        let num = |s: &str| s.parse::<u64>().unwrap_or(1_000_000);
        (
            lines + num(n[0]) + n.get(1).map_or(0, |s| num(s)),
            files + 1,
        )
    })
}

fn default_branch(wt: &Path) -> String {
    git(wt, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .and_then(|b| b.trim().strip_prefix("origin/").map(String::from))
        .unwrap_or_default()
}

/// What one pass of the checks found: the criteria, a fix-round message when something is red, and why
/// nothing could be verified.
struct Judged {
    criteria: Vec<Value>,
    red: Option<String>,
    unverified: Option<String>,
}

fn criterion(name: &str, status: &str, why: &str) -> Value {
    Value::Obj(vec![
        ("name".into(), Value::str(name)),
        ("status".into(), Value::str(status)),
        ("why".into(), Value::str(why)),
    ])
}

fn ended(code: Option<i32>) -> String {
    match code {
        Some(n) => format!("exited {n}"),
        None => "was stopped by a signal".into(),
    }
}

fn tail(text: &str) -> String {
    last_lines(text, TAIL_LINES)
}

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.trim_end().lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// What a fix round tells the resumed worker: that the tests failed, the command, the failing tail.
fn fix_message(command: &str, log: &str) -> String {
    format!(
        "The repo's tests failed after your change. Command: `{command}`. The last {FIX_LINES} lines of its output:\n\n{}\n\nFix the cause, then stop. Do not commit or push; squad runs the tests again.",
        last_lines(log, FIX_LINES)
    )
}

/// The owner summary in an agent's final message: the claude JSON `result` of the log, else the raw text.
/// The last marked block wins; an empty block is none.
fn summary_block(log: &str) -> Option<String> {
    let result = review::result_of(log);
    let lines: Vec<&str> = result.lines().collect();
    let at = lines
        .iter()
        .rposition(|l| l.trim() == card_prompt::SUMMARY_BEGIN)?;
    let len = lines[at + 1..]
        .iter()
        .position(|l| l.trim() == card_prompt::SUMMARY_END)?;
    let block = lines[at + 1..at + 1 + len].join("\n");
    (!block.trim().is_empty()).then(|| block.trim().to_string())
}

struct Pr<'a> {
    card: &'a Card,
    key: String,
    task: &'a str,
    verdict: &'a Value,
    summary: Option<&'a str>,
    stat: &'a str,
    rounds: u32,
    risk: Option<&'a str>,
}

/// The pull request body of `spec.ship.body: sections`, assembled from run facts with no model call.
fn pr_sections(pr: &Pr) -> String {
    let field = |k: &str| pr.card.get(k).unwrap_or_default().trim().to_string();
    let why = match pr.summary {
        Some(s) => s.to_string(),
        None => {
            let (title, behaviour) = (field("title"), field("behaviour"));
            format!("{}. {behaviour}", title.trim_end_matches('.'))
                .trim_end_matches([' ', '.'])
                .to_string()
                + "."
        }
    };
    let (mut checks, mut risks) = (Vec::new(), Vec::new());
    if let Some(Value::Arr(cs)) = pr.verdict.get("criteria") {
        for c in cs {
            let g = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or("");
            match (g("name"), g("status")) {
                ("change", _) => {}
                (name, "MET") if name.starts_with("gate:") => {}
                (name, "MET") => {
                    let cmd = g("why").split('`').nth(1).unwrap_or(name);
                    checks.push(format!(
                        "- Run `{cmd}`: expected exit 0 (squad ran it: passed)"
                    ));
                }
                (name, "not-verified") => {
                    risks.push(format!("- Not verified, {name}: {}", g("why")))
                }
                (name, _) => risks.push(format!("- Not met, {name}: {}", g("why"))),
            }
        }
    }
    let named = field("not_verified");
    let named = named.trim_end_matches('.');
    if !named.is_empty() && !named.eq_ignore_ascii_case("nothing named") {
        risks.push(format!("- Not verified, named on the card: {named}"));
    }
    if checks.is_empty() {
        checks.push("- squad ran no check for this change.".to_string());
    }
    let mut out = format!(
        "## What and why\n\n{why}\n\n## How to check\n\n{}\n\n",
        checks.join("\n")
    );
    if !risks.is_empty() {
        out += &format!("## Risks / what to watch\n\n{}\n\n", risks.join("\n"));
    }
    let risk = pr.risk.map_or(String::new(), |r| format!("- Risk: {r}\n"));
    out + &format!(
        "## Details\n\n- Task: `{}`\n- Card: `{}`\n- Fix rounds used: {}\n{risk}- Files changed:\n\n```\n{}\n```\n",
        pr.task, pr.key, pr.rounds, pr.stat
    )
}

fn run_out(cmd: &mut Command) -> Result<String, String> {
    let o = cmd
        .stdin(Stdio::null())
        .output()
        .map_err(|e| e.to_string())?;
    match o.status.success() {
        true => Ok(String::from_utf8_lossy(&o.stdout).into_owned()),
        false => Err(format!(
            "{}: {}",
            ended(o.status.code()),
            tail(&String::from_utf8_lossy(&o.stderr))
        )),
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    run_out(Command::new("git").args(args).current_dir(dir))
}

fn run_test(cmd: &[String], wt: &Path, log: &Path) -> (&'static str, String, Option<i32>) {
    let Some(prog) = cmd.first() else {
        return (
            "not-verified",
            "no spec.test.command in squad.yaml".into(),
            None,
        );
    };
    let shown = cmd.join(" ");
    let prog = match prog.contains('/') {
        true => wt.join(prog),
        false => PathBuf::from(prog),
    };
    let status = File::create(log).and_then(|out| {
        let err = out.try_clone()?;
        Command::new(prog)
            .args(&cmd[1..])
            .current_dir(wt)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err)
            .status()
    });
    let last = tail(&fs::read_to_string(log).unwrap_or_default());
    match status {
        Ok(s) if s.success() => ("MET", format!("`{shown}` exited 0"), Some(0)),
        Ok(s) => (
            "UNMET",
            format!("`{shown}` {}; its last lines:\n{last}", ended(s.code())),
            Some(s.code().unwrap_or(-1)),
        ),
        Err(e) => ("UNMET", format!("`{shown}` did not start: {e}"), Some(-1)),
    }
}

fn on_path(name: &str) -> bool {
    env::var_os("PATH").is_some_and(|path| {
        env::split_paths(&path).any(|d| {
            fs::metadata(d.join(name))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

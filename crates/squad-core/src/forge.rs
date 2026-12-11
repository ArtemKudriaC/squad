use crate::cmds::MERGE_ENDS;
use crate::fence;
use crate::json::{dumps, py_float, Value};
use crate::queue::{after, after_url, k_project, text, Forge, Host, MrStates};
use crate::{iso, Clock, Engine, Store};
use std::collections::HashMap;
use std::io;

pub const FORGE_BUDGET: usize = 60;
pub const BUDGET_WINDOW_SEC: f64 = 3600.0;

pub fn forge_budget(env: Option<String>) -> usize {
    env.and_then(|s| s.trim().parse().ok())
        .unwrap_or(FORGE_BUDGET)
}

pub struct Answered<'a> {
    inner: &'a dyn Forge,
    states: HashMap<String, String>,
}

impl Forge for Answered<'_> {
    fn mr_state(&self, _repo: &str, url: &str) -> Option<String> {
        self.states.get(url).cloned()
    }
    fn mr_states(&self, _asks: &[(String, String)], _limit: usize) -> MrStates {
        MrStates::default()
    }
    fn mr_review(&self, repo: &str, url: &str) -> Option<crate::ports::Review> {
        self.inner.mr_review(repo, url)
    }
    fn shipped_mr(&self, task_id: &str) -> Option<String> {
        self.inner.shipped_mr(task_id)
    }
    fn run_file(&self, task_id: &str, file: &str) -> Value {
        self.inner.run_file(task_id, file)
    }
    fn run_has(&self, task_id: &str, file: &str) -> bool {
        self.inner.run_has(task_id, file)
    }
    fn run_text(&self, task_id: &str, file: &str) -> String {
        self.inner.run_text(task_id, file)
    }
    fn shipped_mr_in(&self, runs: &str, task_id: &str) -> Option<String> {
        self.inner.shipped_mr_in(runs, task_id)
    }
    fn run_file_in(&self, runs: &str, task_id: &str, file: &str) -> Value {
        self.inner.run_file_in(runs, task_id, file)
    }
    fn run_has_in(&self, runs: &str, task_id: &str, file: &str) -> bool {
        self.inner.run_has_in(runs, task_id, file)
    }
    fn run_text_in(&self, runs: &str, task_id: &str, file: &str) -> String {
        self.inner.run_text_in(runs, task_id, file)
    }
}

pub fn answered<'a>(host: &Host<'a>, forge: &'a Answered<'a>) -> Host<'a> {
    Host {
        load: host.load,
        forge,
        launch: host.launch,
        load_max: host.load_max,
        machine: host.machine,
    }
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k)
        .filter(|n| matches!(n, Value::Num(_)))
        .and_then(Value::as_f64)
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn forge_asks(&self, p: &str, forge: &dyn Forge) -> io::Result<Vec<(String, String)>> {
        let workers = self.workers(p)?;
        let mut asks: Vec<(String, String)> = workers
            .iter()
            .filter(|w| {
                let s = text(w, "status");
                (s == "waits_owner" || MERGE_ENDS.contains(&s)) && !text(w, "mr_url").is_empty()
            })
            .map(|w| (text(w, "repo").to_string(), text(w, "mr_url").to_string()))
            .collect();
        let mut keys: Vec<String> = self.queue(p).into_iter().map(|e| e.key).collect();
        keys.extend(
            workers
                .iter()
                .filter(|w| text(w, "status") == "queued")
                .map(|w| text(w, "key").to_string()),
        );
        for key in keys {
            let Some(card) = self.card(p, &key) else {
                continue;
            };
            for k in after(&card) {
                let Ok(w) = self.after_record(p, k) else {
                    continue;
                };
                if text(&w, "status") == "done" {
                    continue;
                }
                if let Some(url) = after_url(&w, &self.in_runs(k_project(p, k), forge)) {
                    asks.push((text(&w, "repo").to_string(), url));
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        asks.retain(|(_, url)| seen.insert(url.clone()));
        Ok(asks)
    }

    pub fn forge_pass<'a>(
        &self,
        p: &str,
        forge: &'a dyn Forge,
        budget: usize,
    ) -> io::Result<(Answered<'a>, Vec<String>)> {
        let mut states = HashMap::new();
        let mut out = Vec::new();
        let asks = self.forge_asks(p, forge)?;
        let now = self.clock.now();
        let file = format!("{p}/forge.json");
        let mut st = fence::read(&self.store, &file);
        let waits = |states| {
            Ok((
                Answered {
                    inner: forge,
                    states,
                },
                Vec::new(),
            ))
        };
        if asks.is_empty() || num(&st, "until").is_some_and(|u| now < u) {
            return waits(states);
        }
        let start = num(&st, "window").filter(|w| now - w < BUDGET_WINDOW_SEC);
        let start = start.unwrap_or_else(|| {
            st.set("window", Value::Num(py_float(now)));
            st.set("sent", Value::Num(py_float(0.0)));
            now
        });
        let sent = num(&st, "sent").unwrap_or(0.0) as usize;
        if sent >= budget {
            let line = format!(
                "forge: budget spent until {}",
                iso(start + BUDGET_WINDOW_SEC)
            );
            if text(&st, "said") == line {
                return waits(states);
            }
            out.push(line.clone());
            st.set("said", Value::Str(line));
        } else {
            let got = forge.mr_states(&asks, budget - sent);
            states.extend(got.states);
            if got.sent == 0 && got.reset.is_none() {
                return waits(states);
            }
            let total = sent + got.sent;
            st.set("sent", Value::Num(py_float(total as f64)));
            if got.sent > 0 {
                out.push(format!(
                    "forge: requests this pass: {}; this hour: {total} of {budget}",
                    got.sent
                ));
            }
            if let Some(reset) = got.reset {
                st.set("until", Value::Num(py_float(reset)));
                out.push(format!(
                    "forge: rate-limited until {}; no forge request before then",
                    iso(reset)
                ));
            }
        }
        self.store.write(&file, dumps(&st, Some(1)).as_bytes())?;
        Ok((
            Answered {
                inner: forge,
                states,
            },
            out,
        ))
    }
}

const TYPES: [&str; 11] = [
    "feat", "fix", "docs", "refactor", "perf", "test", "build", "ci", "chore", "style", "revert",
];
const SLUG_MAX: usize = 48;
const LONG_DASHES: [(char, &str); 2] = [('\u{2014}', ":"), ('\u{2013}', "-")];

fn conventional(title: &str) -> Option<(String, &str)> {
    let t = title.trim_start();
    let n = t
        .find(|c: char| !c.is_ascii_alphabetic())
        .unwrap_or(t.len());
    let (kind, mut rest) = t.split_at(n);
    if rest.starts_with('(') {
        rest = &rest[rest.find(')')? + 1..];
    }
    let rest = rest.strip_prefix('!').unwrap_or(rest).strip_prefix(':')?;
    (n > 0).then_some((kind.to_lowercase(), rest.trim_start()))
}

fn is_key(word: &str) -> bool {
    let Some((head, num)) = word.split_once('-') else {
        return false;
    };
    head.len() > 1
        && head.starts_with(|c: char| c.is_ascii_uppercase())
        && head
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
}

fn slugify(text: &str) -> String {
    let lower: String = text
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c.to_ascii_lowercase(),
            false => '-',
        })
        .collect();
    let words: Vec<&str> = lower.split('-').filter(|w| !w.is_empty()).collect();
    words.join("-")
}

pub fn branch_name(title: &str, fallback: &str) -> String {
    let (kind, subject) = match conventional(title) {
        Some((k, s)) if TYPES.contains(&k.as_str()) => (k, s),
        _ => {
            let t = title.trim_start();
            let (first, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
            match TYPES.contains(&first.to_lowercase().as_str()) {
                true => (first.to_lowercase(), rest),
                false => ("feat".to_string(), title),
            }
        }
    };
    let tokens = subject.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
    let (keys, words): (Vec<&str>, Vec<&str>) = tokens.partition(|w| is_key(w));
    let mut slug = slugify(
        &keys
            .first()
            .into_iter()
            .chain(&words)
            .copied()
            .collect::<Vec<_>>()
            .join(" "),
    );
    if slug.len() > SLUG_MAX {
        let cut = &slug[..SLUG_MAX];
        slug = cut
            .rsplit_once('-')
            .map_or(cut, |(head, _)| head)
            .to_string();
    }
    match slug.is_empty() {
        true => format!("{kind}/{}", fallback.to_lowercase()),
        false => format!("{kind}/{slug}"),
    }
}

pub fn section(text: &str, name: &str) -> String {
    let head = format!("## {name}");
    let mut lines = text.lines().skip_while(|l| l.trim_end() != head).skip(1);
    let body: Vec<&str> = lines
        .by_ref()
        .take_while(|l| !l.starts_with("## "))
        .collect();
    body.join("\n").trim().to_string()
}

fn mentions_quoted(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let after_word = i > 0 && (word(chars[i - 1]) || chars[i - 1] == '`');
        if chars[i] == '@' && !after_word {
            let run = chars[i + 1..]
                .iter()
                .take_while(|&&c| word(c) || ".-/".contains(c))
                .count();
            if let Some(last) = chars[i + 1..i + 1 + run].iter().rposition(|&c| word(c)) {
                out.push('`');
                out.extend(&chars[i..i + 2 + last]);
                out.push('`');
                i += 2 + last;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn command_shaped(line: &str) -> bool {
    let Some(rest) = line.trim_start().strip_prefix('/') else {
        return false;
    };
    let word = rest
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(rest.len());
    word == 0 || !rest[word..].starts_with('/')
}

fn inert(text: &str) -> String {
    let mut fenced = false;
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let fence = line.starts_with("```");
            let code = fenced || fence;
            fenced ^= fence;
            let line = match code {
                true => line.to_string(),
                false => mentions_quoted(line),
            };
            let indent = line.len() - line.trim_start().len();
            match command_shaped(&line) {
                true => format!("{}\\{}", &line[..indent], &line[indent..]),
                false => line,
            }
        })
        .collect();
    LONG_DASHES
        .iter()
        .fold(lines.join("\n"), |s, (dash, to)| s.replace(*dash, to))
}

pub struct Shipment<'a> {
    pub state: &'a str,
    pub run: &'a str,
    pub card: &'a str,
    pub verdict: &'a Value,
    pub stat: &'a str,
}

pub fn ship_title(state: &str, card_title: &str) -> String {
    let own = section(state, "title");
    let first = own.lines().next().unwrap_or("").trim();
    inert(if first.is_empty() { card_title } else { first })
}

pub fn describe(s: &Shipment) -> String {
    let requirement = section(s.state, "requirement");
    let why = [section(s.state, "why"), requirement]
        .into_iter()
        .find(|t| !t.is_empty())
        .unwrap_or_else(|| "(no requirement recorded)".into());
    let mut how = section(s.state, "how_to_check");
    let command = section(s.state, "check");
    let command = command
        .lines()
        .find_map(|l| l.strip_prefix("command:"))
        .map(str::trim)
        .unwrap_or("");
    if !command.is_empty() && !how.contains(command) {
        how.push_str(&format!("\n\nRun `{command}` and expect exit 0."));
    }
    if how.trim().is_empty() {
        how = "Run the project's test suite and expect all tests to pass.".into();
    }
    let risk = section(s.state, "risk");
    let risk = risk.split_whitespace().collect::<Vec<_>>().join(" ");
    let level = risk
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("")
        .to_lowercase();
    let reason = risk[level.len()..]
        .trim_start_matches(|c: char| c.is_whitespace() || ":.,;-".contains(c))
        .to_string();
    let reason = if reason.is_empty() {
        "no reason given".into()
    } else {
        reason
    };
    let mut risks = Vec::new();
    let mut meta = vec![
        format!("Run: `{}`", s.run),
        format!("Card: `{}`", s.card),
        format!("Verdict: `{}`", text(s.verdict, "overall")),
    ];
    match level.as_str() {
        "low" => meta.push(format!("Risk: low ({reason})")),
        "medium" | "high" => risks.push(format!("- {level}: {reason}")),
        _ => risks.push("- high: not assessed: the run states no risk".into()),
    }
    if let Some(Value::Arr(notes)) = s.verdict.get("not_verified") {
        for n in notes {
            let n = n.as_str().map_or_else(|| dumps(n, None), String::from);
            risks.push(format!("- Not verified: {n}"));
        }
    }
    let mut details = meta.join(" | ");
    let done = section(s.state, "done_condition");
    if !done.is_empty() {
        details.push_str(&format!("\n\nDone when: {done}"));
    }
    let mut parts = vec![
        format!("## What and why\n\n{why}"),
        format!("## How to check\n\n{how}"),
    ];
    if !risks.is_empty() {
        parts.push(format!("## Risks / what to watch\n\n{}", risks.join("\n")));
    }
    parts.push(format!("## Details\n\n{details}"));
    let mut body = inert(&parts.join("\n\n"));
    if !s.stat.is_empty() {
        body.push_str(&format!("\n\n```\n{}\n```", s.stat));
    }
    body
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_command_shaped_slash_line_is_escaped_whatever_the_fences() {
        for text in [
            "x\n/merge",
            "```a`b\n/merge\n```",
            "```\n  ```\n/merge\n```",
            "    ```\n/merge",
            "```unclosed\n/merge",
            "```\n/merge\n```",
            "\t/approve now",
            "x\n/merge.",
            "/",
        ] {
            let out = super::inert(text);
            let live = out
                .lines()
                .any(|l| l.trim_start().starts_with('/') && super::command_shaped(l));
            assert!(!live, "{text:?} -> {out:?}");
        }
        let path = ["", "srv", "data"].join("/");
        assert_eq!(super::inert(&path), path);
    }

    use super::*;
    use crate::config::{ConfigError, Node};
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    #[derive(Default)]
    struct Mem(RefCell<BTreeMap<String, Vec<u8>>>);

    impl Store for Mem {
        type Lock = ();
        fn lock(&self, _: &str) -> io::Result<()> {
            Ok(())
        }
        fn read(&self, path: &str) -> io::Result<Vec<u8>> {
            self.0
                .borrow()
                .get(path)
                .cloned()
                .ok_or(io::ErrorKind::NotFound.into())
        }
        fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
            self.0.borrow_mut().insert(path.into(), bytes.to_vec());
            Ok(())
        }
        fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
            Ok(self.0.borrow_mut().remove(path))
        }
        fn is_dir(&self, _: &str) -> bool {
            false
        }
        fn list(&self, dir: &str) -> io::Result<Vec<String>> {
            let pre = format!("{dir}/");
            Ok(self
                .0
                .borrow()
                .keys()
                .filter_map(|k| k.strip_prefix(&pre))
                .map(String::from)
                .collect())
        }
    }

    struct At;

    impl Clock for At {
        fn now(&self) -> f64 {
            1_764_700_000.0
        }
    }

    #[derive(Default)]
    struct Merged(RefCell<Vec<String>>);

    impl Forge for Merged {
        fn mr_state(&self, _: &str, url: &str) -> Option<String> {
            self.0.borrow_mut().push(url.into());
            Some("merged".into())
        }
        fn shipped_mr(&self, _: &str) -> Option<String> {
            None
        }
    }

    fn no_yaml(_: &str) -> Result<Node, ConfigError> {
        unreachable!("forge_pass reads no yaml")
    }

    #[test]
    fn a_lone_merged_failed_record_is_asked_and_answered_merged() {
        let e = Engine {
            store: Mem::default(),
            clock: At,
            yaml: no_yaml,
        };
        let url = "https://forge.example/app/pull/134";
        let rec =
            |s: &str, mr: &str| format!(r#"{{"key": "k", "repo": "app", "status": "{s}"{mr}}}"#);
        let with = format!(r#", "mr_url": "{url}""#);
        e.store
            .write("p/workers/k.json", rec("failed", &with).as_bytes())
            .unwrap();
        e.store
            .write("p/workers/bare.json", rec("failed", "").as_bytes())
            .unwrap();
        let forge = Merged::default();

        let (answers, _) = e.forge_pass("p", &forge, 60).unwrap();

        assert_eq!(
            *forge.0.borrow(),
            [url],
            "only the record with an mr_url is sent"
        );
        assert_eq!(answers.mr_state("app", url).as_deref(), Some("merged"));
    }
}

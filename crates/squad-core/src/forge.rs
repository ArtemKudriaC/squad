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

#[cfg(test)]
mod tests {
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

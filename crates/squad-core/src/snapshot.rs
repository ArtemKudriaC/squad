//! The per-project parts of `squad snapshot`: cards and the queue in start order. They only read.

use crate::json::Value;
use crate::queue::start_order;
use crate::{Clock, Engine, Store};

impl<S: Store, C: Clock> Engine<S, C> {
    /// The project's live cards (`<p>/cards/<key>.md`), by key: `{key, path, fields}`. The body is left out to keep the
    /// snapshot small; `squad card show` reads one card whole.
    pub fn cards_list(&self, p: &str) -> Vec<Value> {
        let mut keys: Vec<String> = self
            .store
            .list(&format!("{p}/cards"))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|f| f.strip_suffix(".md").map(String::from))
            .collect();
        keys.sort();
        keys.into_iter()
            .filter_map(|key| {
                let card = self.card(p, &key)?;
                let fields = card
                    .meta
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::str(v)))
                    .collect();
                Some(Value::Obj(vec![
                    ("key".into(), Value::str(&key)),
                    ("path".into(), Value::str(&format!("{p}/cards/{key}.md"))),
                    ("fields".into(), Value::Obj(fields)),
                ]))
            })
            .collect()
    }

    /// The project's queue in the order the tick starts it, each entry with its 1-based `position`.
    pub fn queue_in_order(&self, p: &str) -> Vec<Value> {
        let mut q = self.queue(p);
        start_order(&mut q);
        q.iter()
            .enumerate()
            .map(|(n, e)| {
                let mut v = e.value();
                v.set("position", Value::int(n as i64 + 1));
                v
            })
            .collect()
    }
}

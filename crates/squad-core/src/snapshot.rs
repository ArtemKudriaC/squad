//! The per-project parts of `squad snapshot`: cards and the queue in start order. They only read.

use crate::json::Value;
use crate::queue::start_order;
use crate::{Clock, Engine, Store};

const LONG_FIELD: usize = 300;

impl<S: Store, C: Clock> Engine<S, C> {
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
                let (long, fields): (Vec<_>, Vec<_>) = card
                    .meta
                    .iter()
                    .partition(|(k, v)| k != "title" && v.chars().count() > LONG_FIELD);
                let mut row = Value::Obj(vec![
                    ("key".into(), Value::str(&key)),
                    ("path".into(), Value::str(&format!("{p}/cards/{key}.md"))),
                    (
                        "fields".into(),
                        Value::Obj(
                            fields
                                .iter()
                                .map(|(k, v)| (k.clone(), Value::str(v)))
                                .collect(),
                        ),
                    ),
                ]);
                if !long.is_empty() {
                    let names = long.iter().map(|(k, _)| Value::str(k)).collect();
                    row.set("long", Value::Arr(names));
                }
                Some(row)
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

#[derive(Clone, Debug, PartialEq)]
pub struct Card {
    pub meta: Vec<(String, String)>,
    pub body: String,
}

pub const KEYS: [&str; 13] = [
    "title",
    "repo",
    "after",
    "touches",
    "tests",
    "behaviour",
    "untouched",
    "evidence",
    "not_verified",
    "priority",
    "base",
    "effort",
    "jira",
];

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

impl Card {
    pub fn parse(text: &str) -> Option<Card> {
        let rest = text.strip_prefix("---\n")?;
        let end = rest.find("\n---\n")?;
        let mut meta: Vec<(String, String)> = Vec::new();
        for line in rest[..end].lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let (k, v) = (k.trim().to_string(), v.trim().to_string());
            match meta.iter_mut().find(|(have, _)| *have == k) {
                Some(slot) => slot.1 = v,
                None => meta.push((k, v)),
            }
        }
        Some(Card {
            meta,
            body: rest[end + 5..].to_string(),
        })
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.meta
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

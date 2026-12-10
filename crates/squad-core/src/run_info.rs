use crate::fence;
use crate::json::{parse, Value};
use crate::{Clock, Engine, Store};
use std::path::{Component, Path, PathBuf};

fn read(files: &impl Store, rel: &str) -> String {
    files
        .read(rel)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

fn obj(files: &impl Store, rel: &str) -> Value {
    match parse(&read(files, rel)) {
        Ok(v @ Value::Obj(_)) => v,
        _ => Value::Obj(Vec::new()),
    }
}

fn text_or_null(s: &str) -> Value {
    match s.trim() {
        "" => Value::Null,
        t => Value::str(t),
    }
}

fn field(v: &Value, k: &str) -> Value {
    match v.get(k) {
        Some(Value::Str(s)) => text_or_null(s),
        _ => Value::Null,
    }
}

fn list(v: &Value, k: &str) -> Value {
    match v.get(k) {
        Some(a @ Value::Arr(_)) => a.clone(),
        _ => Value::Null,
    }
}

fn first(a: Value, b: Value) -> Value {
    match a {
        Value::Null => b,
        a => a,
    }
}

const SHOT_DEPTH: usize = 3;

fn folder_name(task: &str) -> bool {
    !task.is_empty() && !matches!(task, "." | "..") && !task.contains(['/', '\\', '\0'])
}

fn section(text: &str, name: &str) -> String {
    let head = format!("## {name}");
    let (mut fenced, mut body) = (false, Vec::new());
    for l in text.lines().skip_while(|l| l.trim_end() != head).skip(1) {
        if !fenced && l.starts_with("## ") {
            break;
        }
        fenced ^= l.trim_start().starts_with("```");
        body.push(l);
    }
    body.join("\n").trim().to_string()
}

fn worktree_line(state: &str) -> Option<String> {
    let first = section(state, "worktree");
    let line = first.lines().next()?.trim().trim_matches('`').trim();
    (!line.is_empty() && !line.contains('`')).then(|| line.to_string())
}

fn tidy(path: &Path) -> String {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            c => out.push(c),
        }
    }
    out.display().to_string()
}

fn files_under(files: &impl Store, rel: &str, depth: usize, out: &mut Vec<String>) {
    for name in files.list(rel).unwrap_or_default() {
        let child = format!("{rel}/{name}");
        match files.is_dir(&child) {
            true if depth > 0 => files_under(files, &child, depth - 1, out),
            true => {}
            false => out.push(child),
        }
    }
}

impl<S: Store, C: Clock> Engine<S, C> {
    pub fn run_info(
        &self,
        p: &str,
        key: &str,
        root: &Path,
        files: &impl Store,
    ) -> Result<Value, String> {
        if self.store.read(&format!("{p}/cards/{key}.md")).is_err() {
            return Err(format!("{p}/{key}: no card"));
        }
        let w = fence::read(&self.store, &format!("{p}/workers/{key}.json"));
        let task = w.get("task_id").and_then(Value::as_str).unwrap_or("");
        if task.is_empty() {
            return Err(format!("{p}/{key}: no run yet"));
        }
        let run = format!("{}/{task}", self.pipeline(p).runs);
        if !folder_name(task) || !files.is_dir(&run) {
            return Err(format!("{p}/{key}: no run folder {run}"));
        }
        let abs = |rel: &str| Value::str(&root.join(rel).display().to_string());
        let verdict = obj(files, &format!("{run}/verdict.json"));
        let shipped = obj(files, &format!("{run}/SHIPPED.json"));
        let state = read(files, &format!("{run}/STATE.md"));
        let worktree = match worktree_line(&state) {
            Some(rel) => Value::str(&tidy(&root.join(rel))),
            None => field(&w, "agent_worktree"),
        };
        let shots = format!("{run}/screenshots");
        let screenshots = files.is_dir(&shots).then(|| {
            let mut found = Vec::new();
            files_under(files, &shots, SHOT_DEPTH, &mut found);
            found.sort();
            Value::Arr(found.iter().map(|f| abs(f)).collect())
        });
        Ok(Value::Obj(vec![
            ("project".into(), Value::str(p)),
            ("key".into(), Value::str(key)),
            ("status".into(), field(&w, "status")),
            ("task_id".into(), Value::str(task)),
            ("run_dir".into(), abs(&run)),
            ("worktree".into(), worktree),
            ("overall".into(), field(&verdict, "overall")),
            ("criteria".into(), list(&verdict, "criteria")),
            ("not_verified".into(), list(&verdict, "not_verified")),
            (
                "mr_url".into(),
                first(field(&shipped, "mr_url"), field(&w, "mr_url")),
            ),
            ("branch".into(), field(&shipped, "branch")),
            ("why".into(), text_or_null(&section(&state, "why"))),
            (
                "how_to_check".into(),
                text_or_null(&section(&state, "how_to_check")),
            ),
            ("screenshots".into(), screenshots.unwrap_or(Value::Null)),
            (
                "session_id".into(),
                first(field(&w, "session"), field(&w, "agent_session")),
            ),
        ]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_plain_folder_name_is_a_run_but_no_path_is() {
        for ok in ["Ab_1", "2026-12-10-app-1", "c1-abc", "a..b"] {
            assert!(folder_name(ok), "{ok}");
        }
        for bad in ["", ".", "..", "../x", "a/b", "a\\b", "a\0b"] {
            assert!(!folder_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn a_heading_inside_a_code_block_does_not_end_the_section() {
        let state =
            "## why\nIt was slow.\n```sh\n## a comment\nmake\n```\nNow fast.\n## risk\nlow\n";
        assert_eq!(
            section(state, "why"),
            "It was slow.\n```sh\n## a comment\nmake\n```\nNow fast."
        );
        assert_eq!(section(state, "risk"), "low");
        assert_eq!(section(state, "title"), "");
    }

    #[test]
    fn the_worktree_line_loses_its_backticks_and_its_dot_dots() {
        assert_eq!(
            worktree_line("## worktree\n`wt/a`\n").as_deref(),
            Some("wt/a")
        );
        assert_eq!(worktree_line("## worktree\n`a` and `b`\n"), None);
        assert_eq!(worktree_line("## worktree\n\n## why\nx\n"), None);
        let root = Path::new("r/home");
        assert_eq!(tidy(&root.join("../.wt/app/t-1")), "r/.wt/app/t-1");
        assert_eq!(tidy(Path::new("abs/./wt")), "abs/wt");
    }
}

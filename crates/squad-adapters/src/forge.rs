use crate::secrets::secret_kinds;
use crate::{wall_now, FileStore, Held, SystemClock, STATE_DIR};
use squad_core::card::Card;
use squad_core::fence::{self, Want};
use squad_core::forge::{branch_name, describe, ship_title, Shipment};
use squad_core::json::{dumps, parse, Value};
use squad_core::ports::{Forge, MergeRequest, MergeRequestSpec, MrState, Review, ReviewComment};
use squad_core::schema::overall_lets_it_ship;
use squad_core::{iso, Engine, Store};
use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

const MEGABYTE: u64 = 1024 * 1024;
const MAX_BYTES: u64 = 5 * MEGABYTE;
const MAX_TOTAL: u64 = 20 * MEGABYTE;
const MAX_FILES: usize = 300;
const KEY_FILES: [&str; 8] = [
    ".npmrc",
    ".netrc",
    ".pypirc",
    "kubeconfig",
    "id_rsa",
    "id_ed25519",
    "id_ecdsa",
    "id_dsa",
];
const KEY_EXTENSIONS: [&str; 8] = [
    "p8",
    "p12",
    "pfx",
    "pem",
    "key",
    "jks",
    "keystore",
    "mobileprovision",
];
const CREDENTIAL_EXTENSIONS: [&str; 7] = ["json", "yaml", "yml", "toml", "ini", "csv", "txt"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gitlab,
    Github,
}

const MAX_PAGES: usize = 10;

pub struct CliForge {
    pub dir: PathBuf,
    pub kind: Kind,
    pub path: OsString,
}

// ponytail: no timeout on git and the forge tools; ceiling: a hung push or forge call holds squad ship until killed.
fn run(
    dir: &Path,
    path: &OsStr,
    prog: &str,
    args: &[&str],
    index: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(prog);
    cmd.args(args)
        .current_dir(dir)
        .env("PATH", path)
        .stdin(Stdio::null());
    if let Some(i) = index {
        cmd.env("GIT_INDEX_FILE", i);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("{prog} did not start: {e}"))?;
    match out.status.success() {
        true => Ok(out.stdout),
        false => Err(format!(
            "{prog} {} failed: {}",
            args.first().unwrap_or(&""),
            no_userinfo(String::from_utf8_lossy(&out.stderr).trim())
        )),
    }
}

fn no_userinfo(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        out.push_str(&rest[..at + 3]);
        rest = &rest[at + 3..];
        let host_end = rest
            .find(|c: char| c == '/' || c.is_whitespace())
            .unwrap_or(rest.len());
        if let Some(user) = rest[..host_end].rfind('@') {
            rest = &rest[user + 1..];
        }
    }
    out + rest
}

fn line(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

impl CliForge {
    fn cli(&self, args: &[&str]) -> Result<String, String> {
        let prog = match self.kind {
            Kind::Gitlab => "glab",
            Kind::Github => "gh",
        };
        run(&self.dir, &self.path, prog, args, None).map(line)
    }

    fn get(&self, host: &str, query: &str) -> Result<Value, String> {
        parse(&self.cli(&["api", "--hostname", host, query])?)
    }

    /// Every page of a list, 100 a page; ponytail: at most `MAX_PAGES` pages (1000 items), the oldest first.
    fn pages(&self, host: &str, query: &str) -> Result<Vec<Value>, String> {
        let sep = if query.contains('?') { '&' } else { '?' };
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let Value::Arr(items) =
                self.get(host, &format!("{query}{sep}per_page=100&page={page}"))?
            else {
                break;
            };
            let n = items.len();
            all.extend(items);
            if n < 100 {
                break;
            }
        }
        Ok(all)
    }

    /// The signed-in forge user, read once per process for a tool and host.
    fn me(&self, host: &str) -> Result<String, String> {
        static ME: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
        let key = format!("{:?}|{:?}|{host}", self.kind, self.path);
        if let Some((_, me)) = ME.lock().unwrap().iter().find(|(k, _)| *k == key) {
            return Ok(me.clone());
        }
        let field = match self.kind {
            Kind::Gitlab => "username",
            Kind::Github => "login",
        };
        let me = self.get(host, "user")?;
        let me = me
            .get(field)
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if me.is_empty() {
            return Err(format!("{host}: the signed-in user is unknown"));
        }
        ME.lock().unwrap().push((key, me.clone()));
        Ok(me)
    }

    /// The ids (`r<n>`) of GitHub review comments whose thread is resolved. ponytail: the first 100 threads.
    fn resolved_threads(
        &self,
        host: &str,
        path: &str,
        number: &str,
    ) -> Result<Vec<String>, String> {
        let (owner, name) = path.split_once('/').unwrap_or((path, ""));
        let query = "query($owner:String!,$name:String!,$number:Int!){repository(owner:$owner,name:$name){\
            pullRequest(number:$number){reviewThreads(first:100){nodes{isResolved comments(first:1){nodes{databaseId}}}}}}}";
        let q = format!("query={query}");
        let (o, n, num) = (
            format!("owner={owner}"),
            format!("name={name}"),
            format!("number={number}"),
        );
        let args = [
            "api",
            "--hostname",
            host,
            "graphql",
            "-f",
            &q,
            "-f",
            &o,
            "-f",
            &n,
            "-F",
            &num,
        ];
        let answer = parse(&self.cli(&args)?)?;
        let nodes = answer
            .get("data")
            .and_then(|d| d.get("repository"))
            .and_then(|d| d.get("pullRequest"))
            .and_then(|d| d.get("reviewThreads"))
            .and_then(|d| d.get("nodes"));
        let Some(Value::Arr(nodes)) = nodes else {
            return Err(format!("{host}: no review threads in the answer"));
        };
        Ok(nodes
            .iter()
            .filter(|t| matches!(t.get("isResolved"), Some(Value::Bool(true))))
            .filter_map(|t| {
                let Some(Value::Arr(first)) = t.get("comments")?.get("nodes") else {
                    return None;
                };
                match first.first()?.get("databaseId") {
                    Some(Value::Num(n)) => Some(format!("r{n}")),
                    _ => None,
                }
            })
            .collect())
    }

    pub fn open_request(&self, origin: &str, branch: &str) -> Option<String> {
        let (host, path) = forge_id(origin);
        let query = match self.kind {
            Kind::Gitlab => format!(
                "projects/{}/merge_requests?source_branch={}&state=opened",
                encode(&path),
                encode(branch)
            ),
            Kind::Github => {
                let owner = path.split('/').next().unwrap_or("");
                format!(
                    "repos/{path}/pulls?head={owner}:{}&state=open",
                    encode(branch)
                )
            }
        };
        let Ok(Value::Arr(found)) = parse(&self.cli(&["api", "--hostname", &host, &query]).ok()?)
        else {
            return None;
        };
        found.iter().find_map(|m| {
            ["web_url", "html_url"]
                .iter()
                .find_map(|k| m.get(k).and_then(Value::as_str))
                .filter(|u| !u.is_empty())
                .map(String::from)
        })
    }
}

const CI_PAGE: usize = 100;

impl CliForge {
    pub fn checks(&self, origin: &str, sha: &str) -> Option<Vec<(String, String)>> {
        let (host, path) = forge_id(origin);
        let rows = |v: Option<&Value>, total: Option<&Value>| match v {
            Some(Value::Arr(a))
                if a.len() < CI_PAGE
                    && total.and_then(Value::as_f64).unwrap_or(0.0) <= a.len() as f64 =>
            {
                Some(a.clone())
            }
            _ => None,
        };
        let name = |c: &Value, k: &str| c.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match self.kind {
            Kind::Gitlab => {
                let query = format!(
                    "projects/{}/repository/commits/{sha}/statuses?per_page=100",
                    encode(&path)
                );
                let found = parse(&self.cli(&["api", "--hostname", &host, &query]).ok()?).ok()?;
                let state = |c: &Value| match name(c, "status").as_str() {
                    "success" | "skipped" | "manual" => "green",
                    "failed" | "canceled" if c.get("allow_failure") == Some(&Value::Bool(true)) => {
                        "green"
                    }
                    "failed" | "canceled" => "red",
                    _ => "pending",
                };
                let found = rows(Some(&found), None)?;
                Some(
                    found
                        .iter()
                        .map(|c| (name(c, "name"), state(c).into()))
                        .collect(),
                )
            }
            Kind::Github => {
                let query = format!("repos/{path}/commits/{sha}/check-runs?per_page=100");
                let found = parse(&self.cli(&["api", "--hostname", &host, &query]).ok()?).ok()?;
                let state = |c: &Value| match (
                    name(c, "status").as_str(),
                    name(c, "conclusion").as_str(),
                ) {
                    (s, _) if s != "completed" => "pending",
                    (_, "success" | "neutral" | "skipped") => "green",
                    _ => "red",
                };
                let query = format!("repos/{path}/commits/{sha}/status");
                let legacy = parse(&self.cli(&["api", "--hostname", &host, &query]).ok()?).ok()?;
                let old = |c: &Value| match name(c, "state").as_str() {
                    "success" => "green",
                    "pending" => "pending",
                    _ => "red",
                };
                let runs = rows(found.get("check_runs"), found.get("total_count"))?;
                let statuses = rows(legacy.get("statuses"), legacy.get("total_count"))?;
                let mut out: Vec<(String, String)> = runs
                    .iter()
                    .map(|c| (name(c, "name"), state(c).into()))
                    .collect();
                out.extend(statuses.iter().map(|c| (name(c, "context"), old(c).into())));
                Some(out)
            }
        }
    }

    pub fn merge(&self, url: &str, sha: &str) -> Result<(), String> {
        let args = match self.kind {
            Kind::Gitlab => vec!["mr", "merge", url, "--squash", "--yes", "--sha", sha],
            Kind::Github => vec![
                "pr",
                "merge",
                url,
                "--rebase",
                "--delete-branch",
                "--match-head-commit",
                sha,
            ],
        };
        self.cli(&args).map(|_| ())
    }
}

impl Forge for CliForge {
    fn open_merge_request(&self, spec: &MergeRequestSpec) -> Result<MergeRequest, String> {
        let (branch, title, body) = (&spec.branch, &spec.title, &spec.body);
        let (mut args, target): (Vec<&str>, &str) = match self.kind {
            Kind::Gitlab => (
                vec![
                    "mr",
                    "create",
                    "--source-branch",
                    branch,
                    "--title",
                    title,
                    "--description",
                    body,
                    "--remove-source-branch",
                    "--yes",
                ],
                "--target-branch",
            ),
            Kind::Github => (
                vec![
                    "pr", "create", "--head", branch, "--title", title, "--body", body,
                ],
                "--base",
            ),
        };
        if !spec.target.is_empty() {
            args.extend([target, &spec.target]);
        }
        let out = self.cli(&args)?;
        let url = out
            .split_whitespace()
            .rfind(|w| w.starts_with("https://") || w.starts_with("http://"))
            .ok_or_else(|| format!("{} {} printed no URL: {out}", args[0], args[1]))?;
        let number = url.rsplit('/').next().and_then(|n| n.parse().ok());
        Ok(MergeRequest {
            url: url.to_string(),
            number: number.unwrap_or(0),
        })
    }

    fn review(&self, _repo: &str, url: &str) -> Result<Review, String> {
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let sub = |v: &Value, k: &str, f: &str| v.get(k).map(|o| s(o, f)).unwrap_or_default();
        let id = |v: &Value, tag: &str| match v.get("id") {
            Some(Value::Num(n)) => format!("{tag}{n}"),
            _ => String::new(),
        };
        let line = |v: &Value| {
            v.get("line")
                .or(v.get("new_line"))
                .and_then(Value::as_f64)
                .unwrap_or(0.0) as u64
        };
        match self.kind {
            Kind::Gitlab => {
                let (host, path, number) = merge_request_of(url)?;
                let me = self.me(&host)?;
                let mr = format!("projects/{}/merge_requests/{number}", encode(&path));
                let description = s(&self.get(&host, &mr)?, "description");
                // a Developer or better counts (access level 30); asked once per author, any failure drops the note
                let mut access: Vec<(String, bool)> = Vec::new();
                let mut comments = Vec::new();
                for n in self.pages(&host, &format!("{mr}/notes?sort=asc"))? {
                    if matches!(n.get("system"), Some(Value::Bool(true))) {
                        continue;
                    }
                    let who = n.get("author").cloned().unwrap_or(Value::Null);
                    let name = s(&who, "username");
                    let bot = matches!(who.get("bot"), Some(Value::Bool(true)))
                        || name.ends_with("_bot")
                        || name.contains("_bot_");
                    if bot || name == me {
                        continue;
                    }
                    let user = match who.get("id") {
                        Some(Value::Num(u)) => format!("{u}"),
                        _ => continue,
                    };
                    let member = match access.iter().find(|(k, _)| *k == user) {
                        Some((_, m)) => *m,
                        None => {
                            let q = format!("projects/{}/members/all/{user}", encode(&path));
                            let m = self.get(&host, &q).is_ok_and(|v| {
                                v.get("access_level").and_then(Value::as_f64).unwrap_or(0.0) >= 30.0
                            });
                            access.push((user, m));
                            m
                        }
                    };
                    if !member {
                        continue;
                    }
                    let pos = n.get("position").cloned().unwrap_or(Value::Null);
                    comments.push(ReviewComment {
                        id: id(&n, "n"),
                        author: sub(&n, "author", "username"),
                        body: s(&n, "body"),
                        path: s(&pos, "new_path"),
                        line: line(&pos),
                        at: s(&n, "created_at"),
                        resolved: matches!(n.get("resolved"), Some(Value::Bool(true))),
                    });
                }
                Ok(Review::new(description, comments))
            }
            Kind::Github => {
                let (host, path, number) = merge_request_of(url)?;
                let me = self.me(&host)?;
                let rest = path.split('/').map(encode).collect::<Vec<_>>().join("/");
                let pull = format!("repos/{rest}/pulls/{number}");
                let description = s(&self.get(&host, &pull)?, "body");
                let resolved = self.resolved_threads(&host, &path, &number)?;
                // Only a collaborator's own words count: not a bot, not the signed-in user (the lead's replies),
                // and not a reply inside a thread.
                let counts = |c: &Value| {
                    let who = c.get("user").cloned().unwrap_or(Value::Null);
                    let login = s(&who, "login");
                    ["OWNER", "MEMBER", "COLLABORATOR"]
                        .contains(&s(c, "author_association").as_str())
                        && s(&who, "type") != "Bot"
                        && !login.ends_with("[bot]")
                        && login != me
                        && matches!(c.get("in_reply_to_id"), None | Some(Value::Null))
                };
                let mut comments = Vec::new();
                for (kind, tag) in [("pulls", "r"), ("issues", "i")] {
                    let query = format!("repos/{rest}/{kind}/{number}/comments");
                    for c in self.pages(&host, &query)?.iter().filter(|c| counts(c)) {
                        let id = id(c, tag);
                        comments.push(ReviewComment {
                            resolved: resolved.contains(&id),
                            id,
                            author: sub(c, "user", "login"),
                            body: s(c, "body"),
                            path: s(c, "path"),
                            line: line(c),
                            at: s(c, "created_at"),
                        });
                    }
                }
                Ok(Review::new(description, comments))
            }
        }
    }

    fn state(&self, _repo: &str, url: &str) -> Result<MrState, String> {
        let state = match self.kind {
            Kind::Gitlab => {
                let (base, number) = url
                    .split_once("/-/merge_requests/")
                    .ok_or_else(|| format!("{url} is no merge request URL"))?;
                let (host, path) = forge_id(base);
                let query = format!("projects/{}/merge_requests/{number}", encode(&path));
                let answer = parse(&self.cli(&["api", "--hostname", &host, &query])?)?;
                answer
                    .get("state")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string()
            }
            Kind::Github => self.cli(&["pr", "view", url, "--json", "state", "--jq", ".state"])?,
        };
        match state.to_lowercase().as_str() {
            "open" | "opened" => Ok(MrState::Open),
            "merged" => Ok(MrState::Merged),
            "closed" => Ok(MrState::Closed),
            other => Err(format!("{url}: unknown state {other:?}")),
        }
    }
}

/// (host, project path, number) of a pull or merge request URL. The number is the digits after `/pull/`,
/// `/-/merge_requests/` or `/merge_requests/`, followed by nothing, `/`, `?` or `#`; the path keeps its case.
fn merge_request_of(url: &str) -> Result<(String, String, String), String> {
    let url = url.trim();
    let (base, rest) = ["/-/merge_requests/", "/merge_requests/", "/pull/"]
        .iter()
        .find_map(|m| url.split_once(m))
        .ok_or_else(|| format!("{url} is no pull or merge request URL"))?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    if digits == 0 || !rest[digits..].is_empty() && !rest[digits..].starts_with(['/', '?', '#']) {
        return Err(format!("{url}: the request number is not digits"));
    }
    let (host, _) = forge_id(base);
    let tail = base.split_once("://").map_or(base, |(_, t)| t);
    let path = tail.split_once('/').map_or("", |(_, p)| p);
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    // the path becomes part of an API address: no empty segment, no `..`, no query or fragment
    if path
        .split('/')
        .any(|seg| seg.is_empty() || seg.contains("..") || seg.contains(['?', '#']))
    {
        return Err(format!(
            "{url}: the project path is not a plain owner/repo path"
        ));
    }
    Ok((host, path.to_string(), rest[..digits].to_string()))
}

/// Reads a merge request's review with `gh` or `glab` from `dir`, the forge named by the URL.
pub fn review_of(dir: &Path, url: &str) -> Result<Review, String> {
    let kind = match url.contains("/merge_requests/") {
        true => Kind::Gitlab,
        false => Kind::Github,
    };
    let dir = if dir.is_dir() { dir } else { Path::new(".") };
    let path = std::env::var_os("PATH").unwrap_or_default();
    let forge = CliForge {
        dir: dir.to_path_buf(),
        kind,
        path,
    };
    Forge::review(&forge, "", url)
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(
            |b| match b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                true => (b as char).to_string(),
                false => format!("%{b:02X}"),
            },
        )
        .collect()
}

pub(crate) fn forge_id(origin: &str) -> (String, String) {
    let s = origin.trim().to_lowercase();
    let s = s.split_once("://").map_or(s.as_str(), |(_, rest)| rest);
    let s = s.trim_end_matches('/');
    let s = s.strip_suffix(".git").unwrap_or(s);
    let s = match s.split_once('@') {
        Some((user, rest)) if !user.contains('/') => rest,
        _ => s,
    };
    let Some(at) = s.find([':', '/']) else {
        return (s.to_string(), String::new());
    };
    let (host, mut path) = (&s[..at], &s[at + 1..]);
    if s[at..].starts_with(':') {
        let port = path.find(|c: char| !c.is_ascii_digit()).unwrap_or(0);
        if port > 0 && path[port..].starts_with('/') {
            path = &path[port + 1..];
        }
    }
    (host.to_string(), path.to_string())
}

fn secret_file(name: &str) -> bool {
    let base = name.rsplit('/').next().unwrap_or(name).to_lowercase();
    let ext = base.rsplit_once('.');
    let env = match base.strip_prefix(".env") {
        Some(rest) => {
            rest.is_empty()
                || rest.len() > 1
                    && rest.starts_with('.')
                    && !["example", "sample", "template"].contains(&&rest[1..])
        }
        None => base.ends_with(".env") && base != "verify.env",
    };
    let credentials = base == "credentials"
        || matches!(ext, Some(("credentials", e)) if CREDENTIAL_EXTENSIONS.contains(&e));
    let service = base.ends_with(".json")
        && base.match_indices("service").any(|(i, _)| {
            [i + 7, i + 8].iter().any(|&at| {
                base.get(at..)
                    .is_some_and(|rest| rest.starts_with("account"))
            })
        });
    let key = matches!(ext, Some((stem, e)) if !stem.is_empty() && KEY_EXTENSIONS.contains(&e));
    env || credentials || service || key || KEY_FILES.contains(&base.as_str())
}

struct Git<'a> {
    dir: &'a Path,
    path: &'a OsStr,
    index: Option<&'a Path>,
}

impl Git<'_> {
    fn bytes(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        run(self.dir, self.path, "git", args, self.index)
    }
    fn run(&self, args: &[&str]) -> Result<String, String> {
        self.bytes(args).map(line)
    }
    fn blob(&self, sha: &str) -> Result<String, String> {
        let bytes = self.bytes(&["cat-file", "blob", sha])?;
        Ok(bytes
            .into_iter()
            .filter(|b| *b != 0)
            .map(char::from)
            .collect())
    }
}

fn check_contents(g: &Git) -> Result<(), String> {
    let raw = g.bytes(&[
        "diff",
        "--raw",
        "--no-renames",
        "--no-abbrev",
        "-z",
        "--cached",
        "HEAD",
    ])?;
    let raw = String::from_utf8_lossy(&raw);
    let fields: Vec<&str> = raw.split('\0').collect();
    let (mut hits, mut files, mut total) = (Vec::new(), 0usize, 0u64);
    for pair in fields.chunks(2).filter(|p| p.len() == 2) {
        let (meta, name) = (pair[0].split(' ').collect::<Vec<_>>(), pair[1]);
        let [_, mode, old, new, status] = meta[..] else {
            continue;
        };
        if status == "D" {
            continue;
        }
        files += 1;
        if mode == "160000" {
            hits.push(format!(
                "{name} (a nested repository, the forge would get a dead link)"
            ));
            continue;
        }
        if secret_file(name) {
            hits.push(format!("{name} (secret file)"));
        }
        let size: u64 = g.run(&["cat-file", "-s", new])?.parse().unwrap_or(0);
        total += size;
        if size > MAX_BYTES {
            hits.push(format!("{name} ({} MB)", size / MEGABYTE));
            continue;
        }
        let known: HashSet<String> = match status {
            "A" => HashSet::new(),
            _ => g.blob(old)?.split('\n').map(String::from).collect(),
        };
        let text = g.blob(new)?;
        let added: Vec<&str> = text.split('\n').filter(|l| !known.contains(*l)).collect();
        hits.extend(
            secret_kinds(&added.join("\n"))
                .into_iter()
                .map(|k| format!("{name} ({k})")),
        );
    }
    if files > MAX_FILES {
        hits.push(format!("{files} files"));
    }
    if total > MAX_TOTAL {
        hits.push(format!("{} MB in all", total / MEGABYTE));
    }
    hits.sort();
    hits.dedup();
    match hits.is_empty() {
        true => Ok(()),
        false => Err(format!(
            "this must not leave the machine: {}",
            hits.join(", ")
        )),
    }
}

fn staged_tree(wt: &Path, path: &OsStr, run: &Path) -> Result<String, String> {
    let index = run.join("ship.index");
    let g = Git {
        dir: wt,
        path,
        index: Some(&index),
    };
    let tree = g
        .run(&["read-tree", "HEAD"])
        .and_then(|_| g.run(&["add", "-A"]))
        .and_then(|_| g.run(&["write-tree"]))
        .and_then(|tree| check_contents(&g).map(|_| tree));
    let _ = fs::remove_file(&index);
    tree
}

fn kind_of(g: &Git, origin: &str) -> Result<Kind, String> {
    let set = g
        .run(&["config", "--get", "squad.forge"])
        .unwrap_or_default();
    match set.as_str() {
        "gitlab" => Ok(Kind::Gitlab),
        "github" => Ok(Kind::Github),
        "" if forge_id(origin).0.contains("gitlab") => Ok(Kind::Gitlab),
        "" if forge_id(origin).0.contains("github") => Ok(Kind::Github),
        _ => Err(format!(
            "no forge for origin host {}: set `git config squad.forge gitlab` or `github` in the repo",
            forge_id(origin).0
        )),
    }
}

pub(crate) fn origin_of(wt: &Path, path: &OsStr) -> Result<String, String> {
    let g = Git {
        dir: wt,
        path,
        index: None,
    };
    g.run(&["config", "--get", "remote.origin.url"])
        .map_err(|_| "this repo has no origin".to_string())
}

pub(crate) fn cli_at(wt: &Path, path: &OsStr, origin: &str) -> Result<CliForge, String> {
    let g = Git {
        dir: wt,
        path,
        index: None,
    };
    Ok(CliForge {
        dir: wt.to_path_buf(),
        kind: kind_of(&g, origin)?,
        path: path.to_owned(),
    })
}

pub(crate) fn changed(
    wt: &Path,
    path: &OsStr,
    commit: &str,
    target: &str,
) -> Result<Vec<String>, String> {
    let g = Git {
        dir: wt,
        path,
        index: None,
    };
    let mut bases = vec!["HEAD".to_string()];
    if !target.is_empty() {
        let main = format!("refs/remotes/origin/{target}");
        if let Ok(base) = g.run(&["merge-base", commit, &main]) {
            bases.push(base);
        }
    }
    let mut names = Vec::new();
    for base in bases {
        let found = g.run(&["diff", "--name-only", "--no-renames", &base, commit])?;
        names.extend(found.lines().map(String::from));
    }
    names.sort();
    names.dedup();
    Ok(names)
}

fn free_branch(g: &Git, stem: &str) -> Result<String, String> {
    for n in 1.. {
        let name = match n {
            1 => stem.to_string(),
            n => format!("{stem}-{n}"),
        };
        let held = g.run(&[
            "ls-remote",
            "--heads",
            "origin",
            &format!("refs/heads/{name}"),
        ])?;
        if held.is_empty() {
            return Ok(name);
        }
    }
    unreachable!()
}

fn write_json(file: &Path, v: &Value) -> Result<(), String> {
    fs::write(file, dumps(v, Some(1))).map_err(|e| format!("{}: {e}", file.display()))
}

pub fn ship(root: &Path, p: &str, run_id: &str, path: &OsStr) -> Result<String, String> {
    let engine = Engine {
        store: FileStore::new(root.join(STATE_DIR)),
        clock: SystemClock,
        yaml: crate::yaml::node,
    };
    let workers = engine.workers(p).map_err(|e| format!("{p}/workers: {e}"))?;
    let key = workers
        .iter()
        .find(|w| w.get("task_id").and_then(Value::as_str) == Some(run_id))
        .and_then(|w| w.get("key").and_then(Value::as_str))
        .ok_or_else(|| format!("no worker record of {p} names run {run_id}"))?
        .to_string();
    let card = Card::parse(&engine.text_of(&format!("{p}/cards/{key}.md")));
    let card_title = card.as_ref().and_then(|c| c.get("title")).unwrap_or(&key);
    let dir = std::path::absolute(root.join(engine.pipeline(p).runs).join(run_id))
        .map_err(|e| format!("run {run_id}: {e}"))?;
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap_or_default();
    let verdict = parse(&read("verdict.json")).unwrap_or(Value::Null);
    let overall = verdict.get("overall").and_then(Value::as_str).unwrap_or("");
    if !overall_lets_it_ship(overall) {
        return Err(format!(
            "run {run_id} has no passing verdict ({}): squad ships only a passing run",
            if overall.is_empty() { "none" } else { overall }
        ));
    }
    let one_at_a_time = fs::File::open(&dir).and_then(|f| f.lock().map(|_| f));
    let _shipping = one_at_a_time.map_err(|e| format!("{}: {e}", dir.display()))?;
    let shipped_file = dir.join("SHIPPED.json");
    let mut shipped = match parse(&read("SHIPPED.json")) {
        Ok(v @ Value::Obj(_)) => v,
        _ => Value::Obj(Vec::new()),
    };
    let field = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let record = |url: &str| -> Result<String, String> {
        let file = format!("{p}/workers/{key}.json");
        let store = &engine.store;
        let _held = store.lock(&file).map_err(|e| e.to_string())?;
        let mut data = fence::read(store, &file);
        data.set("mr_url", Value::str(url));
        fence::put(
            &Held(store),
            &file,
            data,
            &[("task_id", Want::Is(Value::str(run_id)))],
        )
        .map_err(|e| format!("{url} is open, but the worker record refused it: {e}"))?;
        Ok(url.to_string())
    };
    let url = field(&shipped, "mr_url");
    let wt = dir.join("worktree");
    if !url.is_empty() && !wt.is_dir() {
        return record(&url);
    }
    if !wt.is_dir() {
        return Err(format!("{} is gone", wt.display()));
    }
    let g = Git {
        dir: &wt,
        path,
        index: None,
    };
    let origin = g
        .run(&["config", "--get", "remote.origin.url"])
        .map_err(|_| "this repo has no origin to push to".to_string())?;
    let tree = staged_tree(&wt, path, &dir)?;
    let head = g.run(&["rev-parse", "HEAD"])?;
    if tree == g.run(&["rev-parse", "HEAD^{tree}"])? {
        if !url.is_empty() {
            return record(&url);
        }
        return Err("the worktree holds no change to ship".into());
    }
    let title = ship_title(&read("STATE.md"), card_title);
    let message = format!(
        "{title}\n\nRun {run_id}, verdict {overall}.\n\nRun: {run_id}\nSquad-Card: {p}/{key}"
    );
    let commit = match field(&shipped, "commit") {
        c if c.is_empty() => g.run(&["commit-tree", &tree, "-p", &head, "-m", &message])?,
        c if g.run(&["rev-parse", &format!("{c}^{{tree}}")]).ok() == Some(tree.clone()) => c,
        c if !url.is_empty() => g.run(&["commit-tree", &tree, "-p", &c, "-m", &message])?,
        c => {
            return Err(format!(
            "the worktree changed since commit {c} was shipped, and no merge request holds it yet"
        ))
        }
    };
    if !url.is_empty() {
        if commit != field(&shipped, "commit") {
            let branch = field(&shipped, "branch");
            if branch.is_empty() {
                return Err(format!(
                    "{} names no branch to update",
                    shipped_file.display()
                ));
            }
            g.run(&[
                "push",
                "-q",
                "origin",
                &format!("{commit}:refs/heads/{branch}"),
            ])?;
            shipped.set("commit", Value::str(&commit));
            shipped.set("ts", Value::str(&iso(wall_now())));
            write_json(&shipped_file, &shipped)?;
        }
        return record(&url);
    }
    let kind = kind_of(&g, &origin)?;
    let stat = g.run(&["diff", "--stat", &head, &commit])?;
    let state = read("STATE.md");
    let body = describe(&Shipment {
        state: &state,
        run: run_id,
        card: &format!("{p}/{key}"),
        verdict: &verdict,
        stat: &stat,
    });
    let leaks = secret_kinds(&format!("{title}\n{body}"));
    if !leaks.is_empty() {
        return Err(format!(
            "the merge request text holds a secret: {}",
            leaks.join(", ")
        ));
    }
    let branch = match field(&shipped, "branch") {
        b if b.is_empty() => free_branch(&g, &branch_name(card_title, &key))?,
        b => b,
    };
    let target = g
        .run(&["symbolic-ref", "-q", "--short", "refs/remotes/origin/HEAD"])
        .ok()
        .and_then(|t| t.strip_prefix("origin/").map(String::from))
        .unwrap_or_default();
    for (k, v) in [
        ("schema", "squad.shipped/v1"),
        ("task_id", run_id),
        ("branch", &branch),
        ("commit", &commit),
        ("target", &target),
        ("mr_url", ""),
    ] {
        shipped.set(k, Value::str(v));
    }
    write_json(&shipped_file, &shipped)?;
    g.run(&[
        "push",
        "-q",
        "origin",
        &format!("{commit}:refs/heads/{branch}"),
    ])?;
    let forge = CliForge {
        dir: wt.clone(),
        kind,
        path: path.to_owned(),
    };
    let url = match forge.open_request(&origin, &branch) {
        Some(open) => open,
        None => {
            let spec = MergeRequestSpec {
                repo: card
                    .as_ref()
                    .and_then(|c| c.get("repo"))
                    .unwrap_or(&key)
                    .to_string(),
                branch: branch.clone(),
                target,
                title,
                body,
            };
            forge.open_merge_request(&spec)?.url
        }
    };
    shipped.set("mr_url", Value::str(&url));
    shipped.set("ts", Value::str(&iso(wall_now())));
    write_json(&shipped_file, &shipped)?;
    record(&url)
}

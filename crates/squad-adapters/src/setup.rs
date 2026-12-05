use crate::STATE_DIR;
use squad_core::config::{parse_jobs, Jobs, Machine, Project, Schedule};
use squad_core::slug;
use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

pub struct Choice {
    pub machine: Machine,
    pub apply: bool,
    pub removed: Vec<String>,
}

const BUILT_IN: &str = include_str!("../default-jobs.yaml");

pub enum Answers<'a> {
    File(BTreeMap<String, String>),
    Ask(&'a mut dyn BufRead),
}

pub const KEYS: [&str; 4] = ["name", "projects", "jobs", "apply"];

pub fn answers_file(text: &str, file: &str) -> Result<BTreeMap<String, String>, String> {
    let mut out = BTreeMap::new();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once(':') else {
            return Err(format!("{file}:{}: expected `key: value`", i + 1));
        };
        let k = k.trim();
        if !KEYS.contains(&k) {
            let keys = KEYS.join(", ");
            return Err(format!(
                "{file}:{}: unknown key {k}; the keys are {keys}",
                i + 1
            ));
        }
        if out.insert(k.to_string(), v.trim().to_string()).is_some() {
            return Err(format!("{file}:{}: {k} is set twice", i + 1));
        }
    }
    Ok(out)
}

impl Answers<'_> {
    fn ask<T>(
        &mut self,
        key: &str,
        default: &str,
        check: impl Fn(&str) -> Result<T, String>,
    ) -> Result<T, String> {
        loop {
            let (text, again) = match self {
                Answers::File(map) => (map.get(key).cloned(), false),
                Answers::Ask(input) => {
                    eprint!("{key} [{default}]: ");
                    let mut line = String::new();
                    match input.read_line(&mut line) {
                        Ok(0) | Err(_) => (None, false),
                        Ok(_) => (Some(line.trim().to_string()), true),
                    }
                }
            };
            let text = text.filter(|t| !t.is_empty());
            match check(text.as_deref().unwrap_or(default)) {
                Ok(v) => return Ok(v),
                Err(e) if again => eprintln!("squad: {key}: {e}"),
                Err(e) => return Err(format!("squad: {key}: {e}")),
            }
        }
    }
}

// ponytail: answers split on spaces and commas, so a project path with a space is set in machine.yaml by hand.
fn words(t: &str) -> Vec<&str> {
    t.split([' ', ','])
        .map(|w| w.trim_matches(['[', ']']))
        .filter(|w| !w.is_empty() && *w != "none")
        .collect()
}

pub struct Paths<'a> {
    pub base: &'a Path,
    pub home: &'a Path,
}

impl Paths<'_> {
    pub fn dir(&self, path: &str) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => self.base.join(path),
        }
    }

    fn tilde(&self, dir: &Path) -> String {
        let real = self
            .home
            .canonicalize()
            .unwrap_or_else(|_| self.home.into());
        match dir
            .strip_prefix(self.home)
            .or_else(|_| dir.strip_prefix(&real))
        {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => dir.display().to_string(),
        }
    }

    fn missing(&self, command: &[String], project: &Project) -> Option<PathBuf> {
        let dir = self.dir(&project.path);
        let prog = command
            .iter()
            .find(|w| w.contains('/') && !w.contains('='))?;
        let relative = !prog.starts_with('/') && !prog.starts_with("~/");
        let path = dir.join(prog);
        (relative && !path.exists()).then_some(path)
    }

    fn checkout(&self, project: &Project) -> bool {
        self.dir(&project.path).join(".git").exists()
    }

    fn jobs(&self, p: &Project) -> Result<Option<Jobs>, String> {
        let file = self.dir(&p.path).join(STATE_DIR).join("jobs.yaml");
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let at = file.display().to_string();
        parse_jobs(&text)
            .map(Some)
            .map_err(|e| e.in_file(at).to_string())
    }
}

pub fn here(cwd: &Path) -> Option<&Path> {
    cwd.ancestors()
        .find(|d| d.join(".git").exists() || d.join(STATE_DIR).is_dir())
}

fn bound(jobs: Jobs, project: &str) -> Vec<Schedule> {
    let project = project.to_string();
    jobs.schedules
        .into_iter()
        .map(|s| Schedule {
            project: project.clone(),
            ..s
        })
        .collect()
}

pub fn when(s: &Schedule) -> String {
    match s.every.is_empty() {
        true => format!("at {}", s.at),
        false => format!("every {}", s.every),
    }
}

pub fn choose(
    existing: &Machine,
    fresh: bool,
    host_name: &str,
    here: Option<&Path>,
    paths: &Paths,
    answers: &mut Answers,
) -> Result<Choice, String> {
    let asking = matches!(answers, Answers::Ask(_));
    let built_in = parse_jobs(BUILT_IN).map_err(|e| format!("squad: built-in {e}"))?;
    let name_default = match existing.name.as_str() {
        "" => host_name,
        n => n,
    };
    let name = answers.ask("name", name_default, |t| match slug(t, 61) {
        true => Ok(t.to_string()),
        false => Err(format!("{t} is not a name of a-z, 0-9 and -")),
    })?;
    let had: Vec<String> = existing
        .projects
        .iter()
        .map(|p| format!("{}={}", p.name, p.path))
        .collect();
    let here = here.and_then(|d| {
        let n = d.file_name()?.to_string_lossy().to_lowercase();
        slug(&n, 61).then(|| format!("{n}={}", paths.tilde(d)))
    });
    let checkout = (!built_in.checkout.is_empty() && paths.dir(&built_in.checkout).is_dir())
        .then(|| format!("{}={}", built_in.name, built_in.checkout));
    let projects_default = match (fresh, here.or(checkout)) {
        (false, _) if !had.is_empty() => had.join(" "),
        (true, Some(first)) => first,
        _ => "none".to_string(),
    };
    let (projects, catalog, picks, from_files) = answers.ask("projects", &projects_default, |t| {
        let mut out: Vec<Project> = Vec::new();
        for w in words(t) {
            let Some((name, path)) = w
                .split_once('=')
                .filter(|(n, p)| slug(n, 61) && !p.is_empty())
            else {
                return Err(format!("{w} is not name=path"));
            };
            if out.iter().any(|p| p.name == name) {
                return Err(format!("project {name} is named twice"));
            }
            if !paths.dir(path).is_dir() {
                return Err(format!("project {name}: path {path} does not exist"));
            }
            out.push(Project {
                name: name.into(),
                path: path.into(),
                line: 0,
            });
        }
        let chosen = |n: &str| out.iter().any(|p| p.name == n);
        let (mut jobs, mut picks, mut files): (Vec<Schedule>, Vec<String>, bool) =
            (Vec::new(), Vec::new(), false);
        for p in &out {
            let Some(listed) = paths.jobs(p)? else {
                continue;
            };
            files = true;
            picks.extend(listed.pick.iter().cloned());
            for j in bound(listed, &p.name) {
                if let Some(o) = jobs.iter().find(|o| o.name == j.name) {
                    return Err(format!("job {} is in projects {} and {}", j.name, o.project, p.name));
                }
                jobs.push(j);
            }
        }
        if !files {
            let first = out.first().map_or("", |p| p.name.as_str());
            picks = built_in.pick.clone();
            jobs = bound(built_in.clone(), first);
        }
        let stranded = existing.schedules.iter().find(|s| {
            !s.project.is_empty() && !chosen(&s.project) && !jobs.iter().any(|j| j.name == s.name)
        });
        if let Some(s) = stranded {
            return Err(format!(
                "schedule {} runs in project {}; keep that project or remove the schedule from machine.yaml",
                s.name, s.project
            ));
        }
        Ok((out, jobs, picks, files))
    })?;
    if asking {
        eprintln!("squad setup: the jobs these projects offer:");
        for j in &catalog {
            let cmd = j.command.join(" ");
            eprintln!("  {:<15} {:<12} {cmd}", j.name, when(j));
        }
    }
    let listed = |n: &str| catalog.iter().any(|j| j.name == n);
    let chosen: Vec<&str> = catalog
        .iter()
        .map(|j| j.name.as_str())
        .filter(|n| match fresh {
            true => picks.iter().any(|p| p == n),
            false => existing.schedules.iter().any(|s| s.name == *n),
        })
        .collect();
    let jobs_default = match chosen.is_empty() {
        true => "none".to_string(),
        false => chosen.join(" "),
    };
    let lacking = |picked: &[&str]| -> Vec<(&Schedule, &Project, PathBuf)> {
        catalog
            .iter()
            .filter(|j| picked.contains(&j.name.as_str()))
            .filter(|j| !existing.schedules.iter().any(|s| s.name == j.name))
            .filter_map(|j| {
                let p = projects.iter().find(|p| p.name == j.project)?;
                Some((j, p, paths.missing(&j.command, p)?))
            })
            .collect()
    };
    let jobs = answers.ask("jobs", &jobs_default, |t| {
        let picked = words(t);
        if let Some(bad) = picked.iter().find(|w| !listed(w)) {
            let names: Vec<&str> = catalog.iter().map(|j| j.name.as_str()).collect();
            let names = match names.is_empty() {
                true => "none".to_string(),
                false => names.join(", "),
            };
            return Err(format!("{bad} is not a job; the jobs are {names}"));
        }
        if !picked.is_empty() && projects.is_empty() {
            return Err("a job runs in a project; name one under projects".into());
        }
        let absent = lacking(&picked);
        if let Some((j, _, path)) = absent.iter().find(|(_, p, _)| paths.checkout(p)) {
            return Err(format!(
                "job {} runs {} in project {}, and {} does not exist",
                j.name,
                j.command.join(" "),
                j.project,
                path.display()
            ));
        }
        Ok(picked.into_iter().map(String::from).collect::<Vec<_>>())
    })?;
    let mut removed: Vec<String> = lacking(&jobs.iter().map(String::as_str).collect::<Vec<_>>())
        .into_iter()
        .filter(|_| asking)
        .map(|(j, p, path)| {
            format!(
                "squad setup: warning: job {} runs {} in project {}, and {} does not exist; {} is not a git checkout",
                j.name,
                j.command.join(" "),
                j.project,
                path.display(),
                paths.dir(&p.path).display()
            )
        })
        .collect();
    let apply = answers.ask("apply", "no", |t| match t {
        "yes" | "y" => Ok(true),
        "no" | "n" => Ok(false),
        _ => Err(format!("{t} is not yes or no")),
    })?;
    let mut schedules = Vec::new();
    let kept = |n: &str| projects.iter().find(|p| p.name == n);
    for s in &existing.schedules {
        match catalog.iter().find(|j| j.name == s.name) {
            Some(j) if jobs.contains(&s.name) => {
                let moved = !s.project.is_empty() && kept(&s.project).is_none();
                let project = match from_files || s.project.is_empty() || moved {
                    true => j.project.clone(),
                    false => s.project.clone(),
                };
                let gone = kept(&project)
                    .filter(|_| moved)
                    .and_then(|p| paths.missing(&s.command, p));
                if let Some(path) = gone {
                    removed.push(format!(
                        "squad setup: dropped schedule {}: it moves to project {project}, and {} does not exist there",
                        s.name,
                        path.display()
                    ));
                    continue;
                }
                schedules.push(Schedule {
                    project,
                    ..s.clone()
                });
            }
            Some(_) => removed.push(format!(
                "squad setup: removed schedule {}: it is not in the jobs answer",
                s.name
            )),
            None => schedules.push(s.clone()),
        }
    }
    for j in catalog.iter().filter(|j| jobs.contains(&j.name)) {
        if !existing.schedules.iter().any(|s| s.name == j.name) {
            schedules.push(j.clone());
        }
    }
    Ok(Choice {
        machine: Machine {
            name,
            projects,
            schedules,
            ..existing.clone()
        },
        apply,
        removed,
    })
}

pub fn host_name() -> String {
    std::process::Command::new("hostname")
        .arg("-s")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_lowercase())
        .filter(|n| slug(n, 61))
        .unwrap_or_else(|| "machine".into())
}

const BUILTIN_SQUAD: &str = "apiVersion: squad/v1\nkind: Squad\nmetadata:\n  name: {name}\nspec:\n  pipeline: builtin\n  repos: [{name}]\n  # test:\n  #   command: [sh, -c, \"make test\"]  # the repo's tests: exit 0 lets a card open its pull request\n";

pub fn offer_builtin(projects: &[Project], paths: &Paths) -> Vec<Result<String, String>> {
    projects
        .iter()
        .filter(|p| paths.checkout(p) && !paths.dir(&p.path).join(STATE_DIR).exists())
        .map(|p| {
            let dir = paths.dir(&p.path).join(STATE_DIR).join(&p.name);
            let file = dir.join("squad.yaml");
            std::fs::create_dir_all(&dir)
                .and_then(|_| std::fs::write(&file, BUILTIN_SQUAD.replace("{name}", &p.name)))
                .map_err(|e| format!("squad setup: {}: {e}", file.display()))?;
            Ok(format!(
                "wrote {}: pipeline: builtin runs each card's worker, the repo's tests and a pull request; set spec.test.command, then run `squad apply {}`",
                file.display(),
                p.name
            ))
        })
        .collect()
}

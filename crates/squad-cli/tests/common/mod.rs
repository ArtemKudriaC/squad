#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub fn watchers_under(root: &Path) -> Vec<u32> {
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let pids = text(Command::new("pgrep").args(["-f", "squad watch"]));
    let pids: Vec<&str> = pids.lines().map(str::trim).collect();
    if pids.is_empty() {
        return Vec::new();
    }
    if Path::new("/proc").is_dir() {
        return pids
            .iter()
            .filter_map(|p| p.parse().ok())
            .filter(|p: &u32| {
                fs::read_link(format!("/proc/{p}/cwd")).is_ok_and(|d| d.starts_with(&root))
            })
            .collect();
    }
    let cwds = text(Command::new("lsof").args(["-a", "-d", "cwd", "-Fpn", "-p", &pids.join(",")]));
    let mut pid = None;
    let mut under = Vec::new();
    for l in cwds.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.parse().ok();
        } else if let (Some(d), Some(p)) = (l.strip_prefix('n'), pid) {
            if Path::new(d).starts_with(&root) {
                under.push(p);
            }
        }
    }
    under
}

fn text(c: &mut Command) -> String {
    c.output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

pub struct StopsWatchersOnDrop(pub PathBuf);

impl StopsWatchersOnDrop {
    pub fn stop(&self) -> Vec<u32> {
        for pid in watchers_under(&self.0) {
            let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
        }
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            let left = watchers_under(&self.0);
            if left.is_empty() || Instant::now() > end {
                return left;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for StopsWatchersOnDrop {
    fn drop(&mut self) {
        self.stop();
    }
}

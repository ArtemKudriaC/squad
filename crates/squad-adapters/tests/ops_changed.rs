use squad_adapters::ops::SystemOps;
use squad_core::cmds::Ops;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("squad-changed-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("brain")).unwrap();
    d
}

fn git(d: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(d)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success(), "git {args:?}: {o:?}");
}

fn ops(root: &Path) -> SystemOps {
    SystemOps {
        root: root.join("brain"),
        state: root.join("brain/state"),
    }
}

fn repo_with_worktree(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "a"]);
    let wt = root.join(".wt/repo/run-1");
    let path = wt.to_str().unwrap();
    git(&repo, &["worktree", "add", "-q", "--detach", path]);
    wt
}

const REL: &str = "../.wt/repo/run-1";

#[test]
fn a_clean_worktree_has_no_change() {
    let root = tmp("clean");
    repo_with_worktree(&root);
    assert_eq!(ops(&root).changed(REL), Some(false));
}

#[test]
fn a_tracked_edit_is_a_change() {
    let root = tmp("tracked");
    let wt = repo_with_worktree(&root);
    fs::write(wt.join("a.txt"), "b\n").unwrap();
    assert_eq!(ops(&root).changed(REL), Some(true));
}

#[test]
fn an_untracked_file_is_a_change() {
    let root = tmp("untracked");
    let wt = repo_with_worktree(&root);
    fs::write(wt.join("new.txt"), "n\n").unwrap();
    assert_eq!(ops(&root).changed(REL), Some(true));
}

#[test]
fn an_absolute_worktree_path_is_read_as_is() {
    let root = tmp("absolute");
    let wt = repo_with_worktree(&root);
    fs::write(wt.join("new.txt"), "n\n").unwrap();
    assert_eq!(ops(&root).changed(wt.to_str().unwrap()), Some(true));
}

#[test]
fn a_gone_worktree_has_no_answer() {
    let root = tmp("gone");
    let wt = repo_with_worktree(&root);
    fs::remove_dir_all(&wt).unwrap();
    assert_eq!(ops(&root).changed(REL), None);
    assert_eq!(ops(&root).changed(""), None);
}

#[test]
fn a_plain_dir_inside_a_checkout_has_no_answer() {
    let root = tmp("plain");
    repo_with_worktree(&root);
    let inside = root.join("repo/sub");
    fs::create_dir_all(&inside).unwrap();
    fs::write(inside.join("x.txt"), "x\n").unwrap();
    assert_eq!(ops(&root).changed("../repo/sub"), None);
}

#[test]
fn a_git_failure_has_no_answer() {
    let root = tmp("broken");
    let wt = repo_with_worktree(&root);
    fs::write(wt.join(".git"), "gitdir: /nowhere/at/all\n").unwrap();
    assert_eq!(ops(&root).changed(REL), None);
}

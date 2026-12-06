use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use watcher::{Refresh, Subscription};

pub const EVENT_TIMEOUT: Duration = Duration::from_secs(3);

fn git_in(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

pub struct Repo {
    dir: tempfile::TempDir,
}

impl Repo {
    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    fn git(&self, args: &[&str]) -> bool {
        git_in(self.path(), args)
    }
}

pub fn committed() -> Repo {
    let repo = Repo {
        dir: tempfile::tempdir().unwrap(),
    };
    repo.git(&["init", "-b", "main"]);
    fs::write(repo.path().join(".gitignore"), "target/\n").unwrap();
    fs::write(repo.path().join("file.txt"), "aaaa\n").unwrap();
    repo.git(&["add", "."]);
    repo.git(&["commit", "-m", "init"]);
    repo
}

pub fn settle(repo_root: &Path, rx: &Receiver<Refresh>) {
    let probe = repo_root.join(".watcher-ready-probe");
    fs::write(&probe, "1").unwrap();
    wait_for_condition(rx, |r| r.worktree, "probe create");
    fs::remove_file(&probe).unwrap();
    wait_for_condition(rx, |r| r.worktree, "probe remove");
    while rx.recv_timeout(Duration::from_millis(150)).is_ok() {}
    drain_events(rx);
}

fn wait_for_condition(rx: &Receiver<Refresh>, expected: impl Fn(Refresh) -> bool, label: &str) {
    let deadline = std::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        let refresh = rx
            .recv_timeout(remaining)
            .unwrap_or_else(|err| panic!("timed out waiting for {label}: {err}"));
        if expected(refresh) {
            return;
        }
    }
}

pub fn subscribe(repo: &Repo) -> (Subscription, Receiver<Refresh>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let watcher = watcher::subscribe(repo.path(), move |r| tx.send(r).is_ok()).unwrap();
    settle(repo.path(), &rx);
    (watcher, rx)
}

pub fn watched() -> (Repo, Subscription, Receiver<Refresh>) {
    let repo = committed();
    let (watcher, rx) = subscribe(&repo);
    (repo, watcher, rx)
}

pub fn wait_for_refresh(rx: &Receiver<Refresh>) -> Refresh {
    rx.recv_timeout(EVENT_TIMEOUT).unwrap_or_default()
}

pub fn drain_events(rx: &Receiver<Refresh>) {
    while rx.try_recv().is_ok() {}
}

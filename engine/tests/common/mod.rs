//! Real git repositories in a temporary folder: a bare "remote" and two
//! clones standing in for the PC (the Repository the Watch points at) and the
//! Mac (another machine that pushes competing changes). Global and system git
//! config are cut off so the tests don't depend on the machine they run on.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Once};
use std::time::Duration;

use chrono::NaiveDate;
use engine::{
    DEFAULT_COMMIT_MESSAGE, Engine, EngineOptions, Event, Notification, RepoStatus, Trigger, Watch,
};

pub const HOST: &str = "gaming-pc";

/// The time the test clock reports: 2026-03-07 09:05.
pub fn test_time() -> chrono::NaiveDateTime {
    NaiveDate::from_ymd_opt(2026, 3, 7)
        .unwrap()
        .and_hms_opt(9, 5, 42)
        .unwrap()
}

static ISOLATE: Once = Once::new();

fn isolate_git_config() {
    ISOLATE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("gitautomator-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let global = dir.join("gitconfig");
        std::fs::write(&global, "").unwrap();
        // SAFETY: done once, before any test of this binary starts git.
        unsafe {
            std::env::set_var("GIT_CONFIG_GLOBAL", &global);
            std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            for var in [
                "GIT_AUTHOR_NAME",
                "GIT_AUTHOR_EMAIL",
                "GIT_COMMITTER_NAME",
                "GIT_COMMITTER_EMAIL",
                "EMAIL",
            ] {
                std::env::remove_var(var);
            }
        }
    });
}

pub fn git(cwd: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {} failed:\n{}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

pub fn write(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

pub fn read(repo: &Path, rel: &str) -> String {
    std::fs::read_to_string(repo.join(rel)).unwrap()
}

pub fn commit_file(repo: &Path, rel: &str, text: &str, message: &str) {
    write(repo, rel, text);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-m", message]);
}

pub fn head(repo: &Path) -> String {
    git(repo, &["rev-parse", "HEAD"])
}

pub fn log_messages(repo: &Path, rev: &str) -> Vec<String> {
    git(repo, &["log", "--format=%s", rev])
        .lines()
        .map(str::to_string)
        .collect()
}

pub fn porcelain(repo: &Path) -> String {
    git(repo, &["status", "--porcelain", "--untracked-files=all"])
}

pub struct World {
    _tmp: tempfile::TempDir,
    /// The temporary folder everything lives in, outside every clone.
    pub root: PathBuf,
    pub remote: PathBuf,
    /// The Repository the Watch points at.
    pub pc: PathBuf,
    /// Another machine with a clone of the same remote.
    pub mac: PathBuf,
    pub engine: Engine,
    pub events: Receiver<Event>,
}

impl World {
    pub fn new() -> World {
        Self::with_retry_delay(Duration::from_millis(300))
    }

    pub fn with_retry_delay(retry_delay: Duration) -> World {
        isolate_git_config();
        let tmp = tempfile::tempdir().unwrap();
        // The temp folder as git reports it: macOS's is behind a symlink, and
        // Windows' may be an 8.3 short path (RUNNER~1). On Windows,
        // canonicalize() also adds a `\\?\` prefix that git doesn't use.
        let root = tmp.path().canonicalize().unwrap();
        let root = match root.to_str().and_then(|r| r.strip_prefix(r"\\?\")) {
            Some(plain) => PathBuf::from(plain),
            None => root,
        };
        let remote = root.join("remote.git");
        let pc = root.join("pc").join("wowSettings");
        let mac = root.join("mac").join("wowSettings");

        git(&root, &["init", "--bare", "-b", "main", remote.to_str().unwrap()]);
        let seed = root.join("seed");
        git(&root, &["clone", remote.to_str().unwrap(), seed.to_str().unwrap()]);
        set_identity(&seed, "Seed");
        commit_file(&seed, "README.md", "settings\n", "Initial commit");
        git(&seed, &["push", "origin", "main"]);
        for clone in [&pc, &mac] {
            std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
            git(&root, &["clone", remote.to_str().unwrap(), clone.to_str().unwrap()]);
        }
        set_identity(&pc, "PC");
        set_identity(&mac, "Mac");

        let (engine, events) = Engine::new(EngineOptions {
            host_name: HOST.to_string(),
            clock: Arc::new(test_time),
            retry_delay,
            step_timeout: Duration::from_secs(20),
        });
        World {
            _tmp: tmp,
            root,
            remote,
            pc,
            mac,
            engine,
            events,
        }
    }

    /// Points a Watch for the given Watched programs at the PC clone.
    pub fn watch(&self, programs: &[&str]) {
        self.watch_with_message(programs, DEFAULT_COMMIT_MESSAGE);
    }

    pub fn watch_with_message(&self, programs: &[&str], message: &str) {
        self.engine.set_watches(vec![Watch {
            programs: programs.iter().map(|p| p.to_string()).collect(),
            repository: self.pc.clone(),
            commit_message: message.to_string(),
        }]);
    }

    /// Hands the Engine one snapshot of the running programs and waits for
    /// whatever Syncs it starts to finish.
    pub fn running(&self, programs: &[&str]) {
        self.engine.snapshot(programs);
        self.engine.wait_idle();
    }

    pub fn mac_pushes(&self, rel: &str, text: &str, message: &str) {
        git(&self.mac, &["pull", "--rebase"]);
        commit_file(&self.mac, rel, text, message);
        git(&self.mac, &["push", "origin", "main"]);
    }

    pub fn remote_head(&self) -> String {
        git(&self.remote, &["rev-parse", "main"])
    }

    /// Every event the Engine reported since the last call.
    pub fn drain(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    /// What started each Sync reported since the last drain.
    pub fn syncs(&self) -> Vec<Trigger> {
        self.drain()
            .into_iter()
            .filter_map(|e| match e {
                Event::SyncStarted { trigger, .. } => Some(trigger),
                _ => None,
            })
            .collect()
    }

    /// The notifications reported since the last drain.
    pub fn notifications(&self) -> Vec<Notification> {
        self.drain()
            .into_iter()
            .filter_map(|e| match e {
                Event::Notify(n) => Some(n),
                _ => None,
            })
            .collect()
    }

    /// Asks for a Sync now and waits for it.
    pub fn sync_now(&self) {
        self.engine.sync_now(&self.pc);
        self.engine.wait_idle();
    }

    pub fn status(&self) -> RepoStatus {
        let statuses = self.engine.statuses();
        assert_eq!(statuses.len(), 1);
        statuses.into_iter().next().unwrap()
    }
}

/// Installs a shell hook in a clone. git runs hooks through `sh` on every OS.
pub fn install_hook(repo: &Path, name: &str, script: &str) {
    let path = repo.join(".git").join("hooks").join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{script}")).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A path as a hook's `sh` can use it, on Windows too.
pub fn sh_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

pub fn set_identity(repo: &Path, name: &str) {
    git(repo, &["config", "user.name", name]);
    git(repo, &["config", "user.email", &format!("{}@example.com", name.to_lowercase())]);
}

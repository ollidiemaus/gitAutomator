//! One Sync of one Repository: Commit all (when there are changes), then Pull
//! (replaying local commits on top; undone if it would conflict), then Push,
//! stopping at the first step that fails.

use std::path::Path;
use std::thread;
use std::time::Duration;

use chrono::NaiveDateTime;

use crate::git::{Git, GitOutput};
use crate::{ErrorKind, Step, SyncError};

pub(crate) struct SyncRequest<'a> {
    pub repo: &'a Path,
    pub commit_message: &'a str,
    pub host: &'a str,
    pub now: NaiveDateTime,
    pub retry_delay: Duration,
    pub step_timeout: Duration,
}

pub(crate) struct SyncReport {
    /// A one-line summary on success, such as "Committed 2 files, pushed 1 commit".
    pub result: Result<String, SyncError>,
    /// Every git command run, with its full output.
    pub log: String,
}

/// Fills in a Default commit message's placeholders.
pub(crate) fn fill_message(template: &str, host: &str, now: NaiveDateTime) -> String {
    template
        .replace("{host}", host)
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H:%M").to_string())
}

pub(crate) fn sync(req: &SyncRequest) -> SyncReport {
    let mut run = Run { git: Git::new(req.repo, req.step_timeout), retry_delay: req.retry_delay };
    let result = run.sync(req);
    SyncReport { result, log: run.git.log }
}

/// Where the checked-out branch Pulls from and Pushes to.
struct Upstream {
    remote: String,
    /// The branch on the remote, as a full ref (`refs/heads/main`).
    remote_ref: String,
}

struct Run<'a> {
    git: Git<'a>,
    retry_delay: Duration,
}

impl Run<'_> {
    fn sync(&mut self, req: &SyncRequest) -> Result<String, SyncError> {
        let upstream = self.prepare()?;
        let mut done = Vec::new();

        let committed = self.commit_all(&fill_message(req.commit_message, req.host, req.now))?;
        if committed > 0 {
            done.push(format!("committed {}", plural(committed, "file")));
        }

        let stop = |done: &[String], err: SyncError| -> SyncError {
            if done.is_empty() {
                err
            } else {
                SyncError { message: format!("{} ({} first)", err.message, done.join(", ")), ..err }
            }
        };

        let mut pulled = self.pull().map_err(|e| stop(&done, e))?;
        let pushed = match self.push(&upstream) {
            Ok(n) => n,
            Err(rejected) if rejected.kind == ErrorKind::Rejected => {
                thread::sleep(self.retry_delay);
                pulled += self.pull().map_err(|e| stop(&done, e))?;
                self.push(&upstream).map_err(|e| stop(&done, e))?
            }
            Err(e) => return Err(stop(&done, e)),
        };
        if pulled > 0 {
            done.push(format!("pulled {}", plural(pulled, "commit")));
        }
        if pushed > 0 {
            done.push(format!("pushed {}", plural(pushed, "commit")));
        }

        if done.is_empty() {
            Ok("Already up to date".to_string())
        } else {
            let summary = done.join(", ");
            Ok(capitalize(&summary))
        }
    }

    /// Refuses a Repository that is mid-rebase or mid-merge, or whose branch has
    /// no upstream, before anything is changed.
    fn prepare(&mut self) -> Result<Upstream, SyncError> {
        let check = self.git.run(&["rev-parse", "--is-inside-work-tree"]);
        if !check.success {
            return Err(error(Step::Prepare, ErrorKind::Other, check.short_error()));
        }
        for marker in ["rebase-merge", "rebase-apply", "MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
            if self.git_path_exists(marker) {
                return Err(error(
                    Step::Prepare,
                    ErrorKind::Other,
                    "a rebase, merge or cherry-pick is in progress: finish it by hand first".to_string(),
                ));
            }
        }
        let Some(branch) = self.git.query(&["symbolic-ref", "-q", "--short", "HEAD"]) else {
            return Err(error(
                Step::Prepare,
                ErrorKind::NoUpstream,
                "no branch is checked out (detached HEAD)".to_string(),
            ));
        };
        let refname = format!("refs/heads/{branch}");
        let upstream = self
            .git
            .query(&["for-each-ref", "--format=%(upstream:remotename)%0a%(upstream:remoteref)", &refname])
            .unwrap_or_default();
        let mut lines = upstream.lines();
        match (lines.next(), lines.next()) {
            (Some(remote), Some(remote_ref)) if !remote.is_empty() && !remote_ref.is_empty() => Ok(Upstream {
                remote: remote.to_string(),
                remote_ref: remote_ref.to_string(),
            }),
            _ => Err(error(
                Step::Prepare,
                ErrorKind::NoUpstream,
                format!("branch {branch} has no upstream: set one with git push -u or git branch -u"),
            )),
        }
    }

    fn rebase_in_progress(&mut self) -> bool {
        self.git_path_exists("rebase-merge") || self.git_path_exists("rebase-apply")
    }

    fn git_path_exists(&mut self, name: &str) -> bool {
        self.git
            .query(&["rev-parse", "--git-path", name])
            .is_some_and(|path| self.git.repo.join(path).exists())
    }

    /// Commits every new, modified and deleted file. Returns how many there were.
    fn commit_all(&mut self, message: &str) -> Result<usize, SyncError> {
        let status = self.retry_on_lock(&["status", "--porcelain", "--untracked-files=all"]);
        if !status.success {
            return Err(error(Step::CommitAll, ErrorKind::Other, status.short_error()));
        }
        let files = status.stdout.lines().filter(|l| !l.trim().is_empty()).count();
        if files == 0 {
            return Ok(0);
        }
        let add = self.retry_on_lock(&["add", "-A"]);
        if !add.success {
            return Err(error(Step::CommitAll, ErrorKind::Other, add.short_error()));
        }
        let commit = self.retry_on_lock(&["commit", "-q", "-m", message]);
        if !commit.success {
            let text = format!("{}{}", commit.stdout, commit.stderr);
            let message = if text.contains("Please tell me who you are") || text.contains("unable to auto-detect email") {
                "set your git name and email (git config user.name / user.email)".to_string()
            } else {
                commit.short_error()
            };
            return Err(error(Step::CommitAll, ErrorKind::Other, message));
        }
        Ok(files)
    }

    /// Pulls, replaying local commits on top. A Pull that conflicts is undone.
    /// Returns how many commits came in.
    fn pull(&mut self) -> Result<usize, SyncError> {
        let before = self.git.query(&["rev-parse", "-q", "--verify", "@{upstream}"]);
        let mut out = self.git.run_network(&["pull", "--rebase", "--no-autostash"]);
        if !out.success && out.hit_lock() {
            self.undo_rebase()?;
            thread::sleep(self.retry_delay);
            out = self.git.run_network(&["pull", "--rebase", "--no-autostash"]);
        }
        if !out.success {
            if self.rebase_in_progress() {
                let conflicts = self
                    .git
                    .query(&["diff", "--name-only", "--diff-filter=U"])
                    .unwrap_or_default();
                let conflicts: Vec<&str> = conflicts.lines().collect();
                self.undo_rebase()?;
                let message = if conflicts.is_empty() {
                    format!("Pull undone: {}", out.short_error())
                } else {
                    format!("Pull undone: conflict in {}", conflicts.join(", "))
                };
                return Err(error(Step::Pull, ErrorKind::Conflict, message));
            }
            return Err(error(Step::Pull, ErrorKind::Other, out.short_error()));
        }
        let after = self.git.query(&["rev-parse", "-q", "--verify", "@{upstream}"]);
        Ok(match (before, after) {
            (Some(b), Some(a)) if a != b => self.count(&format!("{b}..{a}")),
            (None, Some(a)) => self.count(&a),
            _ => 0,
        })
    }

    fn undo_rebase(&mut self) -> Result<(), SyncError> {
        if !self.rebase_in_progress() {
            return Ok(());
        }
        let abort = self.git.run(&["rebase", "--abort"]);
        if abort.success {
            Ok(())
        } else {
            Err(error(
                Step::Pull,
                ErrorKind::Other,
                format!("Pull failed and could not be undone, finish it by hand: {}", abort.short_error()),
            ))
        }
    }

    /// Pushes local commits to the upstream branch. Returns how many went out.
    fn push(&mut self, upstream: &Upstream) -> Result<usize, SyncError> {
        let ahead = self.count("@{upstream}..HEAD");
        if ahead == 0 {
            return Ok(0);
        }
        let target = format!("HEAD:{}", upstream.remote_ref);
        let mut out = self.git.run_network(&["push", "--porcelain", &upstream.remote, &target]);
        if !out.success && !rejected(&out) && out.hit_lock() {
            thread::sleep(self.retry_delay);
            out = self.git.run_network(&["push", "--porcelain", &upstream.remote, &target]);
        }
        if out.success {
            Ok(ahead)
        } else if rejected(&out) {
            Err(error(
                Step::Push,
                ErrorKind::Rejected,
                "rejected: the remote has commits this Repository doesn't".to_string(),
            ))
        } else {
            Err(error(Step::Push, ErrorKind::Other, out.short_error()))
        }
    }

    fn count(&mut self, range: &str) -> usize {
        self.git
            .query(&["rev-list", "--count", range])
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    /// Runs a local step, once more after a pause if it hit a git lock.
    fn retry_on_lock(&mut self, args: &[&str]) -> GitOutput {
        let out = self.git.run(args);
        if out.success || !out.hit_lock() {
            return out;
        }
        thread::sleep(self.retry_delay);
        self.git.run(args)
    }
}

/// The remote moved since the Pull: a plain rejection, or the remote finding its
/// branch no longer where this push expected it.
fn rejected(out: &GitOutput) -> bool {
    let text = format!("{}{}", out.stdout, out.stderr);
    text.contains("[rejected]")
        || text.contains("non-fast-forward")
        || text.contains("fetch first")
        || (text.contains("[remote rejected]") && text.contains("failed to update ref"))
}

fn error(step: Step, kind: ErrorKind, message: String) -> SyncError {
    SyncError { step, kind, message }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

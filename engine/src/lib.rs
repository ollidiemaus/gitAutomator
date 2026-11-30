//! gitAutomator's core, and the only module with logic.
//!
//! The Engine holds the Watches, follows each Watch's Session through
//! successive snapshots of the running programs, decides when to Sync, runs
//! the Syncs (one at a time per Repository, requests made meanwhile collapsed
//! into one follow-up Sync) and reports each Repository's status. Everything
//! around it (the poller, the tray, the options page) only feeds it and
//! renders what it reports.

mod git;
mod sync;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use chrono::NaiveDateTime;

/// The Default commit message a new Watch starts with.
pub const DEFAULT_COMMIT_MESSAGE: &str = "Sync from {host} {date} {time}";

/// A pairing of Watched programs with one Repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    /// Executable names, such as `Wow.exe` or `World of Warcraft`.
    pub programs: Vec<String>,
    /// The git checkout to Sync.
    pub repository: PathBuf,
    /// The Default commit message, with `{host}`, `{date}` and `{time}`.
    pub commit_message: String,
}

pub struct EngineOptions {
    /// The machine name `{host}` stands for.
    pub host_name: String,
    /// The local time `{date}` and `{time}` are taken from, and Syncs are stamped with.
    pub clock: Arc<dyn Fn() -> NaiveDateTime + Send + Sync>,
    /// How long a step that hit a git lock or a rejected Push waits before its one retry.
    pub retry_delay: Duration,
    /// How long one git command may run before it is stopped.
    pub step_timeout: Duration,
}

impl EngineOptions {
    /// The options the app runs with: the real clock, 3 s retries, 60 s steps.
    pub fn new(host_name: String) -> EngineOptions {
        EngineOptions {
            host_name,
            clock: Arc::new(|| chrono::Local::now().naive_local()),
            retry_delay: Duration::from_secs(3),
            step_timeout: Duration::from_secs(60),
        }
    }
}

/// What made a Sync happen.
///
/// The order matters: when requests collapse into one follow-up Sync, the
/// greatest wins, so a folded-in Session start still warns "don't log in yet".
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trigger {
    /// The user asked for it.
    Manual,
    /// The last Watched program exited.
    SessionEnd,
    /// The first Watched program started.
    SessionStart,
}

/// The step of a Sync that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The checks before anything is changed: a git checkout, on a branch with an upstream.
    Prepare,
    CommitAll,
    Pull,
    Push,
}

impl Step {
    pub fn label(self) -> &'static str {
        match self {
            Step::Prepare => "Sync",
            Step::CommitAll => "Commit all",
            Step::Pull => "Pull",
            Step::Push => "Push",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// The Pull would have conflicted and was undone.
    Conflict,
    /// The checked-out branch has no upstream (or no branch is checked out).
    NoUpstream,
    /// The remote moved and the Push was rejected, even after Pulling again.
    Rejected,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncError {
    pub step: Step,
    pub kind: ErrorKind,
    pub message: String,
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} failed: {}", self.step.label(), self.message)
    }
}

/// What warrants telling the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    /// A Sync at the start of a Session failed: the user shouldn't log in yet.
    StartSyncFailed,
    /// A Pull would have conflicted and was undone; the user resolves it by hand.
    PullUndone,
    /// Any other Sync failed.
    SyncFailed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notification {
    pub repository: PathBuf,
    pub kind: NotificationKind,
    pub trigger: Trigger,
    pub error: SyncError,
}

/// What the Engine reports to whoever renders it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    SyncStarted {
        repository: PathBuf,
        trigger: Trigger,
    },
    SyncFinished {
        repository: PathBuf,
        trigger: Trigger,
        /// A one-line summary, or what went wrong.
        result: Result<String, SyncError>,
        /// Every git command the Sync ran, with its full output.
        log: String,
    },
    Notify(Notification),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncState {
    Idle,
    Syncing,
    /// The last Sync failed. Cleared by the next successful one.
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LastSync {
    pub at: NaiveDateTime,
    pub result: Result<String, SyncError>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoStatus {
    pub repository: PathBuf,
    pub state: SyncState,
    pub last: Option<LastSync>,
}

/// The top folder of the git checkout `path` is in, or why it is not in one.
pub fn repository_root(path: &Path) -> Result<PathBuf, String> {
    let mut git = git::Git::new(path, Duration::from_secs(60));
    let out = git.run(&["rev-parse", "--show-toplevel"]);
    if !out.success {
        return Err(if out.failure.is_some() {
            out.short_error()
        } else {
            format!("{} is not a git checkout", path.display())
        });
    }
    let top = PathBuf::from(out.stdout.trim());
    // git already resolves symlinks; on Windows canonicalize() would add a `\\?\` prefix.
    #[cfg(windows)]
    let top = PathBuf::from(top.to_string_lossy().replace('/', "\\"));
    Ok(top)
}

pub struct Engine {
    shared: Arc<Shared>,
}

struct Shared {
    host_name: String,
    clock: Arc<dyn Fn() -> NaiveDateTime + Send + Sync>,
    retry_delay: Duration,
    step_timeout: Duration,
    events: Mutex<Sender<Event>>,
    state: Mutex<State>,
    idle: Condvar,
}

#[derive(Default)]
struct State {
    watches: Vec<WatchState>,
    repos: HashMap<PathBuf, RepoState>,
}

struct WatchState {
    watch: Watch,
    /// Normalized Watched program names.
    programs: HashSet<String>,
    /// Whether a Session is underway; None until the first snapshot.
    in_session: Option<bool>,
}

struct RepoState {
    running: bool,
    /// The Syncs requested while one was running, collapsed into one.
    follow_up: Option<Trigger>,
    state: SyncState,
    last: Option<LastSync>,
}

impl Engine {
    pub fn new(options: EngineOptions) -> (Engine, Receiver<Event>) {
        let (tx, rx) = channel();
        let shared = Shared {
            host_name: options.host_name,
            clock: options.clock,
            retry_delay: options.retry_delay,
            step_timeout: options.step_timeout,
            events: Mutex::new(tx),
            state: Mutex::new(State::default()),
            idle: Condvar::new(),
        };
        (Engine { shared: Arc::new(shared) }, rx)
    }

    /// Replaces the Watches. A Watch that is unchanged keeps its Session; a new
    /// one treats the next snapshot as its first.
    pub fn set_watches(&self, watches: Vec<Watch>) {
        let mut state = self.shared.lock();
        let old = std::mem::take(&mut state.watches);
        state.watches = watches
            .into_iter()
            .map(|watch| {
                let programs: HashSet<String> = watch.programs.iter().map(|p| normalize(p)).collect();
                let in_session = old
                    .iter()
                    .find(|o| o.watch.repository == watch.repository && o.programs == programs)
                    .and_then(|o| o.in_session);
                WatchState { watch, programs, in_session }
            })
            .collect();
        let keep: HashSet<PathBuf> = state.watches.iter().map(|w| w.watch.repository.clone()).collect();
        state.repos.retain(|repo, r| r.running || keep.contains(repo));
        for repo in keep {
            state.repos.entry(repo).or_insert_with(RepoState::new);
        }
    }

    /// Hands the Engine the names of the programs running right now.
    pub fn snapshot<S: AsRef<str>>(&self, running: &[S]) {
        let running: HashSet<String> = running.iter().map(|p| normalize(p.as_ref())).collect();
        let mut requests = Vec::new();
        {
            let mut state = self.shared.lock();
            for w in &mut state.watches {
                let now = w.programs.iter().any(|p| running.contains(p));
                match (w.in_session, now) {
                    (Some(false), true) => requests.push((w.watch.repository.clone(), Trigger::SessionStart)),
                    (Some(true), false) => requests.push((w.watch.repository.clone(), Trigger::SessionEnd)),
                    _ => {}
                }
                w.in_session = Some(now);
            }
        }
        for (repo, trigger) in requests {
            self.shared.request(&repo, trigger);
        }
    }

    /// Syncs a Repository now, or right after the Sync that is running.
    pub fn sync_now(&self, repository: &Path) {
        self.shared.request(repository, Trigger::Manual);
    }

    /// The status of each Watch's Repository, in Watch order.
    pub fn statuses(&self) -> Vec<RepoStatus> {
        let state = self.shared.lock();
        let mut seen = HashSet::new();
        state
            .watches
            .iter()
            .map(|w| &w.watch.repository)
            .filter(|repo| seen.insert((*repo).clone()))
            .filter_map(|repo| {
                state.repos.get(repo).map(|r| RepoStatus {
                    repository: repo.clone(),
                    state: r.state,
                    last: r.last.clone(),
                })
            })
            .collect()
    }

    /// Blocks until no Sync is running or waiting.
    pub fn wait_idle(&self) {
        let mut state = self.shared.lock();
        while state.repos.values().any(|r| r.running) {
            state = self.shared.idle.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl RepoState {
    fn new() -> RepoState {
        RepoState { running: false, follow_up: None, state: SyncState::Idle, last: None }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, event: Event) {
        let _ = self.events.lock().unwrap_or_else(|e| e.into_inner()).send(event);
    }

    /// Starts a Sync, or folds the request into the follow-up of the running one.
    fn request(self: &Arc<Self>, repo: &Path, trigger: Trigger) {
        let mut state = self.lock();
        if !state.watches.iter().any(|w| w.watch.repository == repo) {
            return;
        }
        let r = state.repos.entry(repo.to_path_buf()).or_insert_with(RepoState::new);
        if r.running {
            r.follow_up = r.follow_up.max(Some(trigger));
            return;
        }
        r.running = true;
        r.state = SyncState::Syncing;
        drop(state);
        let shared = Arc::clone(self);
        let repo = repo.to_path_buf();
        thread::spawn(move || shared.work(repo, trigger));
    }

    /// Runs Syncs of one Repository until no follow-up is left.
    fn work(&self, repo: PathBuf, mut trigger: Trigger) {
        loop {
            let message = {
                let state = self.lock();
                state
                    .watches
                    .iter()
                    .find(|w| w.watch.repository == repo)
                    .map(|w| w.watch.commit_message.clone())
            };
            if let Some(message) = &message {
                self.sync_once(&repo, trigger, message);
            }
            let mut state = self.lock();
            let r = state.repos.get_mut(&repo).expect("a running Repository keeps its state");
            match r.follow_up.take() {
                Some(next) if message.is_some() => {
                    r.state = SyncState::Syncing;
                    trigger = next;
                }
                _ => {
                    r.running = false;
                    if r.state == SyncState::Syncing {
                        r.state = SyncState::Idle;
                    }
                    self.idle.notify_all();
                    return;
                }
            }
        }
    }

    fn sync_once(&self, repo: &Path, trigger: Trigger, message: &str) {
        self.emit(Event::SyncStarted { repository: repo.to_path_buf(), trigger });
        let now = (self.clock)();
        let report = sync::sync(&sync::SyncRequest {
            repo,
            commit_message: message,
            host: &self.host_name,
            now,
            retry_delay: self.retry_delay,
            step_timeout: self.step_timeout,
        });
        {
            let mut state = self.lock();
            if let Some(r) = state.repos.get_mut(repo) {
                r.state = if report.result.is_ok() { SyncState::Idle } else { SyncState::Error };
                r.last = Some(LastSync { at: now, result: report.result.clone() });
            }
        }
        self.emit(Event::SyncFinished {
            repository: repo.to_path_buf(),
            trigger,
            result: report.result.clone(),
            log: report.log,
        });
        if let Err(error) = report.result {
            let kind = if error.kind == ErrorKind::Conflict {
                NotificationKind::PullUndone
            } else if trigger == Trigger::SessionStart {
                NotificationKind::StartSyncFailed
            } else {
                NotificationKind::SyncFailed
            };
            self.emit(Event::Notify(Notification { repository: repo.to_path_buf(), kind, trigger, error }));
        }
    }
}

/// Program names compare without case and without a trailing `.exe`, so
/// `wow.exe`, `Wow.exe` and `Wow` are the same Watched program.
pub fn same_program(a: &str, b: &str) -> bool {
    normalize(a) == normalize(b)
}

fn normalize(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    lower.strip_suffix(".exe").map(str::to_string).unwrap_or(lower)
}

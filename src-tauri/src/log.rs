//! A rolling log file with the full git output of each Sync.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use engine::Trigger;

/// When the log passes this size it is moved aside and a new one begins.
const ROLL_AT: u64 = 1024 * 1024;

pub struct SyncLog {
    path: PathBuf,
    lock: Mutex<()>,
}

impl SyncLog {
    pub fn new(dir: &Path) -> SyncLog {
        let _ = std::fs::create_dir_all(dir);
        SyncLog { path: dir.join("gitautomator.log"), lock: Mutex::new(()) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Makes sure the file exists, so it can be opened before the first Sync.
    pub fn touch(&self) {
        let _guard = self.lock.lock();
        let _ = OpenOptions::new().create(true).append(true).open(&self.path);
    }

    pub fn sync(&self, repository: &Path, trigger: Trigger, result: &Result<String, engine::SyncError>, git: &str) {
        let when = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let why = match trigger {
            Trigger::SessionStart => "Session start",
            Trigger::SessionEnd => "Session end",
            Trigger::Manual => "Sync now",
        };
        let outcome = match result {
            Ok(summary) => summary.clone(),
            Err(err) => err.to_string(),
        };
        self.append(&format!(
            "=== {when}  {}  ({why})\n{outcome}\n{git}\n",
            repository.display()
        ));
    }

    pub fn note(&self, text: &str) {
        let when = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        self.append(&format!("=== {when}  {text}\n\n"));
    }

    fn append(&self, text: &str) {
        let _guard = self.lock.lock();
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > ROLL_AT) {
            let _ = std::fs::rename(&self.path, self.path.with_extension("old.log"));
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = file.write_all(text.as_bytes());
        }
    }
}

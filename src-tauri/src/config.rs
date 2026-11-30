//! The Watches and settings, kept as JSON in the app's config folder.

use std::path::{Path, PathBuf};

use engine::{DEFAULT_COMMIT_MESSAGE, Watch};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default)]
    pub watches: Vec<WatchConfig>,
    #[serde(default = "yes")]
    pub start_at_login: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchConfig {
    pub programs: Vec<String>,
    pub repository: PathBuf,
    #[serde(default = "default_message")]
    pub commit_message: String,
}

fn yes() -> bool {
    true
}

fn default_message() -> String {
    DEFAULT_COMMIT_MESSAGE.to_string()
}

impl Default for Config {
    fn default() -> Config {
        Config { watches: Vec::new(), start_at_login: true }
    }
}

impl Config {
    /// The saved configuration, or None when there is none yet (the first start).
    pub fn load(path: &Path) -> Option<Config> {
        let text = std::fs::read_to_string(path).ok()?;
        match serde_json::from_str(&text) {
            Ok(config) => Some(config),
            Err(err) => {
                // Keep the unreadable file, so the next Save doesn't destroy the Watches in it.
                let kept = path.with_extension("json.unreadable");
                let _ = std::fs::rename(path, &kept);
                eprintln!("gitAutomator: {} is unreadable ({err}); kept as {}", path.display(), kept.display());
                Some(Config::default())
            }
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn engine_watches(&self) -> Vec<Watch> {
        self.watches
            .iter()
            .map(|w| Watch {
                programs: w.programs.clone(),
                repository: w.repository.clone(),
                commit_message: w.commit_message.clone(),
            })
            .collect()
    }
}

/// Cleans up Watches from the options page: trims names, finds each
/// Repository's checkout, and refuses what can't be Synced.
pub fn validate(watches: Vec<WatchConfig>) -> Result<Vec<WatchConfig>, String> {
    watches
        .into_iter()
        .enumerate()
        .map(|(i, w)| {
            let n = i + 1;
            let mut programs: Vec<String> = Vec::new();
            for p in w.programs.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
                if !programs.iter().any(|q| engine::same_program(q, p)) {
                    programs.push(p.to_string());
                }
            }
            if programs.is_empty() {
                return Err(format!("Watch {n}: add at least one Watched program"));
            }
            if w.repository.as_os_str().is_empty() {
                return Err(format!("Watch {n}: pick a Repository folder"));
            }
            let repository = engine::repository_root(&w.repository).map_err(|e| format!("Watch {n}: {e}"))?;
            let commit_message = match w.commit_message.trim() {
                "" => default_message(),
                m => m.to_string(),
            };
            Ok(WatchConfig { programs, repository, commit_message })
        })
        .collect()
}

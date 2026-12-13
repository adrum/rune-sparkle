//! What the updater remembers between launches: skipped versions, this
//! copy's phased rollout group, when it last checked, and whether to check
//! automatically. Kept as JSON in the app's config folder.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::select::{ROLLOUT_GROUPS, SkippedUpdate};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub skipped: Option<SkippedUpdate>,
    /// A random number fixed per copy; its remainder by 7 is the rollout group.
    pub rollout_id: Option<u32>,
    /// Seconds since the Unix epoch.
    pub last_check: Option<u64>,
    /// `None` until the app or the person decides.
    pub automatic_checks: Option<bool>,
    pub automatic_downloads: Option<bool>,
    /// "Remind Me Later": don't bring this version up again before then.
    pub remind_later: Option<RemindLater>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemindLater {
    pub version: String,
    /// Seconds since the Unix epoch.
    pub until: u64,
}

impl State {
    pub fn rollout_group(&mut self) -> u32 {
        let id = *self.rollout_id.get_or_insert_with(random_u32);
        id % ROLLOUT_GROUPS
    }

    pub fn last_check_time(&self) -> Option<SystemTime> {
        self.last_check.map(|s| UNIX_EPOCH + Duration::from_secs(s))
    }

    /// Whether `version` is snoozed at `now`.
    pub fn is_snoozed(&self, version: &str, now: SystemTime) -> bool {
        self.remind_later.as_ref().is_some_and(|r| r.version == version && secs(now) < r.until)
    }
}

pub(crate) fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn random_u32() -> u32 {
    // Not security-sensitive: spreads copies over rollout groups.
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    h.write_u32(std::process::id());
    h.finish() as u32
}

/// Loads and saves [`State`] at a path.
#[derive(Clone, Debug)]
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new(path: impl Into<PathBuf>) -> StateStore {
        StateStore { path: path.into() }
    }

    /// `<config dir>/<app_id>/rune-sparkle.json`, where the config dir is
    /// `~/Library/Application Support` on macOS, `%APPDATA%` on Windows and
    /// `$XDG_CONFIG_HOME` (or `~/.config`) elsewhere.
    pub fn for_app(app_id: &str) -> Result<StateStore> {
        let base = config_dir()
            .ok_or_else(|| Error::Unsupported("couldn't find a folder for the updater's settings".into()))?;
        Ok(StateStore::new(base.join(sanitize(app_id)).join("rune-sparkle.json")))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The saved state; defaults if there's none or it doesn't parse.
    pub fn load(&self) -> State {
        std::fs::read(&self.path).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
    }

    /// Saves atomically: written beside the file, then renamed over it.
    pub fn save(&self, state: &State) -> Result<()> {
        let dir = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(Error::io("creating the settings folder", dir))?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(Error::io("saving updater settings", dir))?;
        serde_json::to_writer_pretty(&mut tmp, state).map_err(|e| Error::Install(e.to_string()))?;
        tmp.persist(&self.path).map_err(|e| Error::io("saving updater settings", &self.path)(e.error))?;
        Ok(())
    }

    /// Loads, changes and saves.
    pub fn update<T>(&self, f: impl FnOnce(&mut State) -> T) -> Result<T> {
        let mut state = self.load();
        let out = f(&mut state);
        self.save(&state)?;
        Ok(out)
    }
}

fn sanitize(app_id: &str) -> String {
    let s: String = app_id.chars().map(|c| if c.is_alphanumeric() || "._- ".contains(c) { c } else { '_' }).collect();
    if s.trim().is_empty() || s == "." || s == ".." { "app".into() } else { s }
}

pub(crate) fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))
    }
}

pub(crate) fn cache_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library/Caches"))
    } else if cfg!(windows) {
        env("LOCALAPPDATA")
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path().join("nested/state.json"));
        assert_eq!(store.load(), State::default());
        let group = store
            .update(|s| {
                s.skipped = Some(SkippedUpdate { minor_version: Some("2".into()), ..Default::default() });
                s.rollout_group()
            })
            .unwrap();
        let loaded = store.load();
        assert_eq!(loaded.skipped.unwrap().minor_version.as_deref(), Some("2"));
        assert!(group < ROLLOUT_GROUPS);
        assert_eq!(loaded.rollout_id.unwrap() % ROLLOUT_GROUPS, group);
    }

    #[test]
    fn corrupt_file_means_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(StateStore::new(path).load(), State::default());
    }

    #[test]
    fn snooze() {
        let now = SystemTime::now();
        let s = State {
            remind_later: Some(RemindLater { version: "2".into(), until: secs(now) + 60 }),
            ..Default::default()
        };
        assert!(s.is_snoozed("2", now));
        assert!(!s.is_snoozed("3", now));
        assert!(!s.is_snoozed("2", now + Duration::from_secs(61)));
    }

    #[test]
    fn app_ids_are_safe_folder_names() {
        assert_eq!(sanitize("dev.getbutler.fs"), "dev.getbutler.fs");
        assert_eq!(sanitize("../evil"), ".._evil");
        assert_eq!(sanitize(".."), "app");
    }
}

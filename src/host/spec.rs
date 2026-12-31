//! On-disk description of a hosted session, and where it lives.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::legacy;
use crate::session::model::Said;

/// Everything the host needs to start a session, and everything Harald needs
/// to show it again after a restart.
///
/// Hosts outlive Harald upgrades, so files written by older versions must stay
/// readable: give every field added from now on `#[serde(default)]`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostSpec {
    pub session_id: String,
    pub nickname: String,
    pub prompt: String,
    pub provider_id: String,
    pub working_dir: PathBuf,
    pub worktree_path: Option<PathBuf>,
    pub program: String,
    pub args: Vec<String>,
    /// Directory the program starts in.
    pub cwd: PathBuf,
    pub cols: u16,
    pub rows: u16,
    /// Seconds since the Unix epoch.
    pub created_at: u64,
    /// See `Session::unnamed`.
    #[serde(default)]
    pub unnamed: bool,
    /// See `Session::last_said`.
    #[serde(default)]
    pub last_said: Option<Said>,
    /// See `Session::set_aside`.
    #[serde(default)]
    pub set_aside: Option<u64>,
}

impl HostSpec {
    pub fn now_epoch() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// `created_at` as an `Instant`, for showing the session's age.
    pub fn created_instant(&self) -> Instant {
        let age = Duration::from_secs(Self::now_epoch().saturating_sub(self.created_at));
        Instant::now().checked_sub(age).unwrap_or_else(Instant::now)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .context("creating session file")?;
        file.write_all(&serde_json::to_vec_pretty(self)?)
            .context("writing session file")
    }

    /// Change what is saved about a session that is running. Its host does not
    /// need to know, because it only reads the file when it starts.
    pub fn update(path: &Path, change: impl FnOnce(&mut Self)) -> Result<()> {
        let mut spec = Self::load(path)?;
        change(&mut spec);
        // Replaced in one step, so that a crash cannot leave half a file.
        let partial = path.with_extension("partial");
        let _ = std::fs::remove_file(&partial);
        spec.save(&partial)?;
        std::fs::rename(&partial, path).context("replacing session file")
    }

    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).context("reading session file")?;
        serde_json::from_slice(&bytes).context("parsing session file")
    }
}

/// Paths belonging to one hosted session.
#[derive(Debug, Clone)]
pub struct HostPaths {
    pub spec: PathBuf,
    pub socket: PathBuf,
    pub log: PathBuf,
}

impl HostPaths {
    pub fn new(dir: &Path, session_id: &str) -> Self {
        // Unix socket paths are limited to about 104 bytes on macOS, so use a
        // shortened id. 16 hex digits of a random UUID do not collide.
        let short: String = session_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(16)
            .collect();
        Self::from_spec(&dir.join(format!("{short}.json")))
    }

    pub fn from_spec(spec: &Path) -> Self {
        Self {
            spec: spec.to_path_buf(),
            socket: spec.with_extension("sock"),
            log: spec.with_extension("log"),
        }
    }

    pub fn remove(&self) {
        for path in [&self.socket, &self.spec, &self.log] {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Directory for hosted sessions: `$HARALD_STATE_DIR`, or `~/.harald/run`.
///
/// This is not the runtime directory, because macOS clears old files out of
/// `$TMPDIR` and a long-running session would become unreachable.
pub fn state_dir() -> Result<PathBuf> {
    if let Some(dir) = legacy::env("STATE_DIR") {
        // The host runs in another directory, so it needs the full path.
        return std::path::absolute(dir).context("reading HARALD_STATE_DIR");
    }
    let home = dirs::home_dir().context("no home directory for Harald's session files")?;
    Ok(home.join(".harald").join("run"))
}

/// Bring sessions that Herald hosts to where Harald looks for them.
pub fn take_over_old_sessions() {
    if legacy::env("STATE_DIR").is_some() {
        return;
    }
    if let (Some(home), Ok(new)) = (dirs::home_dir(), state_dir()) {
        legacy::move_folder(&home.join(legacy::STATE_FOLDER).join("run"), &new, false);
    }
}

/// Specs of every session in `dir`, oldest first. Unreadable files are skipped.
pub fn list(dir: &Path) -> Vec<(HostPaths, HostSpec)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| match HostSpec::load(&p) {
            Ok(spec) => Some((HostPaths::from_spec(&p), spec)),
            Err(e) => {
                tracing::warn!(path = %p.display(), "skipping session file: {:#}", e);
                None
            }
        })
        .collect();
    found.sort_by_key(|(_, s)| s.created_at);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_from_the_first_version() {
        // Do not add fields here. Sessions started by that version may still
        // be running.
        let spec: HostSpec = serde_json::from_str(
            r#"{"session_id": "s", "nickname": "n", "prompt": "p", "provider_id": "claude-code",
                "working_dir": "/w", "worktree_path": null, "program": "claude", "args": ["--", "p"],
                "cwd": "/w", "cols": 80, "rows": 24, "created_at": 1}"#,
        )
        .unwrap();
        assert_eq!(spec.nickname, "n");
        assert!(!spec.unnamed && spec.set_aside.is_none());
    }

    #[test]
    fn what_is_saved_about_a_session_can_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("s.json");
        let spec = HostSpec {
            session_id: "s".into(),
            nickname: "new session".into(),
            prompt: String::new(),
            provider_id: "claude-code".into(),
            working_dir: "/w".into(),
            worktree_path: None,
            program: "claude".into(),
            args: vec![],
            cwd: "/w".into(),
            cols: 80,
            rows: 24,
            created_at: 1,
            unnamed: true,
            last_said: None,
            set_aside: None,
        };
        spec.save(&path).unwrap();
        HostSpec::update(&path, |spec| spec.nickname = "fix-it".into()).unwrap();
        HostSpec::update(&path, |spec| spec.set_aside = Some(7)).unwrap();
        let said = Said::new(false, " Done.\n");
        HostSpec::update(&path, |spec| spec.last_said = Some(said.clone())).unwrap();
        let spec = HostSpec::load(&path).unwrap();
        assert_eq!((spec.nickname.as_str(), spec.set_aside), ("fix-it", Some(7)));
        assert_eq!(spec.last_said, Some(said));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
}

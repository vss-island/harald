//! Harald was called Herald at first. This finds what that version left:
//! settings, recent projects, and sessions that are still running.
//!
//! Its sessions go on using the old paths, for example to report events, so
//! folders that move leave a link behind.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::tmux::commands;

/// The old name, in folders, tmux and git.
pub const NAME: &str = "herald";
pub const HOOK_SCRIPT: &str = "herald-hook.py";
/// Marks hooks that the old version wrote.
pub const SOCKET_VARIABLE: &str = "HERALD_SOCKET";
pub const STATE_FOLDER: &str = ".herald";

/// The environment variable `HARALD_<name>`, or else the one from before.
pub fn env(name: &str) -> Option<OsString> {
    env_from(name, |key| std::env::var_os(key))
}

fn env_from(name: &str, get: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    ["HARALD_", "HERALD_"]
        .iter()
        .filter_map(|prefix| get(&format!("{prefix}{name}")))
        .find(|value| !value.is_empty())
}

/// The settings file in `dir`: `harald.toml`, or else the one from before.
pub fn settings_file(dir: &Path) -> PathBuf {
    let (new, old) = (dir.join("harald.toml"), dir.join("herald.toml"));
    if !new.exists() && old.exists() {
        tracing::info!("reading {}, which can be renamed to harald.toml", old.display());
        return old;
    }
    new
}

/// Start with a copy of the old list of recent projects.
pub fn copy_projects(data_dir: &Path, new: &Path) {
    let old = data_dir.join(NAME).join("projects.json");
    if new.exists() || !old.exists() {
        return;
    }
    let copied = new
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::copy(&old, new));
    if let Err(e) = copied {
        tracing::warn!("could not copy {}: {e}", old.display());
    }
}

/// Whether Herald was ever used here. It always wrote logs.
pub fn was_used() -> bool {
    dirs::data_dir().is_some_and(|dir| dir.join(NAME).exists())
}

/// Move the files of running sessions from `old` to `new`, and make `old` a
/// link to it. Returns whether `old` leads to the files now.
///
/// With `restore`, a link that is missing is made again. macOS removes old
/// files from the temporary folder, and sessions need the link.
pub fn move_folder(old: &Path, new: &Path, restore: bool) -> bool {
    match try_move_folder(old, new, restore) {
        Ok(linked) => linked,
        Err(e) => {
            tracing::warn!("could not move {} to {}: {e:#}", old.display(), new.display());
            false
        }
    }
}

fn try_move_folder(old: &Path, new: &Path, restore: bool) -> Result<bool> {
    let link = || std::os::unix::fs::symlink(new, old).context("leaving a link");
    let found = match std::fs::symlink_metadata(old) {
        Ok(found) => found,
        Err(e) if e.kind() == ErrorKind::NotFound && restore => return link().map(|()| true),
        Err(_) => return Ok(false),
    };
    if std::fs::read_link(old).is_ok_and(|target| target == new) {
        return Ok(true);
    }
    // The folder can be in /tmp, where anybody could have made one.
    if !found.is_dir() || found.uid() != crate::current_uid() {
        return Ok(false);
    }
    if !new.exists() {
        std::fs::create_dir_all(new.parent().context("no parent folder")?)?;
        match std::fs::rename(old, new) {
            // The user keeps the old folder on another disk. Leave it there.
            Err(e) if e.kind() == ErrorKind::CrossesDevices => {
                std::os::unix::fs::symlink(old, new).context("linking to the old folder")?;
                return Ok(true);
            }
            result => result?,
        }
    } else if old.canonicalize()? == new.canonicalize()? {
        return Ok(true);
    } else {
        // Both were in use. Sessions have unique names, but do not start
        // something that cannot be finished. The hook script is written again.
        let entries = || anyhow::Ok(std::fs::read_dir(old)?.collect::<Result<Vec<_>, _>>()?);
        for entry in entries()? {
            anyhow::ensure!(
                entry.file_name() == HOOK_SCRIPT
                    || std::fs::symlink_metadata(new.join(entry.file_name())).is_err(),
                "both have {}",
                entry.file_name().display()
            );
        }
        for entry in entries()? {
            std::fs::rename(entry.path(), new.join(entry.file_name()))?;
        }
        std::fs::remove_dir(old)?;
    }
    link()?;
    tracing::info!("moved {} to {}", old.display(), new.display());
    Ok(true)
}

/// Take over the sessions in the old tmux session, if there are any.
pub async fn move_tmux_sessions(new: &str, options: &[&str]) -> Result<()> {
    let old = format!("={NAME}:");
    if !commands::has_session(&old).await? {
        return Ok(());
    }
    let old_option = |new: &str| new.replacen("@harald", "@herald", 1);
    let mut format = String::from("#{pane_id}\t#{window_id}");
    for option in options {
        format.push_str(&format!("\t#{{{}}}", old_option(option)));
    }
    let mut windows = Vec::new();
    for line in commands::list_panes(&old, &format).await? {
        let mut fields = line.split('\t');
        let (Some(pane), Some(window)) = (fields.next(), fields.next()) else { continue };
        let values: Vec<&str> = fields.collect();
        // The first option is the session's id. Without it, the pane is not ours.
        if values.first().is_none_or(|id| id.is_empty()) {
            continue;
        }
        for (option, value) in options.iter().zip(values) {
            commands::set_pane_option(pane, option, value).await?;
        }
        windows.push(window.to_string());
    }
    if windows.is_empty() {
        return Ok(());
    }
    if !commands::has_session(&format!("={new}:")).await? {
        return commands::rename_session(&old, new).await;
    }
    windows.dedup();
    for window in windows {
        commands::move_window(&window, &format!("={new}:")).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_variables_win_over_old_ones() {
        let env = |set: &'static [(&str, &str)]| {
            env_from("BACKEND", |key| {
                set.iter().find(|(k, _)| *k == key).map(|(_, v)| OsString::from(v))
            })
        };
        assert_eq!(env(&[]), None);
        assert_eq!(env(&[("HERALD_BACKEND", "native")]), Some("native".into()));
        assert_eq!(env(&[("HERALD_BACKEND", "a"), ("HARALD_BACKEND", "b")]), Some("b".into()));
        assert_eq!(env(&[("HERALD_BACKEND", "a"), ("HARALD_BACKEND", "")]), Some("a".into()));
    }

    #[test]
    fn old_settings_and_projects_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        assert_eq!(settings_file(dir.path()), path("harald.toml"));
        std::fs::write(path("herald.toml"), "").unwrap();
        assert_eq!(settings_file(dir.path()), path("herald.toml"));
        std::fs::write(path("harald.toml"), "").unwrap();
        assert_eq!(settings_file(dir.path()), path("harald.toml"));

        let new = path("harald/projects.json");
        copy_projects(dir.path(), &new);
        assert!(!new.exists());
        std::fs::create_dir(path("herald")).unwrap();
        std::fs::write(path("herald/projects.json"), "old").unwrap();
        copy_projects(dir.path(), &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "old");
        // Only the first time.
        std::fs::write(&new, "new").unwrap();
        copy_projects(dir.path(), &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "new");
    }

    #[test]
    fn a_moved_folder_can_be_reached_by_both_names() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old/run"), dir.path().join("new/run"));
        assert!(!move_folder(&old, &new, false));
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("a.sock"), "a").unwrap();
        assert!(move_folder(&old, &new, false));
        assert!(new.join("a.sock").exists() && old.join("a.sock").exists());
        assert!(move_folder(&old, &new, false));

        // The old version made the folder again.
        std::fs::remove_file(&old).unwrap();
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("b.sock"), "b").unwrap();
        assert!(move_folder(&old, &new, false));
        for name in ["a.sock", "b.sock"] {
            assert!(new.join(name).exists() && old.join(name).exists(), "{name}");
        }

        // The link was removed, and then the old version made the folder again.
        std::fs::remove_file(&old).unwrap();
        assert!(!move_folder(&old, &new, false));
        assert!(move_folder(&old, &new, true));
        assert!(old.join("a.sock").exists());
        std::fs::remove_file(&old).unwrap();
        std::fs::create_dir(&old).unwrap();
        for folder in [&old, &new] {
            std::fs::write(folder.join(HOOK_SCRIPT), "").unwrap();
        }
        assert!(move_folder(&old, &new, false));

        // Nothing is overwritten or half moved.
        std::fs::remove_file(&old).unwrap();
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join("b.sock"), "other").unwrap();
        std::fs::write(old.join("c.sock"), "c").unwrap();
        assert!(!move_folder(&old, &new, false));
        assert_eq!(std::fs::read_dir(&old).unwrap().count(), 2);
        assert_eq!(std::fs::read_to_string(new.join("b.sock")).unwrap(), "b");

        // The new name can be the link, if the old folder is on another disk.
        std::fs::remove_dir_all(&new).unwrap();
        std::os::unix::fs::symlink(&old, &new).unwrap();
        assert!(move_folder(&old, &new, false));
        assert!(old.join("c.sock").exists());
    }
}

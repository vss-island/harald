//! Remembers the folders sessions were started in, to offer them again.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

const LIMIT: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub path: PathBuf,
    /// Whether its last session got a worktree of its own.
    #[serde(default)]
    pub worktree: bool,
}

/// Folders, the most recently used first.
#[derive(Debug, Default)]
pub struct Projects {
    /// Where they are saved. `None` keeps them in memory only.
    file: Option<PathBuf>,
    list: Vec<Project>,
}

impl Projects {
    pub fn load(file: PathBuf) -> Self {
        let mut projects = Self { file: Some(file), list: Vec::new() };
        projects.reload();
        projects
    }

    /// Read the file again, because another Herald may have changed it.
    pub fn reload(&mut self) {
        let Some(file) = &self.file else { return };
        match std::fs::read(file) {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(list) => self.list = list,
                Err(e) => tracing::warn!("ignoring {}: {e}", file.display()),
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("could not read {}: {e}", file.display()),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Project> {
        self.list.iter()
    }

    pub fn get(&self, path: &Path) -> Option<&Project> {
        self.list.iter().find(|p| p.path == path)
    }

    /// Put a folder at the front and save the list.
    pub fn record(&mut self, path: &Path, worktree: bool) -> Result<()> {
        self.reload();
        self.list.retain(|p| p.path != path);
        self.list.insert(0, Project { path: path.to_path_buf(), worktree });
        self.list.truncate(LIMIT);
        let Some(file) = &self.file else { return Ok(()) };
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).context("creating the data directory")?;
        }
        // Written elsewhere first, so that a crash cannot leave half a file.
        let partial = file.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&partial, serde_json::to_vec_pretty(&self.list)?)
            .context("writing recent projects")?;
        std::fs::rename(&partial, file).context("saving recent projects")
    }
}

/// Words that say little about a task.
const FILLER: &[&str] = &[
    "a", "an", "and", "are", "can", "could", "for", "i", "id", "in", "is", "it", "like", "me",
    "my", "need", "of", "on", "our", "please", "should", "so", "that", "the", "there", "this",
    "to", "us", "want", "we", "with", "would", "you",
];
const NAME_WORDS: usize = 4;
const NAME_LENGTH: usize = 28;

/// A short name for a session after its first message, such as
/// "fix-login-bug-safari", or `None` if the message has no words.
pub fn session_name(message: &str) -> Option<String> {
    let line = message.lines().find(|l| l.chars().any(char::is_alphanumeric))?;
    let words: Vec<String> = line
        .replace(['\'', '’'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let telling: Vec<&String> = words.iter().filter(|w| !FILLER.contains(&w.as_str())).collect();
    let chosen = if telling.is_empty() { words.iter().collect() } else { telling };

    let mut name = String::new();
    for word in chosen.into_iter().take(NAME_WORDS) {
        let length = name.chars().count();
        if length == 0 {
            name = word.chars().take(NAME_LENGTH).collect();
        } else if length + 1 + word.chars().count() <= NAME_LENGTH {
            name = format!("{name}-{word}");
        } else {
            break;
        }
    }
    Some(name)
}

/// Add a number to a name that is already taken.
pub fn unused_name(name: &str, taken: &[&str]) -> String {
    if !taken.contains(&name) {
        return name.to_string();
    }
    (2..).map(|n| format!("{name}-{n}")).find(|n| !taken.contains(&n.as_str())).unwrap_or_default()
}

pub fn folder_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

/// The path with the home directory as `~`.
pub fn short_path(path: &Path) -> String {
    match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

/// Turn what the user typed into the full path of an existing directory.
pub fn resolve_dir(text: &str) -> Result<PathBuf> {
    let text = text.trim();
    let dir = expand_home(text);
    if text.is_empty() || !dir.is_dir() {
        anyhow::bail!("Not a directory: {text:?}");
    }
    let dir = std::path::absolute(dir)?;
    // Without a slash at the end, so that a folder is only remembered once.
    Ok(dir.components().collect())
}

fn expand_home(text: &str) -> PathBuf {
    match (text.strip_prefix('~'), dirs::home_dir()) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            home.join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(text),
    }
}

/// Folders whose path starts with what the user typed.
pub fn folders_starting_with(text: &str) -> Vec<PathBuf> {
    let (dir, prefix) = match text.rsplit_once('/') {
        Some(("", prefix)) => (PathBuf::from("/"), prefix),
        Some((dir, prefix)) => (expand_home(dir), prefix),
        None => return Vec::new(),
    };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            name.starts_with(prefix) && (prefix.starts_with('.') || !name.starts_with('.'))
        })
        .map(|e| e.path())
        // Follows links, unlike the entry's own type.
        .filter(|p| p.is_dir())
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_from_the_telling_words() {
        let name = |message: &str| session_name(message).unwrap();
        assert_eq!(name("Can you please fix the login bug on Safari?"), "fix-login-bug-safari");
        assert_eq!(name("\n  don't crash\nmore"), "dont-crash");
        assert_eq!(name("/review 12"), "review-12");
        assert_eq!(name("this is it"), "this-is-it");
        assert_eq!(name(&"x".repeat(90)).len(), NAME_LENGTH);
        assert_eq!(name("修复登录错误"), "修复登录错误");
        assert_eq!(session_name(" ?!\n"), None);
    }

    #[test]
    fn taken_names_get_a_number() {
        assert_eq!(unused_name("a", &["b"]), "a");
        assert_eq!(unused_name("a", &["a", "a-2"]), "a-3");
    }

    #[test]
    fn projects_are_kept_with_the_latest_first() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("new/projects.json");
        let mut projects = Projects::load(file.clone());
        projects.record(Path::new("/a"), false).unwrap();
        // Another Herald adds one in the meantime.
        Projects::load(file.clone()).record(Path::new("/b"), false).unwrap();
        projects.record(Path::new("/a"), true).unwrap();

        let projects = Projects::load(file.clone());
        let paths: Vec<_> = projects.iter().map(|p| p.path.to_str().unwrap()).collect();
        assert_eq!(paths, ["/a", "/b"]);
        assert!(projects.get(Path::new("/a")).unwrap().worktree);

        std::fs::write(&file, "garbage").unwrap();
        assert_eq!(Projects::load(file).iter().count(), 0);
    }

    #[test]
    fn folders_are_completed() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["one", "only", "two", ".hidden"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("on-file"), "").unwrap();
        let names = |typed: &str| -> Vec<String> {
            let found = folders_starting_with(&format!("{}/{typed}", dir.path().display()));
            found.iter().map(|p| folder_name(p)).collect()
        };
        assert_eq!(names("on"), ["one", "only"]);
        assert_eq!(names(""), ["one", "only", "two"]);
        assert_eq!(names(".h"), [".hidden"]);
        assert!(folders_starting_with("no-slash").is_empty());

        let slash = format!("{}/one/", dir.path().display());
        assert_eq!(resolve_dir(&slash).unwrap(), dir.path().join("one"));
    }
}

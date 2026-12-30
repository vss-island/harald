//! Runs git to collect the changes in a session's directory.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use super::parse::{parse, Diff};

/// Larger diffs are cut off here, to keep the view responsive.
const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Herald writes its hooks here, so an untracked copy is not the session's work.
pub const HOOK_SETTINGS: &str = ":(exclude,glob)**/.claude/settings.local.json";

/// What to compare the files with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The last commit.
    Uncommitted,
    /// The point where the branch left the branch it came from.
    Branch,
}

impl Scope {
    pub fn toggled(self) -> Self {
        match self {
            Scope::Uncommitted => Scope::Branch,
            Scope::Branch => Scope::Uncommitted,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedDiff {
    pub diff: Diff,
    /// What the files are compared with, for the title.
    pub base: String,
    /// New files and folders that git could not show.
    pub skipped: usize,
}

fn git(dir: &Path) -> Command {
    let mut cmd = Command::new("git");
    // Never wait for or take locks that the session's own git commands need.
    cmd.current_dir(dir).env("GIT_OPTIONAL_LOCKS", "0").kill_on_drop(true);
    cmd
}

async fn run(cmd: &mut Command) -> Result<String> {
    let output = cmd.output().await.context("running git")?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Collect the changes in `dir`, new files included.
///
/// `source_repo` is the checkout a session's worktree was made from.
pub async fn load(dir: &Path, source_repo: Option<&Path>, scope: Scope) -> Result<LoadedDiff> {
    let root = PathBuf::from(run(git(dir).args(["rev-parse", "--show-toplevel"])).await?);
    let head = run(git(&root).args(["rev-parse", "--verify", "--quiet", "HEAD"])).await.ok();
    let (target, base) = match (head, scope) {
        // No commits yet: compare with an empty tree.
        (None, _) => (
            run(git(&root).args(["hash-object", "-t", "tree", "/dev/null"])).await?,
            "nothing committed yet".to_string(),
        ),
        (Some(_), Scope::Uncommitted) => ("HEAD".to_string(), "last commit".to_string()),
        (Some(_), Scope::Branch) => branch_base(&root, source_repo).await?,
    };

    // git only shows new files that are in the index. Mark them in a copy of
    // the index, so the session's own index is left alone.
    let index = run(git(&root).args(["rev-parse", "--git-path", "index"])).await?;
    let scratch = Scratch::copy(&root.join(index)).await?;
    let new_files = list_new_files(&root, Some(&scratch.0)).await?;
    let mut skipped = new_files.skipped;
    if new_files.count > 0 {
        let mut add = git(&root);
        add.env("GIT_INDEX_FILE", &scratch.0);
        if new_files.add_with(add, &["--intent-to-add"]).await.is_err() {
            // For example, a file was deleted in the meantime. The changes to
            // files that git already knows are still worth showing.
            skipped += new_files.count;
        }
    }

    let mut child = git(&root)
        .env("GIT_INDEX_FILE", &scratch.0)
        .args(["-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff"])
        .args(["--submodule=short", "--no-textconv", "--find-renames", "--src-prefix=a/", "--dst-prefix=b/"])
        .args([target.as_str(), "--"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running git diff")?;
    let mut bytes = Vec::new();
    let stdout = child.stdout.take().context("reading git diff")?;
    stdout.take(MAX_BYTES + 1).read_to_end(&mut bytes).await?;
    let truncated = bytes.len() as u64 > MAX_BYTES;
    if truncated {
        bytes.truncate(MAX_BYTES as usize);
        let _ = child.kill().await;
    } else if !child.wait().await?.success() {
        anyhow::bail!("git diff failed");
    }
    let mut diff = parse(&String::from_utf8_lossy(&bytes));
    diff.truncated = truncated;
    Ok(LoadedDiff { diff, base, skipped })
}

/// Files that are not in the index and not ignored.
pub struct NewFiles {
    /// Names that git can add, each ending with a zero byte.
    names: Vec<u8>,
    pub count: usize,
    /// Entries that git cannot add, such as repositories inside this one and
    /// unreadable files. It refuses to add anything if one is in the list.
    pub skipped: usize,
}

/// List new files, compared with the index at `index` or the usual one.
pub async fn list_new_files(root: &Path, index: Option<&Path>) -> Result<NewFiles> {
    let mut list = git(root);
    if let Some(index) = index {
        list.env("GIT_INDEX_FILE", index);
    }
    let output = list
        .args(["ls-files", "--others", "--exclude-standard", "-z", "--", ".", HOOK_SETTINGS])
        .output()
        .await
        .context("running git")?;
    if !output.status.success() {
        anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    let root = root.to_path_buf();
    let files = tokio::task::spawn_blocking(move || {
        let mut files = NewFiles { names: Vec::new(), count: 0, skipped: 0 };
        for name in output.stdout.split(|&b| b == 0).filter(|n| !n.is_empty()) {
            let path = root.join(OsStr::from_bytes(name));
            if !name.ends_with(b"/") && (path.is_symlink() || std::fs::File::open(&path).is_ok()) {
                files.names.extend_from_slice(name);
                files.names.push(0);
                files.count += 1;
            } else {
                files.skipped += 1;
            }
        }
        files
    })
    .await?;
    Ok(files)
}

impl NewFiles {
    /// Add the files, using a prepared `git` command.
    pub async fn add(&self, git: Command) -> Result<()> {
        self.add_with(git, &[]).await
    }

    async fn add_with(&self, mut git: Command, options: &[&str]) -> Result<()> {
        let mut child = git
            .env("GIT_LITERAL_PATHSPECS", "1")
            .arg("add")
            .args(options)
            .args(["--pathspec-from-file=-", "--pathspec-file-nul"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("running git add")?;
        let mut stdin = child.stdin.take().context("writing to git add")?;
        // A failed write shows in the exit status.
        let _ = stdin.write_all(&self.names).await;
        drop(stdin);
        let output = child.wait_with_output().await?;
        if !output.status.success() {
            anyhow::bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
        }
        Ok(())
    }
}

/// The commit the branch started from, and the name of what it came from.
pub async fn branch_base(root: &Path, source_repo: Option<&Path>) -> Result<(String, String)> {
    let mut candidates = Vec::new();
    // A session's worktree starts at whatever its source checkout had.
    if let Some(source) = source_repo {
        if let Ok(commit) = run(git(source).args(["rev-parse", "HEAD"])).await {
            let name = run(git(source).args(["rev-parse", "--abbrev-ref", "HEAD"])).await;
            candidates.push((commit, name.unwrap_or_else(|_| "source".to_string())));
        }
    }
    for name in ["origin/HEAD", "origin/main", "origin/master", "main", "master"] {
        candidates.push((name.to_string(), name.to_string()));
    }
    for (commit, name) in candidates {
        if let Ok(base) = run(git(root).args(["merge-base", "HEAD", &commit])).await {
            return Ok((base, name));
        }
    }
    anyhow::bail!("no branch to compare with was found")
}

/// A temporary index file, deleted when dropped.
struct Scratch(PathBuf);

impl Scratch {
    async fn copy(index: &Path) -> Result<Self> {
        let path = std::env::temp_dir().join(format!("herald-index-{}", uuid::Uuid::new_v4()));
        let scratch = Self(path);
        match tokio::fs::copy(index, &scratch.0).await {
            Ok(_) => {}
            // A new repository has no index until something is added.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("copying the git index"),
        }
        Ok(scratch)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::remove_file(self.0.with_extension("lock"));
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::diff::parse::FileStatus;

    pub fn sh(dir: &Path, script: &str) -> String {
        let out = std::process::Command::new("sh")
            .args(["-ec", script])
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        sh(
            dir.path(),
            "git init -q -b main; git config user.email t@example.com; git config user.name t
             mkdir sub; echo one > a.txt; echo x > sub/b.txt; git add .; git commit -qm first",
        );
        dir
    }

    fn names(d: &LoadedDiff) -> Vec<&str> {
        d.diff.files.iter().map(|f| f.path.as_str()).collect()
    }

    #[tokio::test]
    async fn uncommitted_includes_staged_unstaged_and_new_files() {
        let dir = repo();
        sh(
            dir.path(),
            "echo two >> a.txt; echo y > sub/b.txt; git add sub/b.txt; echo n > 'new file.txt'
             mkdir .claude; echo '{}' > .claude/settings.local.json; echo k > .gitignore; echo i > k",
        );
        let before = sh(dir.path(), "git status --porcelain");
        // Also works from a directory inside the repository.
        let loaded = load(&dir.path().join("sub"), None, Scope::Uncommitted).await.unwrap();
        assert_eq!(names(&loaded), [".gitignore", "a.txt", "new file.txt", "sub/b.txt"]);
        assert_eq!(loaded.diff.files[2].status, FileStatus::Added);
        assert_eq!(sh(dir.path(), "git status --porcelain"), before, "the index changed");
    }

    #[tokio::test]
    async fn branch_scope_compares_a_worktree_with_its_source() {
        let dir = repo();
        let wt = dir.path().join("wt");
        sh(
            dir.path(),
            "git checkout -qb feature; echo f > feature.txt; git add .; git commit -qm feature
             git worktree add -q -b herald/x wt HEAD
             echo later > later.txt; git add later.txt; git commit -qm later",
        );
        sh(&wt, "echo c > c.txt; git add .; git commit -qm c; echo d > d.txt");
        let loaded = load(&wt, Some(dir.path()), Scope::Branch).await.unwrap();
        assert_eq!(names(&loaded), ["c.txt", "d.txt"]);
        assert_eq!(loaded.base, "feature");
        let loaded = load(&wt, Some(dir.path()), Scope::Uncommitted).await.unwrap();
        assert_eq!(names(&loaded), ["d.txt"]);
        // Without a source checkout, it falls back to the main branch.
        let loaded = load(&wt, None, Scope::Branch).await.unwrap();
        assert_eq!(loaded.base, "main");
        assert_eq!(names(&loaded), ["c.txt", "d.txt", "feature.txt"]);
    }

    #[tokio::test]
    async fn repository_without_commits() {
        let dir = tempfile::tempdir().unwrap();
        sh(dir.path(), "git init -q; echo a > a.txt");
        let loaded = load(dir.path(), None, Scope::Uncommitted).await.unwrap();
        assert_eq!(names(&loaded), ["a.txt"]);
    }

    #[tokio::test]
    async fn outside_a_repository_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = load(dir.path(), None, Scope::Uncommitted).await.unwrap_err();
        assert!(err.to_string().contains("not a git repository"), "{err}");
    }

    #[tokio::test]
    async fn user_diff_settings_do_not_change_the_result() {
        let dir = repo();
        sh(
            dir.path(),
            "git config diff.noprefix true; git config diff.mnemonicPrefix true
             git config color.ui always; git config diff.external false; echo two >> a.txt",
        );
        let loaded = load(dir.path(), None, Scope::Uncommitted).await.unwrap();
        assert_eq!(names(&loaded), ["a.txt"]);
        assert_eq!((loaded.diff.added(), loaded.diff.removed()), (1, 0));
    }

    #[tokio::test]
    async fn entries_git_cannot_add_do_not_hide_the_rest() {
        let dir = repo();
        sh(
            dir.path(),
            "echo two >> a.txt; echo n > '*.txt'; ln -s nowhere link; git init -q empty; echo x > empty/x
             git clone -q . nested",
        );
        let loaded = load(dir.path(), None, Scope::Uncommitted).await.unwrap();
        assert_eq!(names(&loaded), ["*.txt", "a.txt", "link"]);
        assert_eq!(loaded.skipped, 2);
    }

    #[tokio::test]
    async fn submodule_changes_are_shown_whatever_the_settings() {
        let dir = repo();
        sh(
            dir.path(),
            "git clone -q . nested; git add nested 2> /dev/null; git commit -qm nested
             git config diff.submodule log
             cd nested; git config user.email t@example.com; git config user.name t
             git commit -q --allow-empty -m more",
        );
        let loaded = load(dir.path(), None, Scope::Uncommitted).await.unwrap();
        assert_eq!(names(&loaded), ["nested"]);
    }
}

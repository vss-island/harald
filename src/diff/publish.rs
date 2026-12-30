//! Commits a session's changes, pushes them and opens a pull request.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result};
use tokio::process::Command;

use super::load::{branch_base, list_new_files, HOOK_SETTINGS};

/// How far to go. Each step includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd)]
pub enum Step {
    Commit,
    Push,
    PullRequest,
}

/// A command that acts for the user, unlike the ones that only read.
fn command(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir)
        .stdin(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .kill_on_drop(true);
    crate::with_user_umask(cmd.as_std_mut());
    // SAFETY: `setsid` is safe to call between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            // Without a terminal, a password prompt fails instead of drawing
            // over Herald and waiting for an answer.
            libc::setsid();
            Ok(())
        });
    }
    cmd
}

/// Run a command and return what it prints.
async fn run(cmd: &mut Command) -> Result<String> {
    let program = cmd.as_std().get_program().to_string_lossy().into_owned();
    let output = match cmd.output().await {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!("{program} is not installed")
        }
        output => output.with_context(|| format!("running {program}"))?,
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Commit hooks may use either.
        let message = if stderr.trim().is_empty() { stdout } else { stderr };
        anyhow::bail!("{}", message.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Do every step up to `step`, and say what was done.
///
/// `source_repo` is the checkout a session's worktree was made from.
pub async fn publish(
    dir: &Path,
    source_repo: Option<&Path>,
    title: &str,
    step: Step,
) -> Result<String> {
    let git = |root: &Path| command("git", root);
    let root = PathBuf::from(run(git(dir).args(["rev-parse", "--show-toplevel"])).await?);

    // Check what can be checked before changing anything.
    let branch = run(git(&root).args(["symbolic-ref", "--short", "--quiet", "HEAD"])).await.ok();
    if step >= Step::Push {
        let branch = branch.as_deref().context("the session is not on a branch")?;
        if run(git(&root).args(["remote", "get-url", "origin"])).await.is_err() {
            anyhow::bail!("the repository has no remote named origin");
        }
        if is_main_branch(&root, branch).await {
            anyhow::bail!("not pushing straight to {branch}. Use a session with its own worktree");
        }
    }
    if !run(git(&root).args(["ls-files", "--unmerged"])).await?.is_empty() {
        anyhow::bail!("there are merge conflicts to resolve first");
    }

    let mut done = Vec::new();
    match commit(&root, title).await? {
        Some(summary) => done.push(summary),
        None if step == Step::Commit => anyhow::bail!("there is nothing to commit"),
        None => {}
    }
    let Some(branch) = branch.filter(|_| step >= Step::Push) else {
        return Ok(done.join("\n"));
    };

    let pushed = run(git(&root).args(["push", "--set-upstream", "origin", &branch])).await;
    pushed.map_err(|e| after(&done, "could not push", e))?;
    done.push(format!("Pushed {branch}"));

    if step == Step::PullRequest {
        let url = pull_request(&root, source_repo, &branch, title).await;
        done.push(url.map_err(|e| after(&done, "could not open a pull request", e))?);
    }
    Ok(done.join("\n"))
}

/// Say which steps worked before the one that failed.
fn after(done: &[String], what: &str, error: anyhow::Error) -> anyhow::Error {
    let done: String = done.iter().map(|d| format!("{d}\n")).collect();
    anyhow::anyhow!("{done}{what}: {error:#}")
}

async fn is_main_branch(root: &Path, branch: &str) -> bool {
    if matches!(branch, "main" | "master") {
        return true;
    }
    let head = ["symbolic-ref", "--short", "--quiet", "refs/remotes/origin/HEAD"];
    run(command("git", root).args(head)).await.is_ok_and(|h| h == format!("origin/{branch}"))
}

/// Commit all changes, new files included. Returns `None` if there are none.
async fn commit(root: &Path, title: &str) -> Result<Option<String>> {
    let git = || command("git", root);
    run(git().args(["add", "--update", "--", ".", HOOK_SETTINGS])).await?;
    let new_files = list_new_files(root, None).await?;
    if new_files.count > 0 {
        new_files.add(command("git", root)).await?;
    }
    // Fails if something is staged.
    if run(git().args(["diff", "--cached", "--quiet"])).await.is_ok() {
        return Ok(None);
    }
    run(git().args(["commit", "--quiet", "--message", title])).await?;
    let id = run(git().args(["rev-parse", "--short", "HEAD"])).await?;
    let mut summary = format!("Committed {id}");
    if new_files.skipped > 0 {
        summary.push_str(" (without some new files or folders that git cannot add)");
    }
    Ok(Some(summary))
}

/// Open a pull request, or find the one that is open. Returns its address.
async fn pull_request(
    root: &Path,
    source_repo: Option<&Path>,
    branch: &str,
    title: &str,
) -> Result<String> {
    let gh = || command("gh", root);
    let existing = run(gh()
        .args(["pr", "list", "--state", "open", "--json", "url", "--jq", ".[].url"])
        .args(["--head", branch]))
    .await?;
    if let Some(url) = existing.lines().next() {
        return Ok(format!("Updated {url}"));
    }

    let (base_commit, base_name) = branch_base(root, source_repo).await?;
    let range = format!("{base_commit}..HEAD");
    let body = run(command("git", root).args(["log", "--reverse", "--format=- %s", &range])).await?;
    let mut create = gh();
    create.args(["pr", "create", "--head", branch, "--title", title, "--body", &body]);
    // A session can start from a branch that only exists here. GitHub's
    // default branch is the best guess then.
    let remote_base = format!("refs/remotes/origin/{base_name}");
    let on_remote = ["rev-parse", "--verify", "--quiet", &remote_base];
    if base_name != branch && run(command("git", root).args(on_remote)).await.is_ok() {
        create.args(["--base", &base_name]);
    }
    let output = run(&mut create).await?;
    Ok(format!("Opened {}", output.lines().last().unwrap_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::load::tests::{repo, sh};

    /// A repository with a remote, and a worktree of it with changes.
    fn worktree() -> (tempfile::TempDir, PathBuf) {
        let dir = repo();
        sh(
            dir.path(),
            "git init -q --bare remote.git; git remote add origin \"$PWD/remote.git\"
             git push -q origin main; git worktree add -q -b herald/x wt HEAD",
        );
        let wt = dir.path().join("wt");
        sh(
            &wt,
            "echo two >> a.txt; rm sub/b.txt; echo n > '*new'; mkdir .claude
             echo '{}' > .claude/settings.local.json; git init -q empty",
        );
        (dir, wt)
    }

    #[tokio::test]
    async fn commits_everything_except_herald_hooks() {
        let (_dir, wt) = worktree();
        let done = publish(&wt, None, "my title", Step::Commit).await.unwrap();
        assert!(done.contains("Committed ") && done.contains("without some new"), "{done}");
        let log = sh(&wt, "git log -1 --format=%s --name-status");
        assert_eq!(log, "my title\n\nA\t*new\nM\ta.txt\nD\tsub/b.txt\n");
        let err = publish(&wt, None, "again", Step::Commit).await.unwrap_err();
        assert!(err.to_string().contains("nothing to commit"));
    }

    #[tokio::test]
    async fn pushes_the_branch() {
        let (dir, wt) = worktree();
        let done = publish(&wt, None, "t", Step::Push).await.unwrap();
        assert!(done.ends_with("Pushed herald/x"), "{done}");
        let same = "test $(git rev-parse HEAD) = $(git -C ../remote.git rev-parse herald/x)";
        sh(&wt, same);

        // A clean session can still be pushed, and a failure says what worked.
        publish(&wt, None, "t", Step::Push).await.unwrap();
        sh(dir.path(), "rm -r remote.git; echo more >> wt/a.txt");
        let err = publish(&wt, None, "t", Step::Push).await.unwrap_err().to_string();
        assert!(err.starts_with("Committed ") && err.contains("could not push"), "{err}");
    }

    #[tokio::test]
    async fn refuses_before_changing_anything() {
        let (dir, wt) = worktree();
        sh(dir.path(), "echo two >> a.txt");
        let err = publish(dir.path(), None, "t", Step::Push).await.unwrap_err();
        assert!(err.to_string().contains("not pushing straight to main"), "{err}");
        sh(&wt, "git remote remove origin");
        let err = publish(&wt, None, "t", Step::PullRequest).await.unwrap_err();
        assert!(err.to_string().contains("no remote"), "{err}");
        assert_eq!(sh(&wt, "git log --format=%s"), "first\n");
        assert_eq!(sh(&wt, "git diff --cached --name-only"), "");
    }

    #[tokio::test]
    async fn does_not_commit_conflict_markers() {
        let dir = repo();
        sh(
            dir.path(),
            "git checkout -qb other; echo 1 > a.txt; git commit -qam 1; git checkout -q main
             echo 2 > a.txt; git commit -qam 2; git merge -q other > /dev/null || true",
        );
        let err = publish(dir.path(), None, "t", Step::Commit).await.unwrap_err();
        assert!(err.to_string().contains("merge conflicts"), "{err}");
    }

    #[tokio::test]
    async fn a_failing_commit_hook_is_reported() {
        let (dir, wt) = worktree();
        sh(
            dir.path(),
            "printf '#!/bin/sh\\necho lint failed\\nexit 1\\n' > .git/hooks/pre-commit
             chmod +x .git/hooks/pre-commit",
        );
        let err = publish(&wt, None, "t", Step::Commit).await.unwrap_err();
        assert_eq!(err.to_string(), "lint failed");
    }
}

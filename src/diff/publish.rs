//! Commits a session's changes, pushes them and opens a pull request.
//!
//! This happens in two parts, so that the user sees what will leave their
//! computer first: `prepare` looks and changes nothing, and `publish` does
//! what was shown, or stops if anything is different by then.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::load::{branch_base, list_new_files, Scratch, ADD_NAMES};

const HOOK_SETTINGS: &str = ":(glob)**/.claude/settings.local.json";
/// How long a stopped command gets to clean up after itself.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// How far to go. Each step includes the ones before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd)]
pub enum Step {
    Commit,
    Push,
    PullRequest,
}

/// What `publish` is going to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub title: String,
    pub step: Step,
    /// Files to commit, each with a letter for the kind of change. New ones
    /// come first.
    pub files: Vec<String>,
    /// New files and folders that git cannot add.
    pub skipped: usize,
    /// Titles of commits that already exist here and will be pushed too.
    pub earlier_commits: Vec<String>,
    /// Where it goes, if it leaves this computer.
    pub target: Option<String>,
    root: PathBuf,
    branch: Option<String>,
    /// The repository for the pull request, as `gh` wants it.
    repo: Option<String>,
    head: Option<String>,
    /// Identifies the exact content that will be committed.
    tree: String,
}

#[cfg(test)]
impl Plan {
    pub fn example() -> Self {
        Self {
            title: "Fix it".into(),
            step: Step::PullRequest,
            files: Vec::new(),
            skipped: 0,
            earlier_commits: Vec::new(),
            target: Some("herald/x on github.com/a/b (public)".into()),
            root: PathBuf::new(),
            branch: None,
            repo: None,
            head: None,
            tree: String::new(),
        }
    }
}

/// What has been done so far. Still readable after the work was stopped.
pub type Log = Arc<Mutex<Vec<String>>>;

/// Ends the log line of a step that has started and not finished.
const UNFINISHED: &str = "...";

/// What the log says after the work was stopped.
pub fn stopped(log: &Log) -> String {
    let mut text = log.lock().unwrap().join("\n");
    let note = if text.ends_with(UNFINISHED) {
        "Stopped. The last step may already have gone through"
    } else {
        "Stopped"
    };
    if !text.is_empty() {
        text.push('\n');
    }
    text + note
}

/// A running command and everything it started. Stops them when dropped.
struct Group(Option<libc::pid_t>);

impl Drop for Group {
    fn drop(&mut self) {
        let Some(pid) = self.0 else { return };
        // git removes its lock files on SIGTERM, but cannot on SIGKILL.
        // SAFETY: plain signal calls to a group this process started.
        unsafe { libc::killpg(pid, libc::SIGTERM) };
        std::thread::spawn(move || {
            std::thread::sleep(STOP_GRACE);
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        });
    }
}

/// A command that acts for the user, unlike the ones that only read.
fn command(program: &str, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir).env("GIT_TERMINAL_PROMPT", "0").env("GH_PROMPT_DISABLED", "1");
    crate::with_user_umask(cmd.as_std_mut());
    // SAFETY: `setsid` is safe to call between fork and exec.
    unsafe {
        cmd.pre_exec(|| {
            // Without a terminal, a password prompt fails instead of drawing
            // over Herald and waiting for an answer. This also puts the
            // command in its own process group.
            libc::setsid();
            Ok(())
        });
    }
    cmd
}

fn git(dir: &Path) -> Command {
    command("git", dir)
}

/// Run a command and return what it prints.
async fn run(cmd: &mut Command) -> Result<String> {
    run_with_input(cmd, &[]).await
}

async fn run_with_input(cmd: &mut Command, input: &[u8]) -> Result<String> {
    let program = cmd.as_std().get_program().to_string_lossy().into_owned();
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            anyhow::bail!("{program} is not installed")
        }
        child => child.with_context(|| format!("running {program}"))?,
    };
    let mut group = Group(child.id().map(|pid| pid as libc::pid_t));
    let mut stdin = child.stdin.take().context("writing to a command")?;
    // A failed write shows in the exit status.
    let _ = stdin.write_all(input).await;
    drop(stdin);
    let output = child.wait_with_output().await?;
    group.0 = None;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Commit hooks may use either.
        let message = if stderr.trim().is_empty() { stdout } else { stderr };
        anyhow::bail!("{}", message.trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn lines(text: String) -> Vec<String> {
    text.lines().map(str::to_string).collect()
}

/// Work out what publishing would do, without changing anything.
pub async fn prepare(dir: &Path, title: &str, step: Step) -> Result<Plan> {
    let root = PathBuf::from(run(git(dir).args(["rev-parse", "--show-toplevel"])).await?);
    if !run(git(&root).args(["ls-files", "--unmerged"])).await?.is_empty() {
        anyhow::bail!("there are merge conflicts to resolve first");
    }
    let (branch, head) = position(&root).await;

    let mut plan = Plan {
        title: title.to_string(),
        step,
        files: Vec::new(),
        skipped: 0,
        earlier_commits: Vec::new(),
        target: None,
        root,
        branch,
        repo: None,
        head,
        tree: String::new(),
    };
    let root = &plan.root;
    if step >= Step::Push {
        let branch = plan.branch.as_deref().context("the session is not on a branch")?;
        let Ok(url) = run(git(root).args(["remote", "get-url", "--push", "origin"])).await else {
            anyhow::bail!("the repository has no remote named origin");
        };
        refuse_main_branch(root, branch).await?;
        plan.target = Some(format!("{branch} on {}", without_password(&url)));
        if step == Step::PullRequest {
            let (repo, label) = github_repo(root, &url).await?;
            plan.target = Some(format!("{branch} on {label}"));
            plan.repo = Some(repo);
        }
        if plan.head.is_some() {
            let unpushed = ["log", "--format=%s", "HEAD", "--not", "--remotes=origin"];
            plan.earlier_commits = lines(run(git(root).args(unpushed)).await?);
        }
    }

    // Stage into a copy of the index, so the session's own is left alone.
    let scratch;
    (scratch, plan.skipped) = stage_in_scratch(root).await?;
    let in_scratch = || {
        let mut cmd = git(root);
        cmd.env("GIT_INDEX_FILE", &scratch.0);
        cmd
    };
    plan.tree = run(in_scratch().arg("write-tree")).await?;
    let mut list = in_scratch();
    list.args(["-c", "core.quotePath=false", "diff", "--cached", "--name-status", "--no-renames"]);
    plan.files = lines(run(&mut list).await?.replace('\t', " "));
    plan.files.sort_by_key(|f| !f.starts_with('A'));

    if plan.files.is_empty() && step == Step::Commit {
        anyhow::bail!("there is nothing to commit");
    }
    Ok(plan)
}

/// Do what was planned. Every finished step is added to `log`.
///
/// `source_repo` is the checkout a session's worktree was made from.
pub async fn publish(plan: &Plan, source_repo: Option<&Path>, log: &Log) -> Result<()> {
    let root = &plan.root;
    let done = |what: String| log.lock().unwrap().push(what);
    // For steps that can take effect elsewhere even if they are stopped.
    let start = |what: String| done(format!("{what}{UNFINISHED}"));
    let finish = |what: String| *log.lock().unwrap().last_mut().unwrap() = what;
    const CHANGED: &str = "the session changed something in the meantime. Please look again";

    if position(root).await != (plan.branch.clone(), plan.head.clone()) {
        anyhow::bail!(CHANGED);
    }
    if !plan.files.is_empty() {
        // Compare in a copy of the index first. A refusal must not leave
        // things staged that the session would then commit.
        let (scratch, _) = stage_in_scratch(root).await?;
        let mut tree = git(root);
        tree.env("GIT_INDEX_FILE", &scratch.0).arg("write-tree");
        if run(&mut tree).await? != plan.tree {
            anyhow::bail!(CHANGED);
        }
        stage(root, None).await?;
        run(git(root).args(["commit", "--quiet", "--message", &plan.title])).await?;
        let id = run(git(root).args(["rev-parse", "--short", "HEAD"])).await?;
        done(format!("Committed {id}"));
        // A commit hook or the session may have added to it.
        if run(git(root).args(["rev-parse", "HEAD^{tree}"])).await? != plan.tree {
            const DIFFERENT: &str = "The commit differs from what was shown. A commit hook or \
                                     the session changed it";
            if plan.step >= Step::Push {
                anyhow::bail!("{DIFFERENT}. Nothing was pushed. Please look again");
            }
            done(DIFFERENT.to_string());
        }
    }
    let Some(branch) = plan.branch.as_deref().filter(|_| plan.step >= Step::Push) else {
        return Ok(());
    };

    // Name both sides in full. Otherwise the user's settings can send the
    // branch to another one, even to main.
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    start(format!("Pushing {branch}"));
    run(git(root).args(["push", "--set-upstream", "origin", &refspec]))
        .await
        .context("could not push")?;
    finish(format!("Pushed {branch}"));

    if let Some(repo) = &plan.repo {
        start("Opening a pull request".to_string());
        let url = pull_request(root, repo, source_repo, branch, &plan.title).await;
        finish(url.context("could not open a pull request")?);
    }
    Ok(())
}

/// Stage into a copy of the index. Also returns how much was skipped.
async fn stage_in_scratch(root: &Path) -> Result<(Scratch, usize)> {
    let index = run(git(root).args(["rev-parse", "--git-path", "index"])).await?;
    let scratch = Scratch::copy(&root.join(index)).await?;
    let skipped = stage(root, Some(&scratch.0)).await?;
    Ok((scratch, skipped))
}

/// The current branch and commit, where there are any.
async fn position(root: &Path) -> (Option<String>, Option<String>) {
    let branch = run(git(root).args(["symbolic-ref", "--short", "--quiet", "HEAD"])).await.ok();
    let head = run(git(root).args(["rev-parse", "--verify", "--quiet", "HEAD"])).await.ok();
    (branch, head)
}

/// Fail if `branch` is the remote's default branch, or if that is unknown.
async fn refuse_main_branch(root: &Path, branch: &str) -> Result<()> {
    let answer = run(git(root).args(["ls-remote", "--symref", "origin", "HEAD"]))
        .await
        .context("could not reach the remote")?;
    // The answer has a line like `ref: refs/heads/main<tab>HEAD`, unless the
    // remote is still empty.
    let default = answer
        .lines()
        .find_map(|l| l.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD"));
    if default == Some(branch) || matches!(branch, "main" | "master") {
        anyhow::bail!("not pushing straight to {branch}. Use a session with its own worktree");
    }
    if default.is_none() && !answer.is_empty() {
        anyhow::bail!("could not tell which branch is the remote's main one");
    }
    Ok(())
}

/// Leave out a user name and password that are part of an address.
fn without_password(url: &str) -> String {
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let end = rest.find('/').unwrap_or(rest.len());
            let host = rest[..end].rfind('@').map_or(0, |i| i + 1);
            format!("{scheme}://{}", &rest[host..])
        }
        None => url.to_string(),
    }
}

/// The GitHub repository at `url`, as `gh --repo` wants it and for the user.
///
/// Without this, `gh` may choose the parent project of a fork.
async fn github_repo(root: &Path, url: &str) -> Result<(String, String)> {
    let fields = ["--json", "url,visibility", "--jq", ".url + \" \" + .visibility"];
    let answer = run(command("gh", root).args(["repo", "view", url]).args(fields))
        .await
        .context("could not find the GitHub repository")?;
    let (url, visibility) = answer.split_once(' ').context("unexpected answer from gh")?;
    let repo = url.trim_start_matches("https://").to_string();
    let label = format!("{repo} ({})", visibility.to_lowercase());
    Ok((repo, label))
}

/// Add all changes, new files included, to the index at `index` or the usual
/// one. Returns how many new files and folders git cannot add.
async fn stage(root: &Path, index: Option<&Path>) -> Result<usize> {
    let git = || {
        let mut cmd = git(root);
        if let Some(index) = index {
            cmd.env("GIT_INDEX_FILE", index);
        }
        cmd
    };
    // Leave Herald's hooks as the last commit has them, even if the session
    // staged them. git fails on a pattern that matches nothing.
    let list_hooks = || async { run(git().args(["ls-files", "--", HOOK_SETTINGS])).await };
    let had_hooks = !list_hooks().await?.is_empty();
    run(git().args(["add", "--update"])).await?;
    if had_hooks || !list_hooks().await?.is_empty() {
        run(git().args(["reset", "--quiet", "--", HOOK_SETTINGS])).await?;
    }
    let new_files = list_new_files(root, index).await?;
    if new_files.count > 0 {
        let mut add = git();
        add.env("GIT_LITERAL_PATHSPECS", "1").args(ADD_NAMES);
        run_with_input(&mut add, &new_files.names).await?;
    }
    Ok(new_files.skipped)
}

/// Open a pull request, or find the one that is open. Says which.
async fn pull_request(
    root: &Path,
    repo: &str,
    source_repo: Option<&Path>,
    branch: &str,
    title: &str,
) -> Result<String> {
    let gh = |action: &str| {
        let mut cmd = command("gh", root);
        cmd.args(["pr", action, "--repo", repo, "--head", branch]);
        cmd
    };
    // Someone's fork can have a branch with the same name.
    let own = ".[] | select(.isCrossRepository | not) | .url";
    let existing = run(gh("list")
        .args(["--state", "open", "--json", "url,isCrossRepository", "--jq", own]))
    .await?;
    if let Some(url) = existing.lines().next() {
        return Ok(format!("Updated {url}"));
    }

    let (base_commit, base_name) = branch_base(root, source_repo).await?;
    let range = format!("{base_commit}..HEAD");
    let body = run(git(root).args(["log", "--reverse", "--format=- %s", &range])).await?;
    let mut create = gh("create");
    create.args(["--title", title, "--body", &body]);
    // A session can start from a branch that only exists here, or from no
    // branch at all. GitHub's default branch is the best guess then.
    let base = base_name.strip_prefix("origin/").unwrap_or(&base_name);
    let on_remote = format!("refs/remotes/origin/{base}");
    if base != "HEAD"
        && base != branch
        && run(git(root).args(["rev-parse", "--verify", "--quiet", &on_remote])).await.is_ok()
    {
        create.args(["--base", base]);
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
            "git init -q --bare -b main remote.git; git remote add origin \"$PWD/remote.git\"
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

    async fn go(dir: &Path, title: &str, step: Step) -> Result<String> {
        let plan = prepare(dir, title, step).await?;
        let log = Log::default();
        let result = publish(&plan, None, &log).await;
        let done = log.lock().unwrap().join("\n");
        result.map(|()| done.clone()).with_context(|| done)
    }

    async fn refusal(dir: &Path, step: Step) -> String {
        format!("{:#}", go(dir, "t", step).await.unwrap_err())
    }

    #[tokio::test]
    async fn commits_everything_except_herald_hooks() {
        let (_dir, wt) = worktree();
        // The session may have staged things, the hooks included.
        sh(&wt, "git add a.txt .claude");
        let before = sh(&wt, "git status --porcelain");
        let plan = prepare(&wt, "my title", Step::Commit).await.unwrap();
        assert_eq!(plan.files, ["A *new", "M a.txt", "D sub/b.txt"]);
        assert_eq!((plan.skipped, &plan.target), (1, &None));
        assert_eq!(sh(&wt, "git status --porcelain"), before, "looking changed something");

        publish(&plan, None, &Log::default()).await.unwrap();
        let log = sh(&wt, "git log -1 --format=%s --name-status");
        assert_eq!(log, "my title\n\nA\t*new\nM\ta.txt\nD\tsub/b.txt\n");
        assert!(wt.join(".claude/settings.local.json").exists());
        assert!(refusal(&wt, Step::Commit).await.contains("nothing to commit"));
    }

    #[tokio::test]
    async fn first_commit_of_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        sh(
            dir.path(),
            "git init -q; git config user.email t@example.com; git config user.name t; echo a > a
             mkdir .claude; echo '{}' > .claude/settings.local.json; git add .",
        );
        go(dir.path(), "t", Step::Commit).await.unwrap();
        assert_eq!(sh(dir.path(), "git show --name-only --format="), "a\n");
    }

    #[tokio::test]
    async fn first_files_of_a_repository_without_any() {
        let dir = tempfile::tempdir().unwrap();
        sh(
            dir.path(),
            "git init -q; git config user.email t@example.com; git config user.name t
             git commit -q --allow-empty -m empty; echo a > a",
        );
        go(dir.path(), "t", Step::Commit).await.unwrap();
        assert_eq!(sh(dir.path(), "git show --name-only --format="), "a\n");
    }

    #[tokio::test]
    async fn committed_hook_settings_stay_as_they_are() {
        let dir = repo();
        sh(dir.path(), "mkdir .claude; echo 1 > .claude/settings.local.json; git add -f .claude");
        sh(dir.path(), "git commit -qm settings; echo 2 >> a.txt");
        for change in ["echo 2 > .claude/settings.local.json", "rm .claude/settings.local.json"] {
            sh(dir.path(), change);
            let plan = prepare(dir.path(), "t", Step::Commit).await.unwrap();
            assert_eq!(plan.files, ["M a.txt"], "{change}");
        }
    }

    #[tokio::test]
    async fn commits_only_what_was_shown() {
        let (_dir, wt) = worktree();
        let plan = prepare(&wt, "t", Step::Commit).await.unwrap();
        sh(&wt, "echo SECRET > .env");
        let before = sh(&wt, "git status --porcelain");
        let err = publish(&plan, None, &Log::default()).await.unwrap_err();
        assert!(err.to_string().contains("look again"), "{err}");
        assert_eq!(sh(&wt, "git log --format=%s"), "first\n");
        assert_eq!(sh(&wt, "git status --porcelain"), before, "refusing staged something");
    }

    #[tokio::test]
    async fn does_not_push_what_a_commit_hook_added() {
        let (dir, wt) = worktree();
        sh(
            dir.path(),
            "printf '#!/bin/sh\ndate +%%N > made; git add made\n' > .git/hooks/pre-commit
             chmod +x .git/hooks/pre-commit",
        );
        let err = refusal(&wt, Step::Push).await;
        assert!(err.starts_with("Committed ") && err.contains("Nothing was pushed"), "{err}");
        sh(&wt, "! git -C ../remote.git rev-parse --verify --quiet herald/x");

        // The commit is listed on the next look, and can then be pushed.
        let plan = prepare(&wt, "t", Step::Push).await.unwrap();
        assert!(plan.files.is_empty());
        assert_eq!(plan.earlier_commits, ["t"]);
        publish(&plan, None, &Log::default()).await.unwrap();

        // Without a push it is only mentioned.
        sh(&wt, "echo three >> a.txt");
        let done = go(&wt, "t", Step::Commit).await.unwrap();
        assert!(done.contains("differs from what was shown"), "{done}");
    }

    #[test]
    fn stopping_says_when_a_step_may_have_worked() {
        let log = Log::default();
        assert_eq!(stopped(&log), "Stopped");
        log.lock().unwrap().push("Committed 1".into());
        assert_eq!(stopped(&log), "Committed 1\nStopped");
        log.lock().unwrap().push(format!("Pushing x{UNFINISHED}"));
        assert!(stopped(&log).ends_with("may already have gone through"));
    }

    #[tokio::test]
    async fn pushes_the_branch() {
        let (dir, wt) = worktree();
        let done = go(&wt, "t", Step::Push).await.unwrap();
        assert!(done.starts_with("Committed ") && done.ends_with("Pushed herald/x"), "{done}");
        let same = "test $(git rev-parse HEAD) = $(git -C ../remote.git rev-parse herald/x)";
        sh(&wt, same);
        // A clean session can still be pushed.
        go(&wt, "t", Step::Push).await.unwrap();

        // A failure says what worked before it.
        sh(
            dir.path(),
            "echo more >> wt/a.txt; printf '#!/bin/sh\nexit 1\n' > remote.git/hooks/pre-receive
             chmod +x remote.git/hooks/pre-receive",
        );
        let err = refusal(&wt, Step::Push).await;
        assert!(err.starts_with("Committed ") && err.contains("could not push"), "{err}");
    }

    #[tokio::test]
    async fn never_pushes_to_the_main_branch() {
        let (dir, wt) = worktree();
        let main = "git -C remote.git log --format=%s main";
        // This setting pushes a branch to the one it was made from.
        sh(
            dir.path(),
            "git fetch -q; git config push.default upstream
             git -C wt branch -q --set-upstream-to origin/main",
        );
        go(&wt, "t", Step::Push).await.unwrap();
        assert_eq!(sh(dir.path(), main), "first\n");

        sh(dir.path(), "echo two >> a.txt");
        let err = refusal(dir.path(), Step::Push).await;
        assert!(err.contains("not pushing straight to main"), "{err}");

        // Only the remote knows that this is its default branch.
        sh(
            dir.path(),
            "git push -q origin main:refs/heads/develop
             git -C remote.git symbolic-ref HEAD refs/heads/develop; git checkout -qb develop",
        );
        let err = refusal(dir.path(), Step::Push).await;
        assert!(err.contains("not pushing straight to develop"), "{err}");
        sh(dir.path(), "rm -r remote.git");
        let err = refusal(&wt, Step::Push).await;
        assert!(err.contains("could not reach the remote"), "{err}");
        sh(&wt, "git remote remove origin");
        assert!(refusal(&wt, Step::PullRequest).await.contains("no remote"));
    }

    #[tokio::test]
    async fn shows_earlier_commits_that_were_never_pushed() {
        let (dir, wt) = worktree();
        sh(&wt, "git commit -q --allow-empty -m private");
        let plan = prepare(&wt, "t", Step::Push).await.unwrap();
        assert_eq!(plan.earlier_commits, ["private"]);
        let remote = sh(dir.path(), "git remote get-url origin");
        assert_eq!(plan.target.unwrap(), format!("herald/x on {}", remote.trim()));
    }

    #[tokio::test]
    async fn does_not_commit_conflict_markers() {
        let dir = repo();
        sh(
            dir.path(),
            "git checkout -qb other; echo 1 > a.txt; git commit -qam 1; git checkout -q main
             echo 2 > a.txt; git commit -qam 2; git merge -q other > /dev/null || true",
        );
        assert!(refusal(dir.path(), Step::Commit).await.contains("merge conflicts"));
    }

    #[tokio::test]
    async fn a_failing_commit_hook_is_reported() {
        let (dir, wt) = worktree();
        sh(
            dir.path(),
            "printf '#!/bin/sh\necho lint failed\nexit 1\n' > .git/hooks/pre-commit
             chmod +x .git/hooks/pre-commit",
        );
        assert!(refusal(&wt, Step::Commit).await.contains("lint failed"));
    }

    #[tokio::test]
    async fn stopping_leaves_no_lock_behind() {
        let (dir, wt) = worktree();
        let plan = prepare(&wt, "t", Step::Commit).await.unwrap();
        // A hook that says when it runs, and would leave a file at the end.
        sh(
            dir.path(),
            "printf '#!/bin/sh\ntouch \"%s/started\"\nsleep 2\ntouch \"%s/ended\"\n' \"$PWD\" \"$PWD\" \\
             > .git/hooks/pre-commit; chmod +x .git/hooks/pre-commit",
        );
        let task = tokio::spawn(async move { publish(&plan, None, &Log::default()).await });
        while !dir.path().join("started").exists() {
            assert!(!task.is_finished());
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        task.abort();
        tokio::time::sleep(Duration::from_millis(2300)).await;
        assert!(!dir.path().join("ended").exists(), "the hook kept running");
        sh(&wt, "git add a.txt; git status");
        assert_eq!(sh(&wt, "git log --format=%s"), "first\n");
    }

    #[test]
    fn passwords_are_not_shown() {
        let shown = without_password("https://me:secret@example.com/a@b.git");
        assert_eq!(shown, "https://example.com/a@b.git");
        assert_eq!(without_password("git@github.com:a/b"), "git@github.com:a/b");
    }
}

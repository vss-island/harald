use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::config::BackendKind;
use crate::host::client::{self, HostClient, Notify};
use crate::host::spec::{self, HostPaths, HostSpec};
use crate::legacy;
use crate::projects;
use crate::provider::registry::ProviderRegistry;
use crate::provider::HookSetupContext;
use crate::session::model::{PaneId, Session, SessionId, SessionStatus};
use crate::tmux::commands;

const TMUX_SESSION_NAME: &str = "harald";
const PANE_METADATA_KEY: &str = "@harald_session_id";
const PANE_PROVIDER_KEY: &str = "@harald_provider_id";
const PANE_WORKDIR_KEY: &str = "@harald_working_dir";
const PANE_WORKTREE_KEY: &str = "@harald_worktree_path";
const PANE_UNNAMED_KEY: &str = "@harald_unnamed";
const SESSION_FILE_EXTENSIONS: &[&str] = &["sock", "buffer", "settings", "lock"];
const PLACEHOLDER_NAME: &str = "new-session";

/// Called with a session's id when a hosted session has something new.
pub type SessionNotify = Arc<dyn Fn(SessionId) + Send + Sync>;

/// Manages the lifecycle of AI coding sessions.
pub struct SessionManager {
    /// What runs new sessions. Existing sessions of either kind keep working.
    backend: BackendKind,
    /// Connections to the sessions Harald hosts itself. Sessions that are not
    /// in here run in tmux.
    hosted: HashMap<SessionId, HostClient>,
    notify: SessionNotify,
    /// Size of the area sessions are drawn in, as (columns, rows).
    pane_size: (u16, u16),
    sessions: HashMap<SessionId, Session>,
    runtime_dir: PathBuf,
    terminal_rows: u16,
    registry: Arc<ProviderRegistry>,
}

impl SessionManager {
    pub fn new(runtime_dir: PathBuf, terminal_rows: u16, registry: Arc<ProviderRegistry>) -> Self {
        Self {
            backend: BackendKind::default(),
            hosted: HashMap::new(),
            notify: Arc::new(|_| {}),
            pane_size: (80, 24),
            sessions: HashMap::new(),
            runtime_dir,
            terminal_rows,
            registry,
        }
    }

    /// Choose what runs new sessions, and who hears about hosted ones.
    pub fn configure(&mut self, backend: BackendKind, notify: SessionNotify) {
        self.backend = backend;
        self.notify = notify;
    }

    /// The connection to a session Harald hosts itself, or `None` for tmux.
    pub fn hosted(&self, session_id: &SessionId) -> Option<&HostClient> {
        self.hosted.get(session_id)
    }

    /// Tell hosted sessions how much room they have.
    pub fn set_pane_size(&mut self, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 || self.pane_size == (cols, rows) {
            return;
        }
        self.pane_size = (cols, rows);
        for client in self.hosted.values() {
            client.resize(cols, rows);
        }
    }

    fn notifier(&self, session_id: &SessionId) -> Notify {
        let (notify, id) = (self.notify.clone(), session_id.clone());
        Arc::new(move || notify(id.clone()))
    }

    /// Bring sessions that Herald started in tmux to where Harald looks for them.
    pub async fn take_over_old_tmux_sessions(&self) -> Result<()> {
        let options = [
            PANE_METADATA_KEY,
            PANE_PROVIDER_KEY,
            PANE_WORKDIR_KEY,
            PANE_WORKTREE_KEY,
            PANE_UNNAMED_KEY,
        ];
        legacy::move_tmux_sessions(TMUX_SESSION_NAME, &options).await
    }

    /// Ensure the tmux session exists.
    pub async fn ensure_tmux_session(&self) -> Result<()> {
        if !commands::has_session(TMUX_SESSION_NAME).await? {
            commands::new_session(TMUX_SESSION_NAME).await?;
        }
        Ok(())
    }

    fn unused_name(&self, name: &str) -> String {
        let taken: Vec<&str> = self.sessions.values().map(|s| s.nickname.as_str()).collect();
        projects::unused_name(name, &taken)
    }

    /// Launch a new session with the specified provider.
    ///
    /// Without a name, it is named after its first message.
    pub async fn launch(
        &mut self,
        name: Option<&str>,
        working_dir: &Path,
        provider_id: &str,
        use_worktree: bool,
    ) -> Result<SessionId> {
        if self.registry.get_by_id(provider_id).is_none() {
            anyhow::bail!("unknown provider: {provider_id}");
        }

        let session_id = SessionId(uuid::Uuid::new_v4().to_string());
        let unnamed = name.is_none();
        let nickname = name.map_or_else(|| self.unused_name(PLACEHOLDER_NAME), str::to_string);
        let nickname = nickname.as_str();

        // Create worktree if requested (before hook install so hooks target the worktree dir).
        // Also resolve the canonical repo root so kill() can later call
        // WorktreeManager::remove with an explicit repo path — the central
        // <data>/harald/worktrees/ layout means the worktree's parent chain
        // no longer identifies the source repo.
        let (worktree_path, repo_path) = if use_worktree {
            let root = crate::worktree::git_toplevel(working_dir).await?;
            // The folder and branch keep this name when the session gets another.
            let name = name.unwrap_or("session");
            let path = crate::worktree::WorktreeManager::create(&root, name, &session_id)
                .await
                .context("creating the worktree")?;
            tracing::info!(worktree = %path.display(), "created worktree for session");
            (Some(path), Some(root))
        } else {
            (None, None)
        };

        // Use worktree path as the effective working directory if available
        let effective_dir = worktree_path.as_deref().unwrap_or(working_dir);

        // Install hooks BEFORE creating the tmux pane. Running in the opposite
        // order meant a hook-install failure (bad permissions, malformed
        // settings.local.json, etc.) left the tmux pane orphaned with no
        // session record to clean it up on kill(). Install first; if that
        // fails, roll back the worktree and return — no pane to leak.
        let rt_dir = self.runtime_dir.clone();
        let wd = effective_dir.to_path_buf();
        let sid_clone = session_id.clone();
        let provider_id_owned = provider_id.to_string();
        let registry = self.registry.clone();
        let launch_command = tokio::task::spawn_blocking(move || {
            let provider = registry
                .get_by_id(&provider_id_owned)
                .expect("provider disappeared from registry");
            let ctx = HookSetupContext {
                session_id: &sid_clone,
                working_dir: &wd,
                socket_path: rt_dir.join(format!("{}.sock", sid_clone)),
                hook_script_path: rt_dir.join("harald-hook.py"),
            };
            provider.install_hooks(&ctx)?;
            anyhow::Ok(provider.launch_command(&ctx))
        })
        .await?;

        let launch_command = match launch_command {
            Ok(command) => command,
            Err(e) => {
                rollback_worktree(&worktree_path, &repo_path).await;
                return Err(e);
            }
        };

        if self.backend == BackendKind::Native {
            let launched = self
                .launch_hosted(HostSpec {
                    session_id: session_id.to_string(),
                    nickname: nickname.to_string(),
                    prompt: String::new(),
                    provider_id: provider_id.to_string(),
                    working_dir: working_dir.to_path_buf(),
                    worktree_path: worktree_path.clone(),
                    program: launch_command.program,
                    args: launch_command.args,
                    cwd: effective_dir.to_path_buf(),
                    cols: self.pane_size.0,
                    rows: self.pane_size.1,
                    created_at: HostSpec::now_epoch(),
                    unnamed,
                })
                .await;
            let client = match launched {
                Ok(client) => client,
                Err(e) => {
                    rollback_hooks(
                        &self.registry,
                        provider_id,
                        &session_id,
                        effective_dir,
                        &self.runtime_dir,
                    )
                    .await;
                    rollback_worktree(&worktree_path, &repo_path).await;
                    return Err(e);
                }
            };
            let mut session = Session::new(
                session_id.clone(),
                nickname.to_string(),
                String::new(),
                working_dir.to_path_buf(),
                provider_id.to_string(),
            );
            session.unnamed = unnamed;
            session.worktree_path = worktree_path;
            session.repo_path = repo_path;
            self.hosted.insert(session_id.clone(), client);
            self.sessions.insert(session_id.clone(), session);
            return Ok(session_id);
        }

        // Create pane. If this fails, roll back hooks + worktree so a bad
        // tmux state doesn't leave stale Harald entries in settings.local.json.
        let pane_id = match commands::new_window(TMUX_SESSION_NAME, nickname).await {
            Ok(pid) => PaneId(pid),
            Err(e) => {
                rollback_hooks(
                    &self.registry,
                    provider_id,
                    &session_id,
                    effective_dir,
                    &self.runtime_dir,
                )
                .await;
                rollback_worktree(&worktree_path, &repo_path).await;
                return Err(e);
            }
        };
        // Persist all state discover_existing needs to faithfully reconstruct
        // the Session on restart: session id (used to match a pane to Harald),
        // provider id (so kill() routes cleanup through the right provider),
        // working dir (so hook cleanup targets the right .claude dir), and
        // worktree path (so kill() can remove the worktree git created).
        // Without these, a discovered session lost its provider (hardcoded to
        // "claude-code") and working dir (empty) so cleanup targeted the
        // wrong thing.
        let pane_options: &[(&str, &str)] = &[
            (PANE_METADATA_KEY, session_id.as_str()),
            (PANE_PROVIDER_KEY, provider_id),
            (
                PANE_WORKDIR_KEY,
                working_dir.to_str().unwrap_or(""),
            ),
            (
                PANE_WORKTREE_KEY,
                worktree_path
                    .as_deref()
                    .and_then(Path::to_str)
                    .unwrap_or(""),
            ),
            (PANE_UNNAMED_KEY, if unnamed { "1" } else { "" }),
        ];
        for (key, value) in pane_options {
            if let Err(e) = commands::set_pane_option(pane_id.as_str(), key, value).await {
                let _ = commands::kill_pane(pane_id.as_str()).await;
                rollback_hooks(
                    &self.registry,
                    provider_id,
                    &session_id,
                    effective_dir,
                    &self.runtime_dir,
                )
                .await;
                rollback_worktree(&worktree_path, &repo_path).await;
                return Err(e);
            }
        }

        commands::send_keys(pane_id.as_str(), &launch_command.command).await?;
        commands::send_keys(pane_id.as_str(), "Enter").await?;

        let mut session = Session::new(
            session_id.clone(),
            nickname.to_string(),
            String::new(),
            working_dir.to_path_buf(),
            provider_id.to_string(),
        );
        session.unnamed = unnamed;
        session.tmux_pane_id = pane_id;
        session.worktree_path = worktree_path;
        session.repo_path = repo_path;

        self.sessions.insert(session_id.clone(), session);
        Ok(session_id)
    }

    /// Name a session after its first message, unless the user named it.
    pub fn first_message(&mut self, id: &SessionId, message: &str) {
        if !self.sessions.get(id).is_some_and(|s| s.unnamed) {
            return;
        }
        let Some(name) = projects::session_name(message) else { return };
        let name = self.unused_name(&name);
        let hosted = self.hosted.contains_key(id);
        let Some(session) = self.sessions.get_mut(id) else { return };
        session.nickname = name.clone();
        session.prompt = message.to_string();
        session.unnamed = false;

        // So that it still has the name after Harald restarts.
        if hosted {
            let saved = spec::state_dir().and_then(|dir| {
                HostSpec::rename(&HostPaths::new(&dir, id.as_str()).spec, &name, message)
            });
            if let Err(e) = saved {
                tracing::warn!(session_id = %id, "could not save the session's name: {e:#}");
            }
        } else if !session.tmux_pane_id.is_empty() {
            let pane = session.tmux_pane_id.0.clone();
            tokio::spawn(async move {
                let renamed = async {
                    commands::rename_window(&pane, &name).await?;
                    commands::set_pane_option(&pane, PANE_UNNAMED_KEY, "").await
                };
                if let Err(e) = renamed.await {
                    tracing::warn!("could not save the session's name: {e:#}");
                }
            });
        }
    }

    /// Start a background process that runs the provider for this session.
    async fn launch_hosted(&self, spec: HostSpec) -> Result<HostClient> {
        let session_id = SessionId(spec.session_id.clone());
        let dir = spec::state_dir()?;
        crate::ensure_runtime_dir(&dir)?;
        let paths = HostPaths::new(&dir, session_id.as_str());
        let notify = self.notifier(&session_id);
        tokio::task::spawn_blocking(move || client::launch(&spec, &paths, notify)).await?
    }

    /// Reconnect to sessions hosted by background processes.
    ///
    /// A session whose process is gone, for example after a reboot, is still
    /// listed, so that its worktree does not go unnoticed.
    pub async fn discover_hosted(&mut self) -> Result<Vec<SessionId>> {
        spec::take_over_old_sessions();
        let mut discovered = Vec::new();
        for (paths, spec) in spec::list(&spec::state_dir()?) {
            let session_id = SessionId(spec.session_id.clone());
            let client = HostClient::connect(&paths, self.pane_size, self.notifier(&session_id))
                .unwrap_or_else(|e| {
                    tracing::warn!(session_id = %session_id, "could not reach session: {:#}", e);
                    HostClient::lost(
                        &paths,
                        &lost_message(&spec, &e),
                    )
                });
            let lost = client.state() == client::LinkState::Lost;

            let mut session = Session::new(
                session_id.clone(),
                spec.nickname.clone(),
                spec.prompt.clone(),
                spec.working_dir.clone(),
                spec.provider_id.clone(),
            );
            session.unnamed = spec.unnamed;
            session.created_at = spec.created_instant();
            if spec.worktree_path.is_some() {
                session.repo_path = crate::worktree::git_toplevel(&spec.working_dir).await.ok();
            }
            session.worktree_path = spec.worktree_path;
            if lost {
                session.status = SessionStatus::Stopped;
            }
            self.hosted.insert(session_id.clone(), client);
            self.sessions.insert(session_id.clone(), session);
            discovered.push(session_id);
        }
        Ok(discovered)
    }

    /// Whether killing this session also deletes a worktree and its branch.
    pub fn kill_deletes_worktree(&self, session_id: &SessionId) -> bool {
        let lost = |c: &HostClient| c.state() == client::LinkState::Lost;
        self.sessions
            .get(session_id)
            .is_some_and(|s| s.worktree_path.is_some() && s.repo_path.is_some())
            && !self.hosted.get(session_id).is_some_and(lost)
    }

    /// Kill a session by ID.
    ///
    /// If its program cannot be stopped, the session and its worktree are kept.
    pub async fn kill(&mut self, session_id: &SessionId) -> Result<()> {
        if let Some(session) = self.sessions.get(session_id) {
            let mut lost = self
                .hosted
                .get(session_id)
                .is_some_and(|c| c.state() == client::LinkState::Lost);
            // Kill by pane ID (not nickname — nicknames aren't unique)
            match self.hosted.get(session_id) {
                Some(client) => lost |= !client.kill().await?,
                None => {
                    let _ = commands::kill_pane(session.tmux_pane_id.as_str()).await;
                }
            }

            // Clean up provider hooks (best-effort). Use the same directory hooks
            // were installed into: the worktree path if the session has one, else
            // the original working dir. Using session.working_dir here would leave
            // worktree hooks behind.
            let rt_dir = self.runtime_dir.clone();
            let wd = session
                .worktree_path
                .as_deref()
                .unwrap_or(&session.working_dir)
                .to_path_buf();
            let sid = session_id.clone();
            let provider_id = session.provider_id.clone();
            let registry = self.registry.clone();
            let _ = tokio::task::spawn_blocking(move || {
                if let Some(provider) = registry.get_by_id(&provider_id) {
                    let ctx = HookSetupContext {
                        session_id: &sid,
                        working_dir: &wd,
                        socket_path: rt_dir.join(format!("{}.sock", sid)),
                        hook_script_path: rt_dir.join("harald-hook.py"),
                    };
                    let _ = provider.cleanup_hooks(&ctx);
                }
            })
            .await;

            let rt_dir = self.runtime_dir.clone();
            let sid = session_id.to_string();
            for ext in SESSION_FILE_EXTENSIONS {
                let _ = tokio::fs::remove_file(rt_dir.join(format!("{}.{}", sid, ext))).await;
            }

            // Clean up worktree if session had one. Awaited (not detached) so
            // that a user quitting Harald right after kill() doesn't cancel
            // the removal task and leave the worktree behind.
            //
            // A lost session ended without the user asking for it, so its
            // worktree may hold work they have not seen. Keep that one.
            if lost {
                tracing::info!(worktree = ?session.worktree_path, "keeping worktree of lost session");
            } else if let (Some(wt_path), Some(repo)) = (&session.worktree_path, &session.repo_path) {
                if let Err(e) = crate::worktree::WorktreeManager::remove(repo, wt_path).await {
                    tracing::warn!("failed to clean up worktree: {}", e);
                }
            }
        }
        self.hosted.remove(session_id);
        self.sessions.remove(session_id);
        Ok(())
    }

    pub fn get(&self, session_id: &SessionId) -> Option<&Session> {
        self.sessions.get(session_id)
    }

    pub fn get_mut(&mut self, session_id: &SessionId) -> Option<&mut Session> {
        self.sessions.get_mut(session_id)
    }

    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }

    pub fn session_count(&self) -> usize {
        self.sessions.len()
    }

    /// Provider display names from the registry (for dialog population).
    pub fn provider_names(&self) -> Vec<String> {
        self.registry.provider_names().into_iter().map(|s| s.to_string()).collect()
    }

    /// Default provider index from the registry (for dialog pre-selection).
    pub fn default_provider_index(&self) -> usize {
        self.registry.default_index()
    }

    /// Get the provider ID by index (for dialog submission).
    pub fn provider_id_at(&self, index: usize) -> Option<String> {
        self.registry.provider_ids().get(index).map(|s| s.to_string())
    }

    pub fn runtime_dir(&self) -> &Path {
        &self.runtime_dir
    }

    pub fn terminal_rows(&self) -> u16 {
        self.terminal_rows
    }

    /// Insert a session directly (for testing only).
    #[cfg(test)]
    pub fn insert_test_session(&mut self, session: Session) {
        self.sessions.insert(session.id.clone(), session);
    }

    /// Discover existing sessions from a previous TUI instance.
    ///
    /// Reads the provider id, working directory, and worktree path from tmux
    /// pane options (written at launch time), so cleanup on kill() targets
    /// the right provider and directories. Without these, a discovered
    /// session would fall back to a hardcoded "claude-code" provider and
    /// an empty working_dir, sending cleanup at the wrong place.
    pub async fn discover_existing(&mut self) -> Result<Vec<SessionId>> {
        if !commands::has_session(TMUX_SESSION_NAME).await? {
            return Ok(vec![]);
        }

        // Tab delimiter is safe even when a nickname contains spaces; a
        // working_dir containing a literal tab would break parsing, but
        // tabs in filesystem paths are extraordinarily rare.
        let format = "#{pane_id}\t#{window_name}\t#{@harald_session_id}\t#{@harald_provider_id}\t#{@harald_working_dir}\t#{@harald_worktree_path}\t#{@harald_unnamed}\t#{pane_current_command}";
        let panes = commands::list_panes(TMUX_SESSION_NAME, format).await?;

        let mut discovered = Vec::new();
        for line in panes {
            let parts: Vec<&str> = line.splitn(8, '\t').collect();
            if parts.len() < 8 || parts[2].is_empty() {
                continue;
            }
            let pane_id = PaneId(parts[0].to_string());
            let nickname = parts[1].to_string();
            let session_id = SessionId(parts[2].to_string());
            let provider_id = parts[3];
            let working_dir_raw = parts[4];
            let worktree_raw = parts[5];
            let unnamed = !parts[6].is_empty();
            let command = parts[7];

            if command == TMUX_SESSION_NAME || command == legacy::NAME {
                tracing::info!(pane_id = %pane_id, "skipping harald's own pane");
                continue;
            }

            // Legacy panes launched before these keys existed will report
            // empty strings; fall back to the old hardcoded defaults so
            // pre-existing sessions still discover, just without clean
            // worktree-removal support.
            let provider_id = if provider_id.is_empty() {
                "claude-code"
            } else {
                provider_id
            };
            let working_dir = if working_dir_raw.is_empty() {
                PathBuf::new()
            } else {
                PathBuf::from(working_dir_raw)
            };
            let worktree_path = if worktree_raw.is_empty() {
                None
            } else {
                Some(PathBuf::from(worktree_raw))
            };
            // Repo path is re-resolved from working_dir rather than stored
            // as a fourth pane option — one source of truth, and it
            // matches what launch() would have derived anyway.
            let repo_path = if worktree_path.is_some() && !working_dir.as_os_str().is_empty() {
                crate::worktree::git_toplevel(&working_dir).await.ok()
            } else {
                None
            };

            let mut session = Session::new(
                session_id.clone(),
                nickname,
                String::new(),
                working_dir,
                provider_id.to_string(),
            );
            session.unnamed = unnamed;
            session.tmux_pane_id = pane_id;
            session.worktree_path = worktree_path;
            session.repo_path = repo_path;
            self.sessions.insert(session_id.clone(), session);
            discovered.push(session_id);
        }

        Ok(discovered)
    }
}

fn lost_message(spec: &HostSpec, error: &anyhow::Error) -> String {
    let mut message = if error.downcast_ref().is_some_and(client::host_is_gone) {
        String::from("This session is no longer running.\r\n")
    } else {
        format!("Harald could not connect to this session: {error:#}\r\n")
    };
    if let Some(worktree) = &spec.worktree_path {
        message.push_str(&format!("Its worktree is kept at {}\r\n", worktree.display()));
    }
    message.push_str("Kill it from the sidebar to remove it from the list.");
    message
}

/// Remove a partially-installed worktree during launch failure. Best-effort —
/// we log but do not propagate any removal error since the caller is about
/// to return the original failure anyway.
async fn rollback_worktree(worktree_path: &Option<PathBuf>, repo_path: &Option<PathBuf>) {
    if let (Some(wt), Some(repo)) = (worktree_path, repo_path) {
        if let Err(e) = crate::worktree::WorktreeManager::remove(repo, wt).await {
            tracing::warn!("failed to roll back worktree after launch failure: {}", e);
        }
    }
}

/// Roll back provider hooks that were installed for a session whose pane
/// creation failed. Best-effort — same rationale as `rollback_worktree`.
async fn rollback_hooks(
    registry: &Arc<ProviderRegistry>,
    provider_id: &str,
    session_id: &SessionId,
    effective_dir: &Path,
    runtime_dir: &Path,
) {
    let registry = registry.clone();
    let provider_id = provider_id.to_string();
    let sid = session_id.clone();
    let wd = effective_dir.to_path_buf();
    let rt_dir = runtime_dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        if let Some(provider) = registry.get_by_id(&provider_id) {
            let ctx = HookSetupContext {
                session_id: &sid,
                working_dir: &wd,
                socket_path: rt_dir.join(format!("{}.sock", sid)),
                hook_script_path: rt_dir.join("harald-hook.py"),
            };
            let _ = provider.cleanup_hooks(&ctx);
        }
    })
    .await;
}

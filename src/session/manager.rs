use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};

use crate::host::client::{self, HostClient, Notify};
use crate::host::spec::{self, HostPaths, HostSpec};
use crate::projects;
use crate::provider::registry::ProviderRegistry;
use crate::provider::{HookSetupContext, PromptLine};
use crate::session::model::{Said, Session, SessionId, SessionStatus};

const SESSION_FILE_EXTENSIONS: &[&str] = &["sock", "buffer", "settings", "lock"];
const PLACEHOLDER_NAME: &str = "new-session";

/// Called with a session's id when it has something new.
pub type SessionNotify = Arc<dyn Fn(SessionId) + Send + Sync>;

/// Manages the lifecycle of AI coding sessions.
pub struct SessionManager {
    /// Connections to the background processes that run the sessions.
    hosted: HashMap<SessionId, HostClient>,
    notify: SessionNotify,
    /// Size of the area sessions are drawn in, as (columns, rows).
    pane_size: (u16, u16),
    sessions: HashMap<SessionId, Session>,
    runtime_dir: PathBuf,
    registry: Arc<ProviderRegistry>,
}

impl SessionManager {
    pub fn new(runtime_dir: PathBuf, registry: Arc<ProviderRegistry>) -> Self {
        Self {
            hosted: HashMap::new(),
            notify: Arc::new(|_| {}),
            pane_size: (80, 24),
            sessions: HashMap::new(),
            runtime_dir,
            registry,
        }
    }

    /// Choose who hears about new output.
    pub fn on_update(&mut self, notify: SessionNotify) {
        self.notify = notify;
    }

    /// The connection to a session's background process.
    pub fn hosted(&self, session_id: &SessionId) -> Option<&HostClient> {
        self.hosted.get(session_id)
    }

    /// Tell sessions how much room they have.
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

        // Install hooks before starting the program. If that fails, there is
        // nothing running yet that would have to be cleaned up.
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
                last_said: None,
                set_aside: None,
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
        Ok(session_id)
    }

    /// Name a session after its first message, unless the user named it.
    pub fn first_message(&mut self, id: &SessionId, message: &str) {
        if !self.sessions.get(id).is_some_and(|s| s.unnamed) {
            return;
        }
        let Some(name) = projects::session_name(message) else { return };
        let name = self.unused_name(&name);
        let Some(session) = self.sessions.get_mut(id) else { return };
        session.nickname = name.clone();
        session.prompt = message.to_string();
        session.unnamed = false;

        // So that it still has the name after Harald restarts.
        let saved = spec::state_dir().and_then(|dir| {
            HostSpec::update(&HostPaths::new(&dir, id.as_str()).spec, |spec| {
                spec.nickname = name;
                spec.prompt = message.to_string();
                spec.unnamed = false;
            })
        });
        if let Err(e) = saved {
            tracing::warn!(session_id = %id, "could not save the session's name: {e:#}");
        }
    }

    /// Remember the latest message of a session, also for after a restart.
    pub fn set_last_said(&mut self, id: &SessionId, said: Said) {
        let Some(session) = self.sessions.get_mut(id) else { return };
        if session.last_said.as_ref() == Some(&said) {
            return;
        }
        session.last_said = Some(said.clone());
        if !self.hosted.contains_key(id) {
            return;
        }
        let saved = spec::state_dir().and_then(|dir| {
            HostSpec::update(&HostPaths::new(&dir, id.as_str()).spec, |spec| {
                spec.last_said = Some(said);
            })
        });
        if let Err(e) = saved {
            tracing::warn!(session_id = %id, "could not save the last message: {e:#}");
        }
    }

    /// What the input line of a session holds.
    pub fn prompt_line(&self, id: &SessionId) -> PromptLine {
        let provider = self.sessions.get(id).and_then(|s| self.registry.get_by_id(&s.provider_id));
        match (provider, self.hosted.get(id)) {
            (Some(provider), Some(client)) => provider.prompt_line(&client.screen().rows()),
            _ => PromptLine::Hidden,
        }
    }

    /// Set a session aside, or bring it back.
    pub fn set_aside(&mut self, id: &SessionId, aside: bool) {
        let Some(session) = self.sessions.get_mut(id) else { return };
        session.set_aside = aside.then(HostSpec::now_epoch);
        // What a session waits for is not known after a restart, so one that
        // waits for an answer must be in the list then.
        let when = session.set_aside.filter(|_| !session.status.waits_for_answer());

        // So that it is still where it was after Harald restarts.
        let saved = spec::state_dir().and_then(|dir| {
            let path = HostPaths::new(&dir, id.as_str()).spec;
            HostSpec::update(&path, |spec| spec.set_aside = when)
        });
        if let Err(e) = saved {
            tracing::warn!(session_id = %id, "could not save that the session is set aside: {e:#}");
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
            session.last_said = spec.last_said.clone();
            session.set_aside = spec.set_aside;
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
            if let Some(client) = self.hosted.get(session_id) {
                lost |= !client.kill().await?;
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

    /// Insert a session directly (for testing only).
    #[cfg(test)]
    pub fn insert_test_session(&mut self, session: Session) {
        self.sessions.insert(session.id.clone(), session);
    }

    #[cfg(test)]
    pub fn insert_test_client(&mut self, id: SessionId, client: HostClient) {
        self.hosted.insert(id, client);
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

/// Roll back provider hooks that were installed for a session that did not
/// start. Best-effort — same rationale as `rollback_worktree`.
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

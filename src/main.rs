mod app;
mod config;
mod diff;
mod events;
mod host;
mod input;
mod legacy;
mod projects;
mod provider;
mod session;
mod tmux_leftovers;
mod tui;
mod worktree;

use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyEvent, MouseEvent};
use crossterm::terminal::{self, EnterAlternateScreen, LeaveAlternateScreen};
use crossterm::execute;
use ratatui::prelude::*;
use tokio::sync::mpsc;

use std::sync::Arc;

use app::App;
use events::hook_listener::HookListener;
use events::types::HookEvent;
use provider::claude_code::ClaudeCodeProvider;
use provider::registry::ProviderRegistry;

/// Events the main loop processes.
enum AppEvent {
    Key(KeyEvent),
    Mouse(MouseEvent),
    Hook(HookEvent),
    Paste(String),
    /// The terminal changed size.
    Resize,
    /// A session has new output or has ended.
    Session(session::model::SessionId),
    /// A session's changes were loaded for the diff view.
    Diff {
        id: session::model::SessionId,
        request: u64,
        result: Result<diff::load::LoadedDiff, String>,
    },
    /// It is known what publishing a session's changes would do.
    PublishPlanned { run: u64, result: Result<diff::publish::Plan, String> },
    /// Publishing a session's changes finished or failed.
    Published { run: u64, result: Result<String, String> },
}

/// Get the current user's UID.
///
/// SAFETY: `libc::getuid()` has no preconditions and cannot fail.
pub(crate) fn current_uid() -> u32 {
    unsafe { libc::getuid() }
}

/// The umask Harald was started with.
static USER_UMASK: std::sync::OnceLock<libc::mode_t> = std::sync::OnceLock::new();

/// Make files this process creates readable only by the user.
pub(crate) fn keep_files_private() {
    // SAFETY: `umask` only affects this process and cannot fail.
    let previous = unsafe { libc::umask(0o077) };
    let _ = USER_UMASK.set(previous);
}

/// Give a program that creates the user's own files their normal umask.
pub(crate) fn with_user_umask(cmd: &mut std::process::Command) -> &mut std::process::Command {
    use std::os::unix::process::CommandExt;
    if let Some(&mask) = USER_UMASK.get() {
        // SAFETY: `umask` is safe to call between fork and exec.
        unsafe {
            cmd.pre_exec(move || {
                libc::umask(mask);
                Ok(())
            });
        }
    }
    cmd
}

pub(crate) fn user_umask() -> Option<libc::mode_t> {
    USER_UMASK.get().copied()
}

/// Determine the runtime directory for sockets and buffers.
fn runtime_dir(name: &str) -> PathBuf {
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        PathBuf::from(xdg).join(name)
    } else {
        let uid = current_uid();
        std::env::temp_dir().join(format!("{name}-{uid}"))
    }
}

/// Ensure runtime directory exists with correct permissions.
pub(crate) fn ensure_runtime_dir(dir: &Path) -> Result<()> {
    if !dir.exists() {
        std::fs::create_dir_all(dir).context("creating runtime directory")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .context("setting runtime directory permissions")?;
        }
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(dir).context("reading runtime dir metadata")?;
            let uid = current_uid();
            if meta.uid() != uid {
                anyhow::bail!(
                    "runtime directory {} is owned by uid {}, expected {}",
                    dir.display(),
                    meta.uid(),
                    uid
                );
            }
            let mode = meta.permissions().mode() & 0o777;
            if mode != 0o700 {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                    .context("tightening runtime directory permissions to 0700")?;
                tracing::warn!(
                    "runtime directory {} had mode {:o}, tightened to 0700",
                    dir.display(),
                    mode
                );
            }
        }
    }

    keep_files_private();

    Ok(())
}

/// Install the hook script to the runtime directory.
fn install_hook_script(runtime_dir: &Path, name: &str) -> Result<PathBuf> {
    let hook_path = runtime_dir.join(name);
    let script = include_str!("../scripts/harald-hook.py");
    std::fs::write(&hook_path, script).context("writing hook script")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook_path, std::fs::Permissions::from_mode(0o700))
            .context("setting hook script permissions")?;
    }
    Ok(hook_path)
}

/// Spawn a thread that reads crossterm keyboard events and sends them to a channel.
fn spawn_keyboard_reader(tx: mpsc::UnboundedSender<AppEvent>) {
    std::thread::spawn(move || {
        loop {
            // Block on crossterm — this is intentional, it's on its own thread
            if event::poll(std::time::Duration::from_millis(100)).unwrap_or(false) {
                match event::read() {
                    Ok(Event::Key(key)) if tx.send(AppEvent::Key(key)).is_err() => break,
                    Ok(Event::Mouse(mouse)) if tx.send(AppEvent::Mouse(mouse)).is_err() => break,
                    Ok(Event::Paste(text)) => {
                        if tx.send(AppEvent::Paste(text)).is_err() {
                            break;
                        }
                    }
                    Ok(Event::Resize(..)) if tx.send(AppEvent::Resize).is_err() => break,
                    _ => {}
                }
            }
        }
    });
}

/// Spawn a hook listener for a session, forwarding events to the channel.
/// Delivers any buffered events first (from before the socket was open).
pub(crate) fn spawn_hook_listener(
    runtime_dir: &Path,
    session_id: &session::model::SessionId,
    tx: mpsc::UnboundedSender<AppEvent>,
) {
    let listener = HookListener::new(runtime_dir, session_id);

    let (hook_tx, mut hook_rx) = mpsc::channel::<HookEvent>(64);

    let listener_socket = listener.socket_path().to_path_buf();
    let drain_tx = tx.clone();
    tokio::spawn(async move {
        // Open the socket before reading the buffer. In between, an event would
        // go to the buffer and be delivered after newer ones.
        let socket = listener.bind().await;
        match listener.drain_buffer().await {
            Ok(events) => {
                let count = events.len();
                if count > 0 {
                    tracing::info!(count, "drained buffered events for session");
                }
                for event in events {
                    let _ = drain_tx.send(AppEvent::Hook(event));
                }
            }
            Err(e) => {
                tracing::warn!("failed to drain buffer: {}", e);
            }
        }

        match socket {
            Ok(socket) => HookListener::listen(socket, hook_tx).await,
            Err(e) => {
                tracing::error!(socket = %listener_socket.display(), "hook listener error: {}", e);
            }
        }
    });

    // Forwarder: bridge hook channel into the main AppEvent channel
    tokio::spawn(async move {
        while let Some(event) = hook_rx.recv().await {
            if tx.send(AppEvent::Hook(event)).is_err() {
                break;
            }
        }
    });
}

fn main() -> Result<()> {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == host::HOST_SUBCOMMAND) {
        let spec = args.next().context("missing session file")?;
        return host::server::run(Path::new(&spec));
    }
    tokio::runtime::Runtime::new()
        .context("starting async runtime")?
        .block_on(run_tui())
}

async fn run_tui() -> Result<()> {
    // Initialize logging to per-run timestamped file
    let log_dir = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("harald")
        .join("logs");
    std::fs::create_dir_all(&log_dir).ok();

    let timestamp = chrono::Local::now().format("%Y-%m-%dT%H-%M-%S");
    let log_filename = format!("harald-{}.log", timestamp);
    let log_path = log_dir.join(&log_filename);

    let latest_link = log_dir.join("latest.log");
    let _ = std::fs::remove_file(&latest_link);
    #[cfg(unix)]
    let _ = std::os::unix::fs::symlink(&log_path, &latest_link);

    let log_file = std::fs::File::create(&log_path).ok();
    if let Some(file) = log_file {
        tracing_subscriber::fmt()
            .with_writer(std::sync::Mutex::new(file))
            .with_ansi(false)
            .with_target(true)
            .with_level(true)
            .with_timer(tracing_subscriber::fmt::time::uptime())
            .init();
    }

    tracing::info!("harald starting, log: {}", log_path.display());
    tracing::info!("pid: {}, uid: {}", std::process::id(), current_uid());

    // Setup runtime directory
    let rt_dir = runtime_dir("harald");
    tracing::info!("runtime dir: {}", rt_dir.display());
    let old_sessions = legacy::move_folder(&runtime_dir(legacy::NAME), &rt_dir, legacy::was_used());
    ensure_runtime_dir(&rt_dir)?;
    install_hook_script(&rt_dir, "harald-hook.py")?;
    if old_sessions {
        // They still run it by its old name.
        install_hook_script(&rt_dir, legacy::HOOK_SCRIPT)?;
    }

    eprintln!("harald: log file at {}", log_path.display());
    if let Some(notice) = tmux_leftovers::notice() {
        tracing::info!("sessions of an older version are still running in tmux");
        print!("\n{notice}\nPress Enter to start Harald, or Ctrl+C to leave. ");
        io::Write::flush(&mut io::stdout())?;
        io::stdin().read_line(&mut String::new())?;
    }

    // A panic would otherwise leave the terminal unusable and hide its message.
    // Panics on other threads do not end Harald, so they leave the screen alone.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("{info}");
        if std::thread::current().name() == Some("main") {
            let _ = restore_terminal();
        }
        default_hook(info);
    }));

    // Setup terminal
    terminal::enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture, EnableBracketedPaste)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let size = terminal.size()?;
    let config_path = legacy::settings_file(&std::env::current_dir().unwrap_or_default());
    let (keybindings, providers_config) = config::load_config(&config_path);

    let mut registry = ProviderRegistry::new();
    registry.register(Box::new(ClaudeCodeProvider));
    if let Some(default_id) = &providers_config.default {
        if !registry.set_default(default_id) {
            tracing::warn!("unknown default provider '{}', using first registered", default_id);
        }
    }
    let registry = Arc::new(registry);

    let mut app = App::new(rt_dir.clone(), keybindings, registry);

    let (final_tx, final_rx) = mpsc::unbounded_channel::<AppEvent>();
    let session_tx = final_tx.clone();
    app.session_manager.on_update(Arc::new(move |id| {
        let _ = session_tx.send(AppEvent::Session(id));
    }));
    if let Some(dir) = dirs::data_dir() {
        let file = dir.join("harald").join("projects.json");
        legacy::copy_projects(&dir, &file);
        app.load_projects(file);
    }
    app.set_terminal_size(Rect::new(0, 0, size.width, size.height));

    // Reconnect to running sessions
    match app.session_manager.discover_hosted().await {
        Ok(_) => app.show_first_session(),
        Err(e) => tracing::warn!("could not look for running sessions: {:#}", e),
    }

    // Re-create keyboard reader and hook listeners with the final channel
    // (The original event_tx was used for discovery; now wire up the real one)
    spawn_keyboard_reader(final_tx.clone());
    // Re-spawn listeners for discovered sessions on the final channel
    for sid in app.session_manager.sessions().map(|s| s.id.clone()).collect::<Vec<_>>() {
        spawn_hook_listener(&rt_dir, &sid, final_tx.clone());
    }

    app.event_tx = Some(final_tx);
    app.event_rx = final_rx;

    // Main event loop
    let result = run_loop(&mut terminal, &mut app).await;

    // Restore terminal
    restore_terminal()?;

    result
}

fn restore_terminal() -> Result<()> {
    terminal::disable_raw_mode()?;
    execute!(
        io::stdout(),
        DisableBracketedPaste,
        DisableMouseCapture,
        LeaveAlternateScreen,
        crossterm::cursor::Show
    )?;
    Ok(())
}

async fn run_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
) -> Result<()> {
    // Sessions report their own changes. This is for the session ages.
    const IDLE_TICK: std::time::Duration = std::time::Duration::from_secs(1);
    // Output that arrives faster than this is drawn together.
    const MIN_FRAME: std::time::Duration = std::time::Duration::from_millis(8);
    let mut last_draw = std::time::Instant::now();
    // Only draws caused by output count here, so the draw for a key press does
    // not hold back its echo.
    let mut last_output_draw: Option<std::time::Instant> = None;
    let mut output_pending = false;
    let mut draw_at = Some(last_draw);
    // How long until the logo moves, while it is on screen.
    let mut logo_tick = None;
    // Periodically drain buffer files as a fallback (every 2 seconds)
    let mut drain_interval = tokio::time::interval(std::time::Duration::from_secs(2));

    loop {
        let now = std::time::Instant::now();
        if draw_at.is_some_and(|at| at <= now) {
            // Render
            terminal.draw(|frame| {
                app.set_terminal_size(frame.area());
                logo_tick = app.update_logo(frame.area());
                app.render(frame.area(), frame.buffer_mut());
                if let Some(position) = app.cursor_position() {
                    frame.set_cursor_position(position);
                }
            })?;
            last_draw = std::time::Instant::now();
            draw_at = None;
            if std::mem::take(&mut output_pending) {
                last_output_draw = Some(last_draw);
            }
        }

        // Process pending async actions
        if app.has_pending_launch() {
            app.process_pending_launch().await;
            draw_at = Some(std::time::Instant::now());
        }
        if app.pending_kill.is_some() {
            app.process_pending_kill().await;
            draw_at = Some(std::time::Instant::now());
        }

        if app.continue_reply() {
            draw_at = Some(std::time::Instant::now());
        }
        if app.should_quit {
            break;
        }

        let tick = logo_tick.map_or(IDLE_TICK, |tick| IDLE_TICK.min(tick));
        let next_draw = draw_at.unwrap_or(last_draw + tick);
        let mut redraw = true;

        // Wait for the next event from any source
        tokio::select! {
            event = app.event_rx.recv() => {
                match event {
                    Some(AppEvent::Key(key)) => {
                        app.handle_key(key).await;
                    }
                    Some(AppEvent::Mouse(mouse)) => {
                        app.handle_mouse(mouse).await;
                    }
                    Some(AppEvent::Hook(hook_event)) => {
                        app.handle_hook_event(hook_event);
                    }
                    Some(AppEvent::Paste(text)) => app.handle_paste(&text),
                    Some(AppEvent::Resize) => {}
                    Some(AppEvent::Diff { id, request, result }) => {
                        app.handle_diff_loaded(&id, request, result);
                    }
                    Some(AppEvent::PublishPlanned { run, result }) => {
                        app.handle_publish_planned(run, result);
                    }
                    Some(AppEvent::Published { run, result }) => app.handle_published(run, result),
                    Some(AppEvent::Session(id)) => {
                        redraw = app.handle_session_update(&id);
                        output_pending |= redraw;
                    }
                    None => break,
                }
            }
            _ = tokio::time::sleep_until(next_draw.into()) => {
                draw_at = Some(next_draw);
                redraw = false;
            }
            _ = drain_interval.tick() => {
                app.drain_all_buffers().await;
            }
        }
        if redraw {
            let now = std::time::Instant::now();
            let at = match last_output_draw {
                Some(last) if output_pending => now.max(last + MIN_FRAME),
                _ => now,
            };
            draw_at = Some(draw_at.map_or(at, |planned| planned.min(at)));
        }
    }
    Ok(())
}

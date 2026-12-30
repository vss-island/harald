//! The background process that owns one session's terminal.

use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::mpsc::{channel, sync_channel, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

use super::protocol::{Event, Request, VERSION};
use super::screen::Screen;
use super::spec::{HostPaths, HostSpec};

/// Output frames a client may fall behind by before it is disconnected. It
/// then reconnects and starts from a fresh snapshot, so a stuck client never
/// slows the agent down.
const CLIENT_BACKLOG: usize = 256;
const READ_CHUNK: usize = 16 * 1024;
/// How long the program and those it started get to exit by themselves when
/// the session is killed.
const EXIT_GRACE: Duration = Duration::from_secs(3);
/// How long to wait for programs that were forced to end.
const FORCED_EXIT: Duration = Duration::from_millis(100);

struct Core {
    screen: Screen,
    master: Option<Box<dyn MasterPty + Send>>,
    clients: Vec<SyncSender<Vec<u8>>>,
    exited: Option<i32>,
}

impl Core {
    fn broadcast(&mut self, event: &Event) {
        let frame = event.encode();
        self.clients.retain(|c| c.try_send(frame.clone()).is_ok());
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 || self.screen.size() == (cols, rows) {
            return;
        }
        if let Some(master) = &self.master {
            let _ = master.resize(pty_size(cols, rows));
        }
        self.screen.resize(cols, rows);
        let (cols, rows) = self.screen.size();
        self.broadcast(&Event::Resized { cols, rows });
    }
}

struct Host {
    core: Mutex<Core>,
    input: Sender<Vec<u8>>,
    /// The program, until it is stopped.
    pid: Mutex<Option<u32>>,
    done: Sender<()>,
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }
}

/// Entry point of the `__host` subcommand.
pub fn run(spec_path: &Path) -> Result<()> {
    // Leave the terminal Herald runs in, so closing it does not end the session.
    // SAFETY: this only affects this process and has no preconditions.
    unsafe {
        libc::setsid();
    }
    crate::keep_files_private();
    let spec = HostSpec::load(spec_path)?;
    let paths = HostPaths::from_spec(spec_path);
    let _ = std::env::set_current_dir("/");
    serve(&spec, &paths)
}

/// Run the session until a client asks for it to be killed.
///
/// When the program exits by itself the host stays, so its last screen can
/// still be read.
pub fn serve(spec: &HostSpec, paths: &HostPaths) -> Result<()> {
    let mut screen = Screen::new(spec.cols, spec.rows);
    let started = start_program(spec);
    let (input, input_rx) = channel::<Vec<u8>>();
    let (done, done_rx) = channel();

    let (program, master, exited) = match started {
        Ok(p) => (Some((p.child, p.reader, p.writer)), Some(p.master), None),
        Err(e) => {
            screen.feed(format!("Could not start {}: {:#}\r\n", spec.program, e).as_bytes());
            (None, None, Some(127))
        }
    };
    let host = Arc::new(Host {
        core: Mutex::new(Core { screen, master, clients: Vec::new(), exited }),
        input,
        pid: Mutex::new(program.as_ref().and_then(|(child, ..)| child.process_id())),
        done,
    });

    if let Some((child, reader, mut writer)) = program {
        std::thread::spawn(move || {
            while let Ok(bytes) = input_rx.recv() {
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
        });
        let output = {
            let host = host.clone();
            std::thread::spawn(move || forward_output(&host, reader))
        };
        let host = host.clone();
        std::thread::spawn(move || wait_for_exit(&host, child, output));
    }

    let _ = std::fs::remove_file(&paths.socket);
    let listener = UnixListener::bind(&paths.socket).context("binding session socket")?;
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(stream) => {
                    let host = host.clone();
                    std::thread::spawn(move || {
                        let _ = handle_client(&host, stream);
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });

    let _ = done_rx.recv();
    paths.remove();
    Ok(())
}

struct Program {
    child: Box<dyn Child + Send + Sync>,
    master: Box<dyn MasterPty + Send>,
    reader: Box<dyn Read + Send>,
    writer: Box<dyn Write + Send>,
}

fn start_program(spec: &HostSpec) -> Result<Program> {
    // Without this check the program would quietly start in the home directory.
    if !spec.cwd.is_dir() {
        anyhow::bail!("{} is not a directory", spec.cwd.display());
    }
    let pair = native_pty_system().openpty(pty_size(spec.cols, spec.rows))?;
    let mut cmd = CommandBuilder::new(&spec.program);
    cmd.args(&spec.args);
    cmd.cwd(&spec.cwd);
    // The host keeps its own files private, but not those the program creates.
    cmd.umask(crate::user_umask());
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    // The program is not inside the tmux Herald may have been started from.
    for name in ["TMUX", "TMUX_PANE", "TERM_PROGRAM", "TERM_PROGRAM_VERSION"] {
        cmd.env_remove(name);
    }
    let child = pair.slave.spawn_command(cmd)?;
    // Close our copy, or reads would not end when the program exits.
    drop(pair.slave);
    Ok(Program {
        child,
        reader: pair.master.try_clone_reader()?,
        writer: pair.master.take_writer()?,
        master: pair.master,
    })
}

fn forward_output(host: &Host, mut reader: Box<dyn Read + Send>) {
    let mut buf = vec![0u8; READ_CHUNK];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            // Linux reports EIO once the program has closed the terminal.
            Err(_) => return,
        };
        let mut core = host.core.lock().unwrap();
        core.screen.feed(&buf[..n]);
        let replies = core.screen.take_replies();
        core.broadcast(&Event::Output(buf[..n].to_vec()));
        drop(core);
        if !replies.is_empty() {
            let _ = host.input.send(replies);
        }
    }
}

/// Wait for a process to end, but leave it for `stop_program` to collect.
///
/// Until then its id, which is also that of its process group, is not reused.
/// So programs it left behind can still be stopped safely.
fn exit_code(pid: u32) -> i32 {
    loop {
        // SAFETY: `info` is plain data that `waitid` fills in.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let options = libc::WEXITED | libc::WNOWAIT;
        if unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) } == 0 {
            // SAFETY: the status is set for a process that ended.
            let status = unsafe { info.si_status() };
            return if info.si_code == libc::CLD_EXITED { status } else { 1 };
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return -1;
        }
    }
}

fn wait_for_exit(
    host: &Host,
    mut child: Box<dyn Child + Send + Sync>,
    output: std::thread::JoinHandle<()>,
) {
    let code = match child.process_id() {
        Some(pid) => exit_code(pid),
        None => child.wait().map(|s| s.exit_code() as i32).unwrap_or(-1),
    };
    // Let the last output through first. A leftover background process can
    // hold the terminal open, so do not wait for it forever.
    let deadline = Instant::now() + Duration::from_millis(500);
    while !output.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let mut core = host.core.lock().unwrap();
    core.exited = Some(code);
    core.broadcast(&Event::Exited { code });
}

fn handle_client(host: &Arc<Host>, mut stream: UnixStream) -> Result<()> {
    // macOS refuses this once the other side has closed the connection. What it
    // sent before that still counts: it can be a request to stop.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let Request::Hello { cols, rows, .. } = Request::read(&mut stream)? else {
        anyhow::bail!("client did not say hello");
    };
    let _ = stream.set_read_timeout(None);

    let (tx, rx) = sync_channel::<Vec<u8>>(CLIENT_BACKLOG);
    {
        // Registering under the same lock as the snapshot means the client
        // misses no output and sees none twice.
        let mut core = host.core.lock().unwrap();
        core.resize(cols, rows);
        let (cols, rows) = core.screen.size();
        let data = core.screen.snapshot();
        tx.send(Event::Hello { version: VERSION }.encode())?;
        for frame in Event::snapshot_frames(cols, rows, data) {
            tx.send(frame)?;
        }
        if let Some(code) = core.exited {
            tx.send(Event::Exited { code }.encode())?;
        }
        core.clients.push(tx);
    }
    let mut out = stream.try_clone()?;
    std::thread::spawn(move || {
        while let Ok(frame) = rx.recv() {
            if out.write_all(&frame).is_err() {
                break;
            }
        }
        let _ = out.shutdown(std::net::Shutdown::Both);
    });

    loop {
        match Request::read(&mut stream)? {
            Request::Hello { .. } => {}
            Request::Input(bytes) => {
                let _ = host.input.send(bytes);
            }
            Request::Resize { cols, rows } => host.core.lock().unwrap().resize(cols, rows),
            Request::Kill => {
                stop_program(host);
                let _ = host.done.send(());
                return Ok(());
            }
        }
    }
}

/// End the program and what it left running: ask first, then force it.
fn stop_program(host: &Host) {
    // Held to the end, so that a second request waits and then finds nothing.
    let mut program = host.pid.lock().unwrap();
    let Some(pid) = program.take() else { return };
    let pid = pid as libc::pid_t;
    // SAFETY: plain signal calls. The program leads its own process group, and
    // the group's id stays reserved while the program is not collected or the
    // group has other members. Signal 0 only checks whether it has any.
    let signal = |sig| unsafe { libc::killpg(pid, sig) } == 0;
    // SAFETY: a null status is allowed.
    let collect = || unsafe { libc::waitpid(pid, std::ptr::null_mut(), 0) };
    let wait_until = |deadline, done: &dyn Fn() -> bool| {
        while !done() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    };

    signal(libc::SIGHUP);
    signal(libc::SIGTERM);
    let deadline = Instant::now() + EXIT_GRACE;
    if wait_until(deadline, &|| host.core.lock().unwrap().exited.is_some()) {
        collect();
        if !wait_until(deadline, &|| !signal(0)) {
            signal(libc::SIGKILL);
        }
    } else {
        signal(libc::SIGKILL);
        collect();
    }
    // The session's worktree may be removed next, so let them end first.
    wait_until(Instant::now() + FORCED_EXIT, &|| !signal(0));
}

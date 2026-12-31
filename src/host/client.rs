//! Harald's connection to a session host.

use std::io::ErrorKind;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

use super::protocol::{Event, Request, VERSION};
use super::screen::Screen;
use super::spec::{HostPaths, HostSpec};
use super::HOST_SUBCOMMAND;

const START_TIMEOUT: Duration = Duration::from_secs(5);
/// The host gives the program three seconds to exit before forcing it.
const KILL_TIMEOUT: Duration = Duration::from_secs(5);

/// Called when a session has something new to show.
pub type Notify = Arc<dyn Fn() + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    Running,
    /// The program ended. Its last screen is still there.
    Exited(i32),
    /// The host is gone, for example after a reboot.
    Lost,
}

struct Shared {
    paths: HostPaths,
    screen: Mutex<Screen>,
    state: Mutex<LinkState>,
    stream: Mutex<Option<UnixStream>>,
    size: Mutex<(u16, u16)>,
    /// Set while a notification is waiting to be drawn, so that a busy
    /// session does not flood the event loop.
    dirty: AtomicBool,
    closing: AtomicBool,
    notify: Notify,
}

pub struct HostClient {
    shared: Arc<Shared>,
    requests: Sender<Request>,
}

/// Start a background host for `spec` and connect to it.
pub fn launch(spec: &HostSpec, paths: &HostPaths, notify: Notify) -> Result<HostClient> {
    let exe = std::env::current_exe().context("finding the harald binary")?;
    spec.save(&paths.spec)?;
    let started = start_host(&exe, paths).and_then(|mut child| {
        let client = HostClient::connect(paths, (spec.cols, spec.rows), notify);
        if client.is_err() {
            // Nobody would find it again. Its program ends with the terminal.
            let _ = child.kill();
        }
        // Reap the host if it ends while this Harald is still running.
        std::thread::spawn(move || child.wait());
        client
    });
    if started.is_err() {
        paths.remove();
    }
    started
}

fn start_host(exe: &std::path::Path, paths: &HostPaths) -> Result<Child> {
    let log = std::fs::File::create(&paths.log).context("creating session log")?;
    let mut command = Command::new(exe);
    let mut child = crate::with_user_umask(&mut command)
        .arg(HOST_SUBCOMMAND)
        .arg(&paths.spec)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .context("starting the session process")?;

    let deadline = Instant::now() + START_TIMEOUT;
    while UnixStream::connect(&paths.socket).is_err() {
        if let Some(status) = child.try_wait()? {
            let log = std::fs::read_to_string(&paths.log).unwrap_or_default();
            anyhow::bail!("the session process stopped ({status}): {}", log.trim());
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("the session process did not start in time");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Ok(child)
}

/// Whether a failed connection means that no host is listening any more.
pub fn host_is_gone(e: &std::io::Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused)
}

fn open(shared: &Shared) -> std::io::Result<UnixStream> {
    let mut stream = UnixStream::connect(&shared.paths.socket)?;
    let (cols, rows) = *shared.size.lock().unwrap();
    Request::Hello { version: VERSION, cols, rows }.write(&mut stream)?;
    Ok(stream)
}

impl HostClient {
    fn new_shared(
        paths: &HostPaths,
        size: (u16, u16),
        state: LinkState,
        notify: Notify,
    ) -> Arc<Shared> {
        Arc::new(Shared {
            paths: paths.clone(),
            screen: Mutex::new(Screen::new(size.0, size.1)),
            state: Mutex::new(state),
            stream: Mutex::new(None),
            size: Mutex::new(size),
            dirty: AtomicBool::new(false),
            closing: AtomicBool::new(false),
            notify,
        })
    }

    /// Connect to a running host.
    pub fn connect(paths: &HostPaths, size: (u16, u16), notify: Notify) -> Result<Self> {
        let shared = Self::new_shared(paths, size, LinkState::Running, notify);
        let stream = open(&shared).context("connecting to the session process")?;
        *shared.stream.lock().unwrap() = Some(stream.try_clone()?);

        {
            let shared = shared.clone();
            std::thread::spawn(move || shared.receive(stream));
        }
        let (requests, rx) = channel::<Request>();
        {
            let shared = shared.clone();
            std::thread::spawn(move || {
                // One thread writes, so keys always arrive in order.
                while let Ok(request) = rx.recv() {
                    let stream = shared.stream.lock().unwrap().as_ref().map(|s| s.try_clone());
                    if let Some(Ok(mut stream)) = stream {
                        // The receiving side notices a broken connection.
                        let _ = request.write(&mut stream);
                    }
                }
            });
        }
        Ok(Self { shared, requests })
    }

    /// A session whose host cannot be reached. It can only be removed.
    pub fn lost(paths: &HostPaths, message: &str) -> Self {
        let shared = Self::new_shared(paths, (80, 24), LinkState::Lost, Arc::new(|| {}));
        shared.screen.lock().unwrap().feed(message.as_bytes());
        Self { shared, requests: channel().0 }
    }

    /// One that seems to run, with this on its screen.
    #[cfg(test)]
    pub fn showing(paths: &HostPaths, text: &str) -> Self {
        let client = Self::lost(paths, text);
        *client.shared.state.lock().unwrap() = LinkState::Running;
        client
    }

    pub fn state(&self) -> LinkState {
        *self.shared.state.lock().unwrap()
    }

    pub fn screen(&self) -> MutexGuard<'_, Screen> {
        self.shared.screen.lock().unwrap()
    }

    /// Call before drawing, so that later output asks for another draw.
    pub fn clear_dirty(&self) {
        self.shared.dirty.store(false, Ordering::Release);
    }

    pub fn send_input(&self, bytes: Vec<u8>) {
        let _ = self.requests.send(Request::Input(bytes));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let mut size = self.shared.size.lock().unwrap();
        if *size != (cols, rows) {
            *size = (cols, rows);
            let _ = self.requests.send(Request::Resize { cols, rows });
        }
    }

    /// End the program and its host, and wait until both are gone.
    ///
    /// Returns whether the host was still there. After an error the session may
    /// still be running, and stays usable.
    pub async fn kill(&self) -> Result<bool> {
        // Uses its own connection, because the usual one may be broken.
        let deadline = Instant::now() + KILL_TIMEOUT;
        let connection = match open(&self.shared) {
            Ok(mut stream) => {
                Request::Kill.write(&mut stream).context("asking the session to stop")?;
                Some(stream)
            }
            Err(e) if host_is_gone(&e) => None,
            Err(e) => return Err(e).context("connecting to the session process"),
        };
        while connection.is_some() && self.shared.paths.socket.exists() {
            if Instant::now() > deadline {
                anyhow::bail!("the session process did not stop in time");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.shared.closing.store(true, Ordering::Release);
        self.shared.paths.remove();
        Ok(connection.is_some())
    }
}

impl Drop for HostClient {
    fn drop(&mut self) {
        // Only disconnects. The session keeps running.
        self.shared.closing.store(true, Ordering::Release);
        if let Some(stream) = self.shared.stream.lock().unwrap().take() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }
}

impl Shared {
    fn changed(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            (self.notify)();
        }
    }

    fn set_state(&self, state: LinkState) {
        *self.state.lock().unwrap() = state;
        // Always sent, because a background session may already be dirty.
        self.dirty.store(true, Ordering::Release);
        (self.notify)();
    }

    fn receive(&self, mut stream: UnixStream) {
        loop {
            let connected = Instant::now();
            while let Ok(event) = Event::read(&mut stream) {
                self.apply(event);
            }
            if self.closing.load(Ordering::Acquire) {
                return;
            }
            // Do not spin if every new connection ends at once.
            if connected.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(200));
            }
            // The host drops a client that falls too far behind. Connect again
            // and carry on from its snapshot.
            match self.reopen() {
                Some(again) => stream = again,
                None => {
                    self.set_state(LinkState::Lost);
                    return;
                }
            }
        }
    }

    fn reopen(&self) -> Option<UnixStream> {
        for _ in 0..20 {
            // Held while connecting, so that a new size goes either with the
            // greeting or over the new connection, and never over the old one.
            let mut current = self.stream.lock().unwrap();
            match open(self) {
                Ok(stream) => {
                    *current = stream.try_clone().ok();
                    return Some(stream);
                }
                Err(e) if host_is_gone(&e) => return None,
                Err(_) => {
                    drop(current);
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
        None
    }

    fn apply(&self, event: Event) {
        match event {
            Event::Hello { version } => {
                if version != VERSION {
                    tracing::warn!(version, "session was started by a different Harald version");
                }
                return;
            }
            Event::Snapshot { cols, rows, data } => {
                let mut fresh = Screen::new(cols, rows);
                fresh.feed(&data);
                *self.screen.lock().unwrap() = fresh;
            }
            Event::Output(bytes) => {
                let mut screen = self.screen.lock().unwrap();
                screen.feed(&bytes);
                // The host already answered these.
                screen.take_replies();
            }
            Event::Resized { cols, rows } => self.screen.lock().unwrap().resize(cols, rows),
            Event::Exited { code } => {
                self.set_state(LinkState::Exited(code));
                return;
            }
        }
        self.changed();
    }
}

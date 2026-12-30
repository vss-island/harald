//! Runs the real `herald` binary in a terminal, with a stand-in for `claude`,
//! and checks that sessions survive Herald without tmux.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};

struct Size(u16, u16);

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.1 as usize
    }
    fn screen_lines(&self) -> usize {
        self.1 as usize
    }
    fn columns(&self) -> usize {
        self.0 as usize
    }
}

fn pty_size(cols: u16, rows: u16) -> PtySize {
    PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }
}

struct Herald {
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    term: Arc<Mutex<Term<VoidListener>>>,
}

impl Herald {
    fn start(home: &Path) -> Self {
        let pair = native_pty_system().openpty(pty_size(120, 30)).unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_herald"));
        cmd.cwd(home);
        cmd.env("HOME", home);
        cmd.env("TERM", "xterm-256color");
        cmd.env("HERALD_BACKEND", "native");
        cmd.env("HERALD_STATE_DIR", home.join("s"));
        cmd.env("XDG_RUNTIME_DIR", home.join("r"));
        cmd.env("XDG_DATA_HOME", home.join("d"));
        // Keeps any real tmux sessions on this machine out of the test.
        cmd.env("TMUX_TMPDIR", home);
        cmd.env("PATH", format!("{}:/usr/bin:/bin", home.join("bin").display()));
        let child = pair.slave.spawn_command(cmd).unwrap();
        drop(pair.slave);

        let term = Arc::new(Mutex::new(Term::new(Config::default(), &Size(120, 30), VoidListener)));
        let mut reader = pair.master.try_clone_reader().unwrap();
        let shared = term.clone();
        std::thread::spawn(move || {
            let mut parser: Processor = Processor::new();
            let mut buf = [0u8; 8192];
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                parser.advance(&mut *shared.lock().unwrap(), &buf[..n]);
            }
        });
        Self { child, writer: pair.master.take_writer().unwrap(), master: pair.master, term }
    }

    fn text(&self) -> String {
        let term = self.term.lock().unwrap();
        let mut out = String::new();
        for line in 0..term.screen_lines() {
            let row = &term.grid()[Line(line as i32)];
            out.extend((0..term.columns()).map(|c| row[Column(c)].c));
            out.push('\n');
        }
        out
    }

    fn wait_for(&self, wanted: &str) {
        self.wait(wanted, |text| text.contains(wanted));
    }

    fn wait(&self, what: &str, ready: impl Fn(&str) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready(&self.text()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, keys: &str) {
        self.writer.write_all(keys.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    /// Open the dialog and start a session.
    fn new_session(&mut self, nickname: &str, prompt: &str) {
        self.wait_for("SIDEBAR");
        self.send("n");
        self.wait_for("NEW SESSION");
        self.send(nickname);
        self.wait_for(nickname);
        // Past the provider and directory fields. There is no worktree field,
        // because the directory is not a git repository.
        self.send("\r\r\r");
        self.wait_for(":launch");
        self.send(prompt);
        self.wait_for(prompt);
        self.send("\r");
        self.wait_for("TERMINAL");
    }
}

impl Drop for Herald {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn home() -> tempfile::TempDir {
    // A short path, because Unix socket paths have a length limit.
    let home = tempfile::Builder::new().prefix("h").tempdir_in("/tmp").unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    let claude = bin.join("claude");
    std::fs::write(
        &claude,
        "#!/bin/sh\n\
         trap 'echo interrupted' INT\n\
         echo \"args: $*\"\n\
         echo \"size: $(stty size)\"\n\
         trap 'echo \"size: $(stty size)\"' WINCH\n\
         while :; do\n\
           if read -r line; then\n\
             [ \"$line\" = quit ] && exit 0\n\
             [ -n \"$line\" ] && echo \"heard: $line\"\n\
           fi\n\
         done\n",
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    home
}

#[test]
fn session_survives_a_herald_crash() {
    let home = home();
    let mut herald = Herald::start(home.path());
    herald.new_session("demo", "do the thing");
    herald.wait_for("args: -- do the thing");
    // 70% of 120 columns, less the border; 30 rows, less border and status bar.
    herald.wait_for("size: 27 82");
    herald.send("hello\r");
    herald.wait_for("heard: hello");

    // Drop kills Herald with SIGKILL.
    drop(herald);

    let mut herald = Herald::start(home.path());
    herald.wait_for("heard: hello");
    herald.wait_for("do the thing");
    herald.send("\r");
    herald.wait_for("TERMINAL");
    herald.send("again\r");
    herald.wait_for("heard: again");

    // Ctrl+C reaches the program instead of typing "C-c".
    herald.send("\x03");
    herald.wait_for("interrupted");
    assert!(!herald.text().contains("C-c"));

    herald.master.resize(pty_size(100, 30)).unwrap();
    herald.wait_for("size: 27 68");

    // Ctrl+G, then x: the session and its files are gone.
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.send("x");
    herald.wait_for("Press 'n'");
    assert_eq!(std::fs::read_dir(home.path().join("s")).unwrap().count(), 0);
}

#[test]
fn quitting_keeps_the_session_and_its_exit_is_shown() {
    let home = home();
    let mut herald = Herald::start(home.path());
    herald.new_session("demo", "do the thing");
    herald.wait_for("args: -- do the thing");
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.send("q");
    let deadline = Instant::now() + Duration::from_secs(5);
    while herald.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "herald did not quit");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(herald);

    let mut herald = Herald::start(home.path());
    herald.wait_for("args: -- do the thing");
    herald.send("\r");
    herald.wait_for("TERMINAL");
    herald.send("quit\r");
    herald.wait_for("stopped");
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.send("x");
    herald.wait_for("Press 'n'");
}

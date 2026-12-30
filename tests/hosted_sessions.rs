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
        Self::start_in(home, home)
    }

    fn start_in(home: &Path, dir: &Path) -> Self {
        let pair = native_pty_system().openpty(pty_size(120, 30)).unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_herald"));
        cmd.cwd(dir);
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

/// A home directory for one test. Session hosts outlive Herald on purpose, so
/// the ones still running are stopped at the end.
struct Home(tempfile::TempDir);

impl Home {
    fn path(&self) -> &Path {
        self.0.path()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // The program ends when its host's terminal closes.
        let pattern = format!("__host {}/", self.path().display());
        let _ = std::process::Command::new("pkill").args(["-KILL", "-f", &pattern]).status();
    }
}

fn home() -> Home {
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
    Home(home)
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

/// Run a shell command in `dir` and return what it prints.
fn sh(dir: &Path, script: &str) -> String {
    let out = std::process::Command::new("sh")
        .args(["-c", script])
        .current_dir(dir)
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn replace_claude(home: &Path, script: &str) {
    std::fs::write(home.join("bin/claude"), script).unwrap();
}

#[test]
fn diff_comments_reach_the_prompt() {
    let home = home();
    // `\\x1b[?2004h` tells terminals that the program understands pastes.
    replace_claude(home.path(), "#!/bin/sh\nprintf '\\033[?2004hready\\n'\nexec cat -v\n");
    std::fs::create_dir(home.path().join("proj")).unwrap();
    sh(&home.path().join("proj"), "git init -q .; echo hello > new.txt");
    let mut herald = Herald::start_in(home.path(), &home.path().join("proj"));
    herald.new_session("demo", "do it");
    herald.wait_for("ready");
    herald.send("\x07v");
    herald.wait_for("new.txt");
    herald.send("c");
    herald.wait_for("Comment:");
    herald.send("say goodbye\r");
    herald.wait_for("1 comment");
    herald.send("s");
    herald.wait_for("insert comments");
    assert!(!herald.text().contains("say goodbye"));
    herald.send("\x13");
    herald.wait_for("say goodbye^[[201~");
    herald.wait(":quit", |text| !text.contains("insert comments"));
    herald.wait_for("Please address these review comments");
}

#[test]
fn changes_become_a_pull_request() {
    let home = home();
    replace_claude(home.path(), "#!/bin/sh\necho made > made.txt\necho ready\nexec cat\n");
    let gh = home.path().join("bin/gh");
    std::fs::write(
        &gh,
        "#!/bin/sh\ncase \"$1 $2\" in\n\
         'repo view') echo 'https://example.com/a/b PRIVATE';;\n\
         'pr create') echo \"$*\" > \"$HOME/gh-args\"; echo https://example.com/a/b/pull/1;;\n\
         esac\n",
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let proj = home.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    sh(
        &proj,
        "git init -q -b main . && git config user.name a && git config user.email a@example.com
         git commit -q --allow-empty -m x && git init -q --bare ../remote.git
         git remote add origin ../remote.git && git push -q origin main",
    );
    // A worktree lives elsewhere, so the remote needs a full path.
    let remote = home.path().join("remote.git");
    sh(&proj, &format!("git remote set-url origin {}", remote.display()));

    let mut herald = Herald::start_in(home.path(), &proj);
    herald.wait_for("SIDEBAR");
    herald.send("n");
    herald.wait_for("NEW SESSION");
    herald.send("demo\r\r\r \r");
    herald.wait_for(":launch");
    herald.send("add a file\r");
    herald.wait_for("ready");
    herald.send("\x07v");
    herald.wait_for("made.txt");
    herald.send("P");
    herald.wait_for("Publish Changes");
    herald.send(" now\x1b[A\r");
    herald.wait_for("on example.com/a/b (private)");
    herald.wait_for("A made.txt");
    herald.send("\r");
    herald.wait_for("Opened https://example.com/a/b/pull/1");
    let args = std::fs::read_to_string(home.path().join("gh-args")).unwrap();
    assert!(args.contains("--repo example.com/a/b --head herald/demo-"), "{args}");
    assert!(args.contains("--title add a file now --body - add a file now --base main"), "{args}");
    herald.send("\r");
    herald.wait_for("No changes");
    let branches = sh(&remote, "git log --format=%s --name-only -1 --branches='herald/*'");
    assert!(branches.contains("add a file now") && branches.contains("made.txt"), "{branches}");
}

/// A program that names itself in a file and never ends by itself.
const NAMED_CLAUDE: &str = "#!/bin/sh\necho $$ > \"$HOME/pid\"\necho ready\nwhile :; do sleep 1; done\n";

#[test]
fn files_the_program_creates_have_normal_permissions() {
    let home = home();
    replace_claude(home.path(), "#!/bin/sh\ntouch made\necho \"umask: $(umask)\"\nexec cat\n");
    let expected = sh(home.path(), "umask");
    let mut herald = Herald::start(home.path());
    herald.new_session("demo", "do it");
    herald.wait_for("umask: ");
    herald.wait_for(&format!("umask: {expected}"));
    assert_ne!(expected, "0077", "this test needs an ordinary umask");
}

#[test]
fn launch_needs_a_real_directory_and_survives_any_prompt() {
    let home = home();
    std::fs::create_dir(home.path().join("proj")).unwrap();
    replace_claude(home.path(), "#!/bin/sh\necho \"cwd: $(basename \"$PWD\").\"\nexec cat\n");
    let mut herald = Herald::start(home.path());
    herald.wait_for("SIDEBAR");
    herald.send("n");
    herald.wait_for("NEW SESSION");
    herald.send("demo\r\r");
    herald.send(&"\x7f".repeat(80));
    herald.send("missing\r");
    herald.wait_for(":launch");
    let prompt = "a".repeat(38) + "—— rest of it";
    herald.send(&format!("\x1b[200~{prompt}\x1b[201~"));
    herald.wait_for("rest of it");
    herald.send("\r");
    herald.wait_for("Not a directory: \"missing\"");
    // The dialog is still there, at the directory. A relative path works too.
    herald.send(&"\x7f".repeat(7));
    herald.send("proj\r");
    herald.wait_for(":launch");
    herald.send("\r");
    herald.wait_for("cwd: proj.");
    drop(herald);
    Herald::start(home.path()).wait_for("cwd: proj.");
}

#[test]
fn a_failed_kill_keeps_the_worktree() {
    let home = home();
    replace_claude(home.path(), NAMED_CLAUDE);
    sh(
        home.path(),
        "git init -q . && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x",
    );
    let mut herald = Herald::start(home.path());
    herald.wait_for("SIDEBAR");
    herald.send("n");
    herald.wait_for("NEW SESSION");
    herald.send("demo\r\r\r \r");
    herald.wait_for(":launch");
    herald.send("do it\r");
    herald.wait_for("ready");
    let worktrees = || sh(home.path(), "git worktree list").lines().count();
    assert_eq!(worktrees(), 2);

    let program = std::fs::read_to_string(home.path().join("pid")).unwrap();
    let program = program.trim();
    let host = sh(home.path(), &format!("ps -o ppid= -p {program}"));
    sh(home.path(), &format!("kill -STOP {host}"));
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.send("x");
    herald.wait_for("Not killed");
    herald.wait_for("demo");
    assert_eq!(worktrees(), 2);

    // Once the host responds again, it can be killed as usual.
    sh(home.path(), &format!("kill -CONT {host}"));
    herald.wait_for("stopped");
    herald.send("x");
    herald.wait_for("Press 'n'");
    assert_eq!(sh(home.path(), &format!("ps -o pid= -p {program}")), "");
}

#[test]
fn an_ended_session_stops_asking_for_attention() {
    let home = home();
    let mut herald = Herald::start(home.path());
    herald.new_session("demo", "do it");
    herald.wait_for("args:");
    let socket = sh(home.path(), "ls r/herald/*.sock");
    let id = Path::new(&socket).file_stem().unwrap().to_str().unwrap().to_string();
    let event = format!(
        r#"{{"session_id":"{id}","hook_event_name":"PermissionRequest","tool_name":"Edit"}}"#
    );
    let mut stream = std::os::unix::net::UnixStream::connect(home.path().join(&socket)).unwrap();
    stream.write_all(format!("{event}\n").as_bytes()).unwrap();
    drop(stream);
    herald.wait_for("1 need attention");
    herald.send("quit\r");
    herald.wait_for("stopped");
    herald.wait_for("all clear");

    // A late event does not bring it back.
    let mut stream = std::os::unix::net::UnixStream::connect(home.path().join(&socket)).unwrap();
    stream.write_all(format!("{event}\n").as_bytes()).unwrap();
    drop(stream);
    std::thread::sleep(Duration::from_millis(300));
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.wait_for("all clear");
}

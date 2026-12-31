//! Runs the real `harald` binary in a terminal, with a stand-in for `claude`,
//! and checks that sessions survive Harald without tmux.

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

struct Harald {
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    term: Arc<Mutex<Term<VoidListener>>>,
}

impl Harald {
    fn start(home: &Path) -> Self {
        Self::start_in(home, home)
    }

    fn start_in(home: &Path, dir: &Path) -> Self {
        let pair = native_pty_system().openpty(pty_size(120, 30)).unwrap();
        let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_harald"));
        cmd.cwd(dir);
        cmd.env("HOME", home);
        // Neither the usual one nor the one Harald uses for its own files.
        cmd.umask(Some(0o027));
        cmd.env("TERM", "xterm-256color");
        cmd.env("HARALD_BACKEND", "native");
        cmd.env("HARALD_STATE_DIR", home.join("s"));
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
        let deadline = Instant::now() + Duration::from_secs(30);
        while !ready(&self.text()) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}:\n{}", self.text());
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn send(&mut self, keys: &str) {
        self.writer.write_all(keys.as_bytes()).unwrap();
        self.writer.flush().unwrap();
    }

    /// Wait until new sessions go to this project.
    fn wait_for_project(&self, name: &str) {
        let heading = format!("│ {name} ");
        self.wait(name, |text| text.lines().any(|l| l.contains(&heading) && l.contains("+ ^T")));
    }

    /// Wait until a session in the list has this status.
    fn wait_for_status(&self, name: &str, status: &str) {
        let (name, status) = (format!(" {name} "), format!(" {status} │"));
        self.wait(&name, |text| {
            text.lines().any(|l| l.contains(&name) && l.trim_end().ends_with(&status))
        });
    }

    /// Start a session in the current project.
    fn new_session(&mut self) {
        self.wait_for("SIDEBAR");
        self.send("n");
        self.wait_for("TERMINAL");
    }

    /// Choose to run in a new worktree, and start a session.
    fn new_session_in_worktree(&mut self) {
        self.wait_for("SIDEBAR");
        self.send("N");
        self.wait_for("New worktree");
        self.send("\t ");
        self.wait_for("● New worktree");
        self.send("\r");
        self.wait_for("TERMINAL");
    }

    /// Press and release the left mouse button on a text.
    fn click(&mut self, wanted: &str) {
        self.wait_for(wanted);
        let text = self.text();
        let (y, line) = text.lines().enumerate().find(|(_, l)| l.contains(wanted)).unwrap();
        let x = line[..line.find(wanted).unwrap()].chars().count();
        self.send(&format!("\x1b[<0;{};{}M\x1b[<0;{0};{1}m", x + 1, y + 1));
    }
}

impl Drop for Harald {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A home directory for one test. Session hosts outlive Harald on purpose, so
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
         echo \"args: $1\"\n\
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
fn ctrl_backslash_starts_a_session_from_inside_one() {
    let home = home();
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.wait_for("args: --settings");
    harald.send("first\r");
    harald.wait_for("heard: first");
    // Once the first has been open for a moment. Holding the key starts only one.
    std::thread::sleep(Duration::from_millis(1100));
    for _ in 0..6 {
        harald.send("\x1c");
        std::thread::sleep(Duration::from_millis(33));
    }
    harald.wait("an empty second session", |text| {
        text.contains("args: --settings") && !text.contains("heard: first")
    });
    harald.wait_for("TERMINAL");
    harald.send("second\r");
    harald.wait_for("heard: second");
    harald.wait_for("Sessions (2)");
}

#[test]
fn session_survives_a_harald_crash() {
    let home = home();
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.wait_for("args: --settings");
    // 70% of 120 columns, less the border; 30 rows, less border and status bar.
    harald.wait_for("size: 27 82");
    harald.send("hello\r");
    harald.wait_for("heard: hello");

    // Drop kills Harald with SIGKILL.
    drop(harald);

    let mut harald = Harald::start(home.path());
    harald.wait_for("heard: hello");
    harald.send("\r");
    harald.wait_for("TERMINAL");
    harald.send("again\r");
    harald.wait_for("heard: again");

    // Ctrl+C reaches the program instead of typing "C-c".
    harald.send("\x03");
    harald.wait_for("interrupted");
    assert!(!harald.text().contains("C-c"));

    harald.master.resize(pty_size(100, 30)).unwrap();
    harald.wait_for("size: 27 68");

    // Ctrl+G, then x and y: the session and its files are gone.
    harald.send("\x07");
    harald.wait_for("SIDEBAR");
    harald.send("x");
    harald.wait_for("y: kill");
    harald.send("y");
    harald.wait_for("Press Ctrl+T");
    assert_eq!(std::fs::read_dir(home.path().join("s")).unwrap().count(), 0);
}

#[test]
fn quitting_keeps_the_session_and_its_exit_is_shown() {
    let home = home();
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.wait_for("args: --settings");
    harald.send("\x07");
    harald.wait_for("SIDEBAR");
    harald.send("q");
    let deadline = Instant::now() + Duration::from_secs(5);
    while harald.child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "harald did not quit");
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(harald);

    let mut harald = Harald::start(home.path());
    harald.wait_for("args: --settings");
    harald.send("\r");
    harald.wait_for("TERMINAL");
    harald.send("quit\r");
    harald.wait_for("stopped");
    harald.send("\x07");
    harald.wait_for("SIDEBAR");
    harald.send("x");
    harald.wait_for("y: kill");
    harald.send("y");
    harald.wait_for("Press Ctrl+T");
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
    replace_claude(home.path(), "#!/bin/sh\nprintf '\\033[?2004hhello\\n'\nexec cat -v\n");
    std::fs::create_dir(home.path().join("proj")).unwrap();
    sh(&home.path().join("proj"), "git init -q .; echo hello > new.txt");
    let mut harald = Harald::start_in(home.path(), &home.path().join("proj"));
    harald.new_session();
    harald.wait_for("hello");
    harald.send("\x07v");
    harald.wait_for("new.txt");
    harald.send("c");
    harald.wait_for("Comment:");
    harald.send("say goodbye\r");
    harald.wait_for("1 comment");
    harald.send("s");
    harald.wait_for("insert comments");
    assert!(!harald.text().contains("say goodbye"));
    harald.send("\x13");
    harald.wait_for("say goodbye^[[201~");
    harald.wait("^Q quit", |text| !text.contains("insert comments"));
    harald.wait_for("Please address these review comments");
}

#[test]
fn changes_become_a_pull_request() {
    let home = home();
    replace_claude(home.path(), "#!/bin/sh\necho made > made.txt\necho hello\nexec cat\n");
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

    let mut harald = Harald::start_in(home.path(), &proj);
    harald.new_session_in_worktree();
    harald.wait_for("hello");
    let id = session_ids(home.path()).remove(0);
    send_event(home.path(), &id, r#""hook_event_name":"UserPromptSubmit","prompt":"add a file""#);
    harald.wait_for("add-file");
    harald.send("\x07v");
    harald.wait_for("made.txt");
    harald.send("P");
    harald.wait_for("Publish Changes");
    harald.send(" now\x1b[A\r");
    harald.wait_for("on example.com/a/b (private)");
    harald.wait_for("A made.txt");
    harald.send("\r");
    harald.wait_for("Opened https://example.com/a/b/pull/1");
    let args = std::fs::read_to_string(home.path().join("gh-args")).unwrap();
    assert!(args.contains("--repo example.com/a/b --head harald/session-"), "{args}");
    assert!(args.contains("--title add a file now --body - add a file now --base main"), "{args}");
    harald.send("\r");
    harald.wait_for("No changes");
    let branches = sh(&remote, "git log --format=%s --name-only -1 --branches='harald/*'");
    assert!(branches.contains("add a file now") && branches.contains("made.txt"), "{branches}");
}

/// A program that names itself in a file and never ends by itself.
const NAMED_CLAUDE: &str = "#!/bin/sh\necho $$ > \"$HOME/pid\"\necho hello\nwhile :; do sleep 1; done\n";

#[test]
fn files_the_program_creates_have_normal_permissions() {
    let home = home();
    replace_claude(home.path(), "#!/bin/sh\ntouch made\necho \"umask: $(umask)\"\nexec cat\n");
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.wait_for("umask: 0027");
}

/// Ids of the sessions that Harald listens to.
fn session_ids(home: &Path) -> Vec<String> {
    let sockets = sh(home, "ls r/harald/*.sock");
    let id = |s: &str| Path::new(s).file_stem().unwrap().to_str().unwrap().to_string();
    sockets.lines().map(id).collect()
}

/// Send an event the way Claude Code's hooks do.
fn send_event(home: &Path, id: &str, fields: &str) {
    let socket = home.join(format!("r/harald/{id}.sock"));
    let mut stream = std::os::unix::net::UnixStream::connect(socket).unwrap();
    stream.write_all(format!("{{\"session_id\":\"{id}\",{fields}}}\n").as_bytes()).unwrap();
}

#[test]
fn a_session_can_start_in_another_project() {
    let home = home();
    for name in ["one", "two"] {
        std::fs::create_dir(home.path().join(name)).unwrap();
    }
    replace_claude(home.path(), "#!/bin/sh\necho \"cwd: $(basename \"$PWD\").\"\nexec cat\n");
    let mut harald = Harald::start_in(home.path(), &home.path().join("one"));
    harald.wait_for_project("one");
    harald.send("Nmissing\r");
    harald.wait_for("Not a directory: \"missing\"");
    // Ctrl+U clears the field. Tab completes the path.
    harald.send("\x15~/tw\t");
    harald.wait_for("~/two/");
    harald.send("\r");
    harald.wait_for("cwd: two.");
    harald.wait_for_project("two");
    drop(harald);

    // It is offered first the next time, unless Harald starts in a repository.
    let harald = Harald::start(home.path());
    harald.wait_for_project("two");
    drop(harald);
    sh(home.path(), "git init -q one");
    Harald::start_in(home.path(), &home.path().join("one")).wait_for_project("one");
}

#[test]
fn sessions_are_named_after_their_first_message() {
    let home = home();
    // Reports the message through the hooks it was given, like Claude Code.
    replace_claude(
        home.path(),
        "#!/bin/sh\necho hello\nwhile read -r line; do\n\
         command=$(python3 -c 'import json, sys\n\
         hooks = json.load(open(sys.argv[1]))[\"hooks\"][\"UserPromptSubmit\"]\n\
         print(hooks[0][\"hooks\"][0][\"command\"])' \"$2\")\n\
         printf '{\"hook_event_name\":\"UserPromptSubmit\",\"prompt\":\"%s\"}' \"$line\" \
         | sh -c \"$command\"\ndone\n",
    );
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.wait_for("hello");
    harald.wait_for_status("new-session", "ready");
    // A second one in the same folder, which must not be mistaken for it.
    harald.send("\x07");
    harald.new_session();
    harald.wait_for_status("new-session-2", "ready");
    harald.send("please add a button\r");
    harald.wait_for_status("add-button", "running");
    harald.wait_for_status("new-session", "ready");
    harald.send("something else\r");
    harald.click("○ new-session ");
    harald.send("fix the login bug\r");
    harald.wait_for_status("fix-login-bug", "running");
    drop(harald);

    let harald = Harald::start(home.path());
    harald.wait_for("fix-login-bug");
    harald.wait_for("add-button");
}

#[test]
fn sessions_can_be_started_and_opened_with_the_mouse() {
    let home = home();
    sh(
        home.path(),
        "git init -q . && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x",
    );
    let mut harald = Harald::start(home.path());
    harald.click("+ ^T");
    harald.wait_for("TERMINAL");
    harald.wait_for("args:");
    harald.click("+ Other project…");
    harald.wait_for("NEW SESSION");
    harald.click("New worktree");
    harald.wait_for("● New worktree");
    harald.click("Taken from");
    harald.send("mine");
    harald.click("Start (");
    harald.wait_for("▌○ mine");
    // The choice of a worktree is remembered.
    harald.wait_for("+ worktree ^T");
    assert_eq!(sh(home.path(), "git worktree list").lines().count(), 2);

    harald.click("○ new-session ");
    harald.wait_for("▌○ new-session");
    harald.wait_for("TERMINAL");
    harald.click("^G sidebar");
    harald.wait_for("SIDEBAR");
    harald.click("v changes");
    harald.wait_for("CHANGES");
    harald.click("○ mine ");
    harald.wait_for("TERMINAL");
    harald.click("+ Other project…");
    harald.wait_for("NEW SESSION");
    harald.click("Cancel (");
    harald.wait_for("TERMINAL");
}

#[test]
fn clicks_reach_programs_that_use_the_mouse() {
    let home = home();
    replace_claude(
        home.path(),
        "#!/bin/sh\nstty -icanon -echo\nprintf '\\033[?1000h\\033[?1006hhello\\n'\nexec cat -v\n",
    );
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.click("hello");
    harald.wait_for("^[[<0;1;1M^[[<0;1;1m");
}

#[test]
fn a_failed_kill_keeps_the_worktree() {
    let home = home();
    replace_claude(home.path(), NAMED_CLAUDE);
    sh(
        home.path(),
        "git init -q . && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x",
    );
    let mut harald = Harald::start(home.path());
    harald.new_session_in_worktree();
    harald.wait_for("hello");
    let worktrees = || sh(home.path(), "git worktree list").lines().count();
    assert_eq!(worktrees(), 2);

    let program = std::fs::read_to_string(home.path().join("pid")).unwrap();
    let program = program.trim();
    let host = sh(home.path(), &format!("ps -o ppid= -p {program}"));
    sh(home.path(), &format!("kill -STOP {host}"));
    harald.send("\x07");
    harald.wait_for("SIDEBAR");
    harald.send("x");
    harald.wait_for("y: kill and delete worktree");
    harald.send("y");
    harald.wait_for("Not killed");
    harald.wait_for("new-session");
    assert_eq!(worktrees(), 2);

    // Once the host responds again, it can be killed as usual.
    sh(home.path(), &format!("kill -CONT {host}"));
    harald.wait_for("stopped");
    harald.send("x");
    harald.wait_for("y: kill");
    harald.send("y");
    harald.wait_for("Press Ctrl+T");
    assert_eq!(sh(home.path(), &format!("ps -o pid= -p {program}")), "");
}

#[test]
fn killing_a_session_with_a_worktree_asks_first() {
    let home = home();
    replace_claude(home.path(), NAMED_CLAUDE);
    sh(
        home.path(),
        "git init -q . && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x",
    );
    let mut harald = Harald::start(home.path());
    harald.new_session_in_worktree();
    harald.wait_for("hello");
    let worktrees = || sh(home.path(), "git worktree list").lines().count();
    harald.send("\x07");
    harald.wait_for("SIDEBAR");

    harald.send("x");
    harald.wait_for("y: kill and delete worktree");
    harald.send("n");
    harald.wait_for("^Q quit");
    harald.wait_for("Sessions (1)");
    assert_eq!(worktrees(), 2);

    harald.send("x");
    harald.wait_for("y: kill and delete worktree");
    harald.send("y");
    harald.wait_for("Press Ctrl+T");
    assert_eq!(worktrees(), 1);
    assert_eq!(sh(home.path(), "git branch --list 'harald/*'"), "");
}

#[test]
fn typing_to_a_session_that_does_not_start_is_harmless() {
    let home = home();
    let proj = home.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    sh(
        &proj,
        "git init -q . && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x",
    );
    replace_claude(home.path(), "#!/bin/sh\necho precious > work.txt\necho hello\nexec cat\n");
    let mut harald = Harald::start_in(home.path(), &proj);
    harald.new_session_in_worktree();
    harald.wait_for("hello");
    harald.send("\x07");
    harald.wait_for("SIDEBAR");
    // Without a commit there can be no worktree.
    sh(&proj, "echo 'ref: refs/heads/none' > .git/HEAD");
    harald.send("nfix the queue\r");
    harald.wait_for("Not started");
    // Longer than it takes to kill a session.
    std::thread::sleep(Duration::from_millis(500));
    harald.wait_for("Sessions (1)");
    assert_eq!(sh(home.path(), "find . -name work.txt").lines().count(), 1);
}

#[test]
fn an_ended_session_stops_asking_for_attention() {
    let home = home();
    let mut harald = Harald::start(home.path());
    harald.new_session();
    harald.wait_for("args:");
    let id = session_ids(home.path()).remove(0);
    let event = r#""hook_event_name":"PermissionRequest","tool_name":"Edit""#;
    send_event(home.path(), &id, event);
    harald.wait_for("1 need attention");
    harald.send("quit\r");
    harald.wait_for("stopped");
    harald.wait_for("all clear");

    // A late event does not bring it back.
    send_event(home.path(), &id, event);
    std::thread::sleep(Duration::from_millis(300));
    harald.send("\x07");
    harald.wait_for("SIDEBAR");
    harald.wait_for("all clear");
}

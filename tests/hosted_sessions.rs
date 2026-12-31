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
        // Neither the usual one nor the one Herald uses for its own files.
        cmd.umask(Some(0o027));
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
        self.wait(name, |text| text.lines().any(|l| l.contains(&heading) && l.contains("+ n")));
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
    let mut herald = Herald::start(home.path());
    herald.new_session();
    herald.wait_for("args: --settings");
    herald.send("first\r");
    herald.wait_for("heard: first");
    // Once the first has been open for a moment. Holding the key starts only one.
    std::thread::sleep(Duration::from_millis(1100));
    for _ in 0..6 {
        herald.send("\x1c");
        std::thread::sleep(Duration::from_millis(33));
    }
    herald.wait("an empty second session", |text| {
        text.contains("args: --settings") && !text.contains("heard: first")
    });
    herald.wait_for("TERMINAL");
    herald.send("second\r");
    herald.wait_for("heard: second");
    herald.wait_for("Sessions (2)");
}

#[test]
fn session_survives_a_herald_crash() {
    let home = home();
    let mut herald = Herald::start(home.path());
    herald.new_session();
    herald.wait_for("args: --settings");
    // 70% of 120 columns, less the border; 30 rows, less border and status bar.
    herald.wait_for("size: 27 82");
    herald.send("hello\r");
    herald.wait_for("heard: hello");

    // Drop kills Herald with SIGKILL.
    drop(herald);

    let mut herald = Herald::start(home.path());
    herald.wait_for("heard: hello");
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
    herald.new_session();
    herald.wait_for("args: --settings");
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
    herald.wait_for("args: --settings");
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
    replace_claude(home.path(), "#!/bin/sh\nprintf '\\033[?2004hhello\\n'\nexec cat -v\n");
    std::fs::create_dir(home.path().join("proj")).unwrap();
    sh(&home.path().join("proj"), "git init -q .; echo hello > new.txt");
    let mut herald = Herald::start_in(home.path(), &home.path().join("proj"));
    herald.new_session();
    herald.wait_for("hello");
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
    herald.wait("q quit", |text| !text.contains("insert comments"));
    herald.wait_for("Please address these review comments");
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

    let mut herald = Herald::start_in(home.path(), &proj);
    herald.new_session_in_worktree();
    herald.wait_for("hello");
    let id = session_ids(home.path()).remove(0);
    send_event(home.path(), &id, r#""hook_event_name":"UserPromptSubmit","prompt":"add a file""#);
    herald.wait_for("add-file");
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
    assert!(args.contains("--repo example.com/a/b --head herald/session-"), "{args}");
    assert!(args.contains("--title add a file now --body - add a file now --base main"), "{args}");
    herald.send("\r");
    herald.wait_for("No changes");
    let branches = sh(&remote, "git log --format=%s --name-only -1 --branches='herald/*'");
    assert!(branches.contains("add a file now") && branches.contains("made.txt"), "{branches}");
}

/// A program that names itself in a file and never ends by itself.
const NAMED_CLAUDE: &str = "#!/bin/sh\necho $$ > \"$HOME/pid\"\necho hello\nwhile :; do sleep 1; done\n";

#[test]
fn files_the_program_creates_have_normal_permissions() {
    let home = home();
    replace_claude(home.path(), "#!/bin/sh\ntouch made\necho \"umask: $(umask)\"\nexec cat\n");
    let mut herald = Herald::start(home.path());
    herald.new_session();
    herald.wait_for("umask: 0027");
}

/// Ids of the sessions that Herald listens to.
fn session_ids(home: &Path) -> Vec<String> {
    let sockets = sh(home, "ls r/herald/*.sock");
    let id = |s: &str| Path::new(s).file_stem().unwrap().to_str().unwrap().to_string();
    sockets.lines().map(id).collect()
}

/// Send an event the way Claude Code's hooks do.
fn send_event(home: &Path, id: &str, fields: &str) {
    let socket = home.join(format!("r/herald/{id}.sock"));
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
    let mut herald = Herald::start_in(home.path(), &home.path().join("one"));
    herald.wait_for_project("one");
    herald.send("Nmissing\r");
    herald.wait_for("Not a directory: \"missing\"");
    // Ctrl+U clears the field. Tab completes the path.
    herald.send("\x15~/tw\t");
    herald.wait_for("~/two/");
    herald.send("\r");
    herald.wait_for("cwd: two.");
    herald.wait_for_project("two");
    drop(herald);

    // It is offered first the next time, unless Herald starts in a repository.
    let herald = Herald::start(home.path());
    herald.wait_for_project("two");
    drop(herald);
    sh(home.path(), "git init -q one");
    Herald::start_in(home.path(), &home.path().join("one")).wait_for_project("one");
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
    let mut herald = Herald::start(home.path());
    herald.new_session();
    herald.wait_for("hello");
    herald.wait_for_status("new-session", "ready");
    // A second one in the same folder, which must not be mistaken for it.
    herald.send("\x07");
    herald.new_session();
    herald.wait_for_status("new-session-2", "ready");
    herald.send("please add a button\r");
    herald.wait_for_status("add-button", "running");
    herald.wait_for_status("new-session", "ready");
    herald.send("something else\r");
    herald.click("○ new-session ");
    herald.send("fix the login bug\r");
    herald.wait_for_status("fix-login-bug", "running");
    drop(herald);

    let herald = Herald::start(home.path());
    herald.wait_for("fix-login-bug");
    herald.wait_for("add-button");
}

#[test]
fn sessions_can_be_started_and_opened_with_the_mouse() {
    let home = home();
    sh(
        home.path(),
        "git init -q . && git -c user.name=a -c user.email=a@b commit -q --allow-empty -m x",
    );
    let mut herald = Herald::start(home.path());
    herald.click("+ n");
    herald.wait_for("TERMINAL");
    herald.wait_for("args:");
    herald.click("+ Other project…");
    herald.wait_for("NEW SESSION");
    herald.click("New worktree");
    herald.wait_for("● New worktree");
    herald.click("Taken from");
    herald.send("mine");
    herald.click("Start (");
    herald.wait_for("▌○ mine");
    // The choice of a worktree is remembered.
    herald.wait_for("+ worktree n");
    assert_eq!(sh(home.path(), "git worktree list").lines().count(), 2);

    herald.click("○ new-session ");
    herald.wait_for("▌○ new-session");
    herald.wait_for("TERMINAL");
    herald.click("C-g sidebar");
    herald.wait_for("SIDEBAR");
    herald.click("v changes");
    herald.wait_for("CHANGES");
    herald.click("○ mine ");
    herald.wait_for("TERMINAL");
    herald.click("+ Other project…");
    herald.wait_for("NEW SESSION");
    herald.click("Cancel (");
    herald.wait_for("TERMINAL");
}

#[test]
fn clicks_reach_programs_that_use_the_mouse() {
    let home = home();
    replace_claude(
        home.path(),
        "#!/bin/sh\nstty -icanon -echo\nprintf '\\033[?1000h\\033[?1006hhello\\n'\nexec cat -v\n",
    );
    let mut herald = Herald::start(home.path());
    herald.new_session();
    herald.click("hello");
    herald.wait_for("^[[<0;1;1M^[[<0;1;1m");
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
    herald.new_session_in_worktree();
    herald.wait_for("hello");
    let worktrees = || sh(home.path(), "git worktree list").lines().count();
    assert_eq!(worktrees(), 2);

    let program = std::fs::read_to_string(home.path().join("pid")).unwrap();
    let program = program.trim();
    let host = sh(home.path(), &format!("ps -o ppid= -p {program}"));
    sh(home.path(), &format!("kill -STOP {host}"));
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.send("x");
    herald.wait_for("y: kill and delete worktree");
    herald.send("y");
    herald.wait_for("Not killed");
    herald.wait_for("new-session");
    assert_eq!(worktrees(), 2);

    // Once the host responds again, it can be killed as usual.
    sh(home.path(), &format!("kill -CONT {host}"));
    herald.wait_for("stopped");
    herald.send("x");
    // It may just have ended by itself, because of the first attempt. Then its
    // worktree is kept, and there is nothing to ask.
    let question = "y: kill and delete worktree";
    herald.wait("the end", |text| text.contains(question) || text.contains("Press 'n'"));
    if herald.text().contains(question) {
        herald.send("y");
    }
    herald.wait_for("Press 'n'");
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
    let mut herald = Herald::start(home.path());
    herald.new_session_in_worktree();
    herald.wait_for("hello");
    let worktrees = || sh(home.path(), "git worktree list").lines().count();
    herald.send("\x07");
    herald.wait_for("SIDEBAR");

    herald.send("x");
    herald.wait_for("y: kill and delete worktree");
    herald.send("n");
    herald.wait_for("q quit");
    herald.wait_for("Sessions (1)");
    assert_eq!(worktrees(), 2);

    herald.send("x");
    herald.wait_for("y: kill and delete worktree");
    herald.send("y");
    herald.wait_for("Press 'n'");
    assert_eq!(worktrees(), 1);
    assert_eq!(sh(home.path(), "git branch --list 'herald/*'"), "");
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
    let mut herald = Herald::start_in(home.path(), &proj);
    herald.new_session_in_worktree();
    herald.wait_for("hello");
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    // Without a commit there can be no worktree.
    sh(&proj, "echo 'ref: refs/heads/none' > .git/HEAD");
    herald.send("nfix the queue\r");
    herald.wait_for("Not started");
    // Longer than it takes to kill a session.
    std::thread::sleep(Duration::from_millis(500));
    herald.wait_for("Sessions (1)");
    assert_eq!(sh(home.path(), "find . -name work.txt").lines().count(), 1);
}

#[test]
fn an_ended_session_stops_asking_for_attention() {
    let home = home();
    let mut herald = Herald::start(home.path());
    herald.new_session();
    herald.wait_for("args:");
    let id = session_ids(home.path()).remove(0);
    let event = r#""hook_event_name":"PermissionRequest","tool_name":"Edit""#;
    send_event(home.path(), &id, event);
    herald.wait_for("1 need attention");
    herald.send("quit\r");
    herald.wait_for("stopped");
    herald.wait_for("all clear");

    // A late event does not bring it back.
    send_event(home.path(), &id, event);
    std::thread::sleep(Duration::from_millis(300));
    herald.send("\x07");
    herald.wait_for("SIDEBAR");
    herald.wait_for("all clear");
}

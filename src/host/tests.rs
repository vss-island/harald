use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

use super::client::{HostClient, LinkState};
use super::protocol::{Event, Request, VERSION};
use super::server;
use super::spec::{list, HostPaths, HostSpec};
use crate::tui::test_helpers::buffer_to_string;

fn spec(dir: &Path, program: &str, args: &[&str]) -> (HostSpec, HostPaths) {
    let id = uuid::Uuid::new_v4().to_string();
    let paths = HostPaths::new(dir, &id);
    let spec = HostSpec {
        session_id: id,
        nickname: "test".into(),
        prompt: String::new(),
        provider_id: "claude-code".into(),
        working_dir: dir.into(),
        worktree_path: None,
        program: program.into(),
        args: args.iter().map(|s| s.to_string()).collect(),
        cwd: dir.into(),
        cols: 40,
        rows: 10,
        created_at: 1,
        unnamed: false,
        last_said: None,
        set_aside: None,
    };
    spec.save(&paths.spec).unwrap();
    (spec, paths)
}

/// Run a host on threads of this process, for `sh -c <script>`.
fn host(dir: &Path, script: &str) -> HostPaths {
    let (spec, paths) = spec(dir, "sh", &["-c", script]);
    let served = paths.clone();
    std::thread::spawn(move || server::serve(&spec, &served).unwrap());
    wait_until("the socket", || UnixStream::connect(&paths.socket).is_ok());
    paths
}

fn connect(paths: &HostPaths, size: (u16, u16)) -> HostClient {
    HostClient::connect(paths, size, Arc::new(|| {})).unwrap()
}

fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn text(client: &HostClient) -> String {
    let mut screen = client.screen();
    let (cols, rows) = screen.size();
    let area = Rect::new(0, 0, cols, rows);
    let mut buf = Buffer::empty(area);
    screen.render(area, &mut buf);
    buffer_to_string(&buf)
}

fn wait_for_text(client: &HostClient, wanted: &str) {
    wait_until(wanted, || text(client).contains(wanted));
}

#[tokio::test]
async fn session_outlives_its_client() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(dir.path(), "echo ready; read a; echo got $a; read b; echo then $b; cat");

    let first = connect(&paths, (40, 10));
    wait_for_text(&first, "ready");
    first.send_input(b"one\r".to_vec());
    wait_for_text(&first, "got one");
    drop(first);

    let second = connect(&paths, (40, 10));
    wait_for_text(&second, "got one");
    second.send_input(b"two\r".to_vec());
    wait_for_text(&second, "then two");
    assert_eq!(second.state(), LinkState::Running);

    second.kill().await.unwrap();
    assert!(!paths.spec.exists());
    assert!(!paths.socket.exists());
}

#[tokio::test]
async fn control_c_interrupts_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(dir.path(), "trap 'echo interrupted; exit 7' INT; echo ready; while :; do sleep 0.05; done");
    let client = connect(&paths, (40, 10));
    wait_for_text(&client, "ready");
    client.send_input(vec![3]);
    wait_until("exit", || client.state() == LinkState::Exited(7));
    // The last screen stays readable, also for a client that connects later.
    assert!(text(&client).contains("interrupted"));
    let late = connect(&paths, (40, 10));
    wait_until("exit", || late.state() == LinkState::Exited(7));
    assert!(text(&late).contains("interrupted"));
    late.kill().await.unwrap();
}

#[tokio::test]
async fn resize_reaches_the_program_and_other_clients() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(dir.path(), "trap 'stty size' WINCH; echo ready; while :; do sleep 0.05; done");
    let a = connect(&paths, (40, 10));
    wait_for_text(&a, "ready");
    let b = connect(&paths, (40, 10));
    b.resize(70, 20);
    wait_for_text(&a, "20 70");
    assert_eq!(a.screen().size(), (70, 20));
    b.kill().await.unwrap();
}

#[tokio::test]
async fn program_query_is_answered_once_without_a_client() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(
        dir.path(),
        "stty raw -echo; printf 'ab\\033[6n'; head -c 6 | od -An -c; echo done; cat",
    );
    std::thread::sleep(Duration::from_millis(200));
    let client = connect(&paths, (40, 10));
    wait_for_text(&client, "done");
    assert!(text(&client).contains("[   1   ;   3   R"), "{}", text(&client));
    client.kill().await.unwrap();
}

#[tokio::test]
async fn slow_client_does_not_stall_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(
        dir.path(),
        "read go; i=0; while [ $i -lt 400 ]; do head -c 30000 /dev/zero | tr '\\0' x; i=$((i+1)); done; echo; echo finished; cat",
    );
    // Says hello, then never reads.
    let mut stuck = UnixStream::connect(&paths.socket).unwrap();
    Request::Hello { version: VERSION, cols: 40, rows: 10 }.write(&mut stuck).unwrap();
    assert!(matches!(Event::read(&mut stuck).unwrap(), Event::Hello { .. }));

    let client = connect(&paths, (40, 10));
    client.send_input(b"\r".to_vec());
    wait_for_text(&client, "finished");
    assert_eq!(client.state(), LinkState::Running);
    client.kill().await.unwrap();
}

#[tokio::test]
async fn kill_forces_a_program_that_ignores_signals() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(dir.path(), "trap '' HUP TERM INT; echo pid $$.; while :; do sleep 0.05; done");
    let client = connect(&paths, (40, 10));
    wait_for_text(&client, "pid ");
    wait_until("pid", || text(&client).contains('.'));
    let pid: i32 = text(&client)
        .split("pid ")
        .nth(1)
        .and_then(|s| s.split('.').next())
        .unwrap()
        .parse()
        .unwrap();
    client.kill().await.unwrap();
    assert!(!paths.socket.exists());
    // SAFETY: signal 0 only checks whether the process exists.
    wait_until("the process to go", || unsafe { libc::kill(pid, 0) } != 0);
}

#[tokio::test]
async fn kill_stops_what_an_ended_program_left_running() {
    let dir = tempfile::tempdir().unwrap();
    // Ignores the polite signals, like something started with nohup.
    let script = "trap '' HUP TERM; sleep 60 & echo pid $!.; exit 3";
    let client = connect(&host(dir.path(), script), (40, 10));
    wait_until("exit", || client.state() == LinkState::Exited(3));
    let shown = text(&client);
    let pid: i32 = shown.split("pid ").nth(1).unwrap().split('.').next().unwrap().parse().unwrap();
    // SAFETY: signal 0 only checks whether the process exists.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive());
    assert!(client.kill().await.unwrap());
    wait_until("the process to go", || !alive());
}

#[tokio::test]
async fn kill_lets_what_the_program_started_clean_up() {
    let dir = tempfile::tempdir().unwrap();
    let script = "(trap 'sleep 1; touch cleaned; exit' TERM; trap '' HUP; echo ready
                   while :; do sleep 0.05; done) & exec cat";
    let client = connect(&host(dir.path(), script), (40, 10));
    wait_for_text(&client, "ready");
    client.kill().await.unwrap();
    assert!(dir.path().join("cleaned").exists());
}

#[tokio::test]
async fn kill_tells_when_the_host_was_already_gone() {
    let dir = tempfile::tempdir().unwrap();
    let paths = host(dir.path(), "cat");
    let client = connect(&paths, (40, 10));
    std::fs::remove_file(&paths.socket).unwrap();
    assert!(!client.kill().await.unwrap());
}

#[tokio::test]
async fn missing_program_is_reported_on_the_screen() {
    let dir = tempfile::tempdir().unwrap();
    let (spec, paths) = spec(dir.path(), "/nonexistent/claude", &[]);
    let served = paths.clone();
    std::thread::spawn(move || server::serve(&spec, &served).unwrap());
    wait_until("the socket", || UnixStream::connect(&paths.socket).is_ok());
    let client = connect(&paths, (40, 10));
    wait_until("exit", || client.state() == LinkState::Exited(127));
    assert!(text(&client).contains("Could not start"));
    client.kill().await.unwrap();
}

#[test]
fn stale_socket_cannot_be_connected_to() {
    let dir = tempfile::tempdir().unwrap();
    let (_, paths) = spec(dir.path(), "sh", &[]);
    drop(std::os::unix::net::UnixListener::bind(&paths.socket).unwrap());
    assert!(HostClient::connect(&paths, (40, 10), Arc::new(|| {})).is_err());
}

#[test]
fn list_is_ordered_and_skips_unreadable_files() {
    let dir = tempfile::tempdir().unwrap();
    for (name, created_at) in [("b", 2), ("a", 3), ("c", 1)] {
        let (mut s, paths) = spec(dir.path(), "sh", &[]);
        paths.remove();
        s.nickname = name.into();
        s.created_at = created_at;
        s.save(&paths.spec).unwrap();
    }
    std::fs::write(dir.path().join("broken.json"), "{").unwrap();
    let names: Vec<_> = list(dir.path()).into_iter().map(|(_, s)| s.nickname).collect();
    assert_eq!(names, ["c", "b", "a"]);
}

#[test]
fn socket_path_fits_the_macos_limit() {
    let home = Path::new("/Users/a-fairly-long-user-name/.harald/run");
    let paths = HostPaths::new(home, &uuid::Uuid::new_v4().to_string());
    assert!(paths.socket.as_os_str().len() < 104);
}

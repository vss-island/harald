"""Walk through Harald's main features with the real Claude Code.

Each scenario gets a Harald of its own, so they run at the same time. Add one by
writing a function below that takes a Drive, and listing it in SCENARIOS.
"""

import os
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from drive import Drive, Failure, until

# Claude Code's input line is ready when this shows.
READY = "manual mode on"


def new_session(d, message=None):
    d.key("n")
    d.wait("TERMINAL")
    d.wait(READY)
    if message:
        say(d, message)
        d.wait(f"You said: {message}")


def wait_status(d, name, status):
    """Wait until a session in the list has this status."""
    until(lambda: any(f" {name} " in line and line.rstrip().endswith(f" {status} │")
                      for line in d.screen().splitlines()), f"{name} to be {status}", screen=d.screen)


def say(d, message):
    d.type(message)
    d.wait(message)
    d.key("Enter")


def approve(d, question):
    d.wait(question)
    # Claude Code ignores keys that arrive just as a question shows.
    def answered():
        if question not in d.screen():
            return True
        time.sleep(0.5)
        d.key("Enter")
        return False
    until(answered, "the approval to be accepted", screen=d.screen)


def sidebar(d):
    d.key("C-g")
    d.wait("SIDEBAR")


def conversation(d):
    """A session starts, answers, and is named after its first message"""
    new_session(d, "please add a cart")
    wait_status(d, "add-cart", "done")


def march(d):
    """Harald marches on the empty screen, and stops when a session opens"""
    d.wait("Press Ctrl+T to create a new session")
    standing = d.screen()
    until(lambda: d.screen() != standing, "Harald to set off", screen=d.screen)
    time.sleep(1.5)
    d.picture("march")
    marching = d.screen()
    until(lambda: d.screen() != marching, "Harald to walk on", screen=d.screen)
    new_session(d)


def permission(d):
    """A permission prompt shows as needing input, and can be approved"""
    # The status is cut off after a longer name.
    new_session(d, "cart")
    say(d, "write: cart.txt two apples")
    d.wait("Do you want to create cart.txt?")
    d.wait("needs input")
    d.picture("permission")
    approve(d, "Do you want to create cart.txt?")
    d.wait("Tool finished")
    d.wait(" done │")
    file = Path(d.state()["folder"]) / "cart.txt"
    if file.read_text() != "two apples\n":
        raise Failure(f"cart.txt holds {file.read_text()!r}")


def background(d):
    """A session in the background asks for attention, and a click opens it"""
    new_session(d, "first job")
    say(d, "slow: 4")
    wait_status(d, "first-job", "running")
    sidebar(d)
    new_session(d, "second task")
    wait_status(d, "first-job", "done")
    d.wait("2 need attention")
    d.picture("two-sessions")
    d.click("first-job")
    d.wait("You said: slow: 4")


def attention(d):
    """A prompt that was left stays on the attention list, and does not pull back"""
    new_session(d)
    say(d, "run: touch made")
    d.wait("Do you want to proceed?")
    # Claude Code shows a prompt before it tells Harald. One that Harald hears of
    # after the user has left is news, and Harald rightly opens it.
    d.wait("1 need attention")
    sidebar(d)
    # Longer than Harald takes to look for events that it has missed, and than it
    # waits before it opens a session for somebody who does nothing.
    end = time.monotonic() + 7
    while time.monotonic() < end:
        screen = d.screen()
        if "1 need attention" not in screen:
            raise Failure(f"the prompt left the attention list:\n{screen}")
        if "SIDEBAR" not in screen:
            raise Failure(f"Harald went back to a session that was just left:\n{screen}")
        time.sleep(0.1)
    d.key("Enter")
    d.wait("TERMINAL")
    approve(d, "Do you want to proceed?")
    d.wait("Tool finished")
    # The next one counts too, however soon it comes.
    say(d, "run: touch again")
    d.wait("Do you want to proceed?")
    d.wait("1 need attention")


def crash(d):
    """Sessions work on while Harald is gone, and killing one removes it"""
    new_session(d, "remember")
    say(d, "slow: 1")
    d.wait(" running │")
    d.crash()
    # Claude Code finishes, finds nobody to tell, and leaves a note.
    until(lambda: any('"Stop"' in note.read_text() for note in d.root.glob("**/*.buffer")),
          "Claude Code to finish without Harald")
    d.launch()
    d.wait("You said: slow: 1")
    d.wait(" done │")
    d.key("Enter")
    d.wait("TERMINAL")
    say(d, "still there")
    d.wait("You said: still there")
    sidebar(d)
    d.key("x")
    d.wait("y: kill")
    d.key("y")
    d.wait("Sessions (0)")


def leftovers(d):
    """Harald points to sessions that an older version left in tmux"""
    d.crash()
    env = {"PATH": os.environ["PATH"], "TMUX_TMPDIR": str(d.root / "t")}

    def tmux(*args):
        subprocess.run(["tmux", *args], env=env, check=True)

    tmux("-f", "/dev/null", "new-session", "-d", "-s", "herald", "-n", "fix-login", "sleep 600")
    tmux("set", "-p", "@herald_session_id", "1234")
    tmux("set", "-p", "@herald_working_dir", "/code/shop")
    d.launch("Press Enter")
    d.wait("fix-login  /code/shop")
    d.wait("tmux attach -t herald")
    d.picture("leftovers")
    d.key("Enter")
    d.wait("Sessions (0)")
    # Once it has ended, there is nothing to say.
    tmux("kill-session", "-t", "herald")
    d.crash()
    d.launch()


def tabs(d):
    """Sessions open, switch and close with browser keys"""
    new_session(d, "talk one")
    # Harald ignores a repeat of the key for a second.
    time.sleep(1.2)
    d.key("C-t")
    d.wait("Sessions (2)")
    d.wait(READY)
    say(d, "talk two")
    d.wait("You said: talk two")
    for key, shown in (("M-}", "one"), ("M-{", "two"), ("M-1", "one"), ("M-9", "two")):
        d.key(key)
        d.wait(f"You said: talk {shown}")
    sidebar(d)
    d.key("C-w")
    d.wait("y: kill")
    d.key("y")
    d.wait("Sessions (1)")


def aside(d):
    """A session set aside leaves the list, and a new message brings it back"""
    new_session(d, "old work")
    wait_status(d, "old-work", "done")
    sidebar(d)
    new_session(d, "new work")
    wait_status(d, "new-work", "done")
    sidebar(d)
    d.key("1")
    d.wait("You said: old work")
    sidebar(d)
    d.key("s")
    d.wait("Sessions (1)")
    d.wait("Set aside (1)")
    d.wait("You said: new work")
    d.key("S")
    d.wait("old-work")
    d.picture("aside")
    d.restart()
    d.wait("Set aside (1)")
    d.wait("Sessions (1)")
    d.click("Set aside")
    d.click("old-work")
    d.wait("You said: old work")
    say(d, "one more thing")
    d.wait("Sessions (2)")
    d.wait("Set aside", gone=True)
    wait_status(d, "old-work", "done")


def reply(d):
    """A message goes to another session from the one that is open"""
    new_session(d, "first job")
    sidebar(d)
    new_session(d, "second task")
    wait_status(d, "second-task", "done")
    d.type("half a tho")
    d.wait("half a tho")
    d.key("M-r")
    d.wait("Reply to first-job")
    # Long enough for Claude Code to take it for something pasted.
    message = "look at the cart again " * 40 + "please"
    d.type(message)
    d.wait("again please")
    d.picture("reply")
    d.key("Enter")
    # Back in the same session, with what was being written.
    d.wait("TERMINAL")
    d.type("ught")
    d.wait("half a thought")
    # The answer is below its name in the list.
    d.wait("You said: look at the cart")
    # A question can't be answered by accident.
    sidebar(d)
    d.key("k", "r")
    d.wait("Reply to first-job")
    d.type("run: touch made")
    d.key("Enter")
    d.wait("SIDEBAR")
    d.wait("Bash: touch made")
    d.key("r")
    d.wait("Tab open to answer")
    d.picture("reply-question")
    d.type("1")
    d.key("Enter")
    d.wait("It waits for a choice")
    d.key("Tab")
    approve(d, "Do you want to proceed?")
    d.wait("Tool finished")
    # Not into a prompt that has something in it.
    d.key("M-r")
    d.wait("Reply to second-task")
    d.type("hello")
    d.key("Enter")
    d.wait("was not sent")
    d.key("Escape")
    # What was said is still there after a restart.
    d.crash()
    d.launch()
    d.wait("Tool finished")
    d.wait("You said: second task")


def aside_returns(d):
    """A session set aside is not forgotten when it waits or runs into an error"""
    new_session(d, "first")
    say(d, "run: touch made")
    d.wait("Do you want to proceed?")
    d.wait("needs input")
    sidebar(d)
    # Claude Code reminds of a prompt once, after 6 seconds. That would bring
    # the session back after the restart.
    time.sleep(7)
    # It still waits when its prompt has been dismissed.
    d.key("d")
    d.wait("needs input", gone=True)
    d.key("s")
    d.wait("Set aside (1)")
    # Harald does not know after a restart that it waits, so it must be listed.
    d.restart()
    d.wait("Sessions (1)")
    d.wait("Set aside", gone=True)

    new_session(d, "second")
    say(d, "fail: 3")
    wait_status(d, "second", "running")
    sidebar(d)
    d.key("s")
    d.wait("Set aside (1)")
    d.wait("Sessions (2)")
    wait_status(d, "second", "error")


def changes(d):
    """The changes view shows new work, and comments on it reach Claude"""
    folder = Path(d.state()["folder"])
    new_session(d, "look around")
    (folder / "made.txt").write_text("hello\n")
    sidebar(d)
    d.key("v")
    d.wait("made.txt")
    d.wait("+hello")
    d.key("c")
    d.wait("Comment:")
    d.type("say goodbye")
    d.wait("say goodbye")
    d.key("Enter")
    d.wait("1 comment")
    d.picture("changes")
    d.key("s")
    d.wait("TERMINAL")
    d.key("C-s")
    d.wait("Pasted text")
    d.key("Enter")
    d.wait("You said: <pasted_content")
    d.wait("say goodbye")


def publish(d):
    """Work in a worktree is committed and pushed to a remote"""
    folder = Path(d.state()["folder"])
    remote = d.root / "remote.git"
    git(d, "init", "-q", "--bare", str(remote))
    git(d, "remote", "add", "origin", str(remote))
    git(d, "push", "-q", "origin", "main")
    d.key("N")
    d.wait("New worktree")
    d.key("Tab", "Space")
    d.wait("● New worktree")
    d.key("Enter")
    d.wait("TERMINAL")
    # The worktree is a new folder, so Claude Code asks whether to trust it.
    until(lambda: READY in d.screen() or "trust" in d.screen(), "Claude Code", screen=d.screen)
    if READY not in d.screen():
        approve(d, "trust")
        d.wait(READY)
    say(d, "write: cart.txt two apples")
    approve(d, "Do you want to create cart.txt?")
    d.wait("Tool finished")
    if (folder / "cart.txt").exists():
        raise Failure("the file landed in the project instead of the worktree")
    sidebar(d)
    d.key("v")
    d.wait("cart.txt")
    d.key("P")
    d.wait("Publish Changes")
    d.key("Down")
    d.wait("▌ Commit and push")
    d.key("Enter")
    d.wait("A cart.txt")
    d.picture("publish")
    d.key("Enter")
    until(lambda: "cart.txt" in git(d, "--git-dir", str(remote), "log", "--branches=harald/*",
                                    "--name-only", "--format="),
          "the commit to reach the remote", screen=d.screen)


SCENARIOS = [march, conversation, permission, background, attention, crash, leftovers, tabs, aside,
             aside_returns, reply, changes, publish]


def git(d, *args):
    out = subprocess.run(["git", *args], cwd=d.state()["folder"], env=d.git_env(),
                         capture_output=True, text=True)
    if out.returncode:
        raise Failure(f"git {args[0]}: {out.stderr.strip()}")
    return out.stdout


def check(args):
    def run(scenario):
        name = scenario.__name__
        d = Drive(f"{args.name}-{name}")

        def picture(label):
            if args.shots:
                d.shot(Path(args.shots) / f"{label}.png")

        d.picture = picture
        began = time.monotonic()
        problem = None
        try:
            d.start(None, args.size, args.binary)
            scenario(d)
        except (Failure, OSError, subprocess.SubprocessError) as error:
            problem = f"{error}\n{d.log()}"
            try:
                picture(f"failed-{name}")
            except (Failure, OSError, subprocess.SubprocessError):
                pass  # The text of the screen is in the message already.
        finally:
            # Not one with the same name that was already running.
            if d.started:
                d.stop()
        took = time.monotonic() - began
        print(f"{'FAILED' if problem else 'ok':6} {scenario.__doc__} ({took:.1f} s)", flush=True)
        if problem:
            print(problem, flush=True)
        return problem is None

    unknown = set(args.only) - {s.__name__ for s in SCENARIOS}
    if unknown:
        print(f"no such scenario: {', '.join(sorted(unknown))}")
        return 2

    # Three at a time, because each one runs a whole Claude Code or two.
    with ThreadPoolExecutor(3) as pool:
        chosen = [s for s in SCENARIOS if not args.only or s.__name__ in args.only]
        results = list(pool.map(run, chosen))
    print(f"{sum(results)} of {len(results)} scenarios passed")
    return 0 if all(results) else 1

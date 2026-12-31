#!/usr/bin/env python3
"""Run the real Herald and use it from a script: press keys, click, read the screen.

    drive.py start [folder]        start Herald in a folder (default: a new sample project)
    drive.py key C-g n Enter       press keys, by their tmux names
    drive.py type 'fix the bug'    type text
    drive.py click '+ New in'      click the first place that shows a text
    drive.py wait 'You said'       wait until a text shows (--gone: until it no longer does)
    drive.py screen                print the screen
    drive.py shot out.png          save a picture of the screen
    drive.py restart               quit Herald as a crash would, and start it again
    drive.py info                  show the folders in use, for looking inside
    drive.py stop                  end everything and delete the test's files
    drive.py check [--shots DIR]   walk through Herald's main features by itself

Everything happens in a home folder of its own, so your sessions, settings and
Claude account are never touched. Claude Code is the real one, talking to a
stand-in for the API: see fake_api.py for the messages it understands.

Several can run at once with --name. Needs tmux, which only serves as the
terminal that Herald runs in; `start --backend tmux` picks Herald's own backend.
"""

import argparse
import html
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import time
import unicodedata
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent


class Failure(Exception):
    pass


class Drive:
    def __init__(self, name):
        # A short path, because Unix socket paths have a length limit.
        self.root = Path(f"/tmp/hd-{os.getuid()}-{name}")
        self.state_file = self.root / "drive.json"
        self.started = False

    # ── Starting and stopping ───────────────────────────────────────

    def start(self, folder=None, backend="native", size="120x32", binary=None):
        if self.root.exists():
            raise Failure(f"{self.root} is in use: run `stop` first, or pick another --name")
        for tool in ("tmux", "claude", "git"):
            if not shutil.which(tool):
                raise Failure(f"{tool} is not installed")
        binary = Path(binary).resolve() if binary else self.newest_binary()
        self.root.mkdir(mode=0o700)
        self.started = True
        (self.root / "r").mkdir(mode=0o700)
        (self.root / "t").mkdir()
        home = self.root / "home"
        (home / ".claude").mkdir(parents=True)
        (home / "bin").mkdir()
        (home / "bin/claude").symlink_to(Path(shutil.which("claude")).resolve())
        (home / ".gitconfig").write_text(
            "[user]\n\tname = Test\n\temail = test@example.com\n[init]\n\tdefaultBranch = main\n")
        if folder:
            folder = Path(folder).resolve()
        else:
            folder = home / "shop"
            folder.mkdir()
            (folder / "README.md").write_text("# Shop\n")
            subprocess.run("git init -q && git add . && git commit -qm 'First commit'", shell=True,
                           cwd=folder, check=True, env=self.git_env())
        # Skips the first-run questions: theme, permission mode, and trust in the folder.
        (home / ".claude.json").write_text(json.dumps({
            "hasCompletedOnboarding": True, "theme": "dark",
            "hasSeenAutoDefaultNudge": True, "hasSeenAutoDefaultNotice": True,
            "projects": {str(folder.resolve()): {"hasTrustDialogAccepted": True}},
        }))

        # Ask before using tools, so that permission prompts can be tested.
        (home / ".claude/settings.json").write_text('{"permissions": {"defaultMode": "default"}}')

        port_file = self.root / "port"
        with open(self.root / "api.log", "w") as log:
            api = subprocess.Popen([sys.executable, str(HERE / "fake_api.py"), str(port_file)],
                                   stdout=log, stderr=log, start_new_session=True)
        cols, rows = size.split("x")
        self.save({"folder": str(folder), "binary": str(binary),
                   "backend": backend, "cols": cols, "rows": rows})

        def ready():
            if api.poll() is not None:
                raise Failure(f"the stand-in API ended:\n{(self.root / 'api.log').read_text()}")
            return port_file.exists() and port_file.read_text()

        until(ready, "the stand-in API to start")
        self.launch()

    def launch(self):
        state = self.state()
        home = self.root / "home"
        # A clean environment: nothing of the caller's Claude account gets in.
        env = {
            "HOME": str(home), "TERM": "xterm-256color", "LANG": "en_US.UTF-8", "SHELL": "/bin/sh",
            "PATH": f"{home}/bin:{os.environ['PATH']}",
            "XDG_RUNTIME_DIR": str(self.root / "r"), "TMPDIR": str(self.root / "t"),
            "HERALD_STATE_DIR": str(self.root / "s"), "HERALD_BACKEND": state["backend"],
            # Where Herald's own tmux sessions go with the tmux backend.
            "TMUX_TMPDIR": str(self.root / "t"),
            "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{(self.root / 'port').read_text()}",
            "ANTHROPIC_AUTH_TOKEN": "stand-in",
            "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1",
        }
        pairs = [f"{k}={v}" for k, v in env.items()]
        self.tmux("-f", "/dev/null", "new-session", "-d", "-x", state["cols"], "-y", state["rows"],
                  "-c", state["folder"], "env", "-i", *pairs, state["binary"], env={**env})
        self.tmux("set", "-g", "status", "off")
        self.tmux("set", "-g", "remain-on-exit", "on")
        self.wait("Sessions")

    def restart(self):
        self.crash()
        self.launch()

    def crash(self):
        pid = int(self.tmux("display", "-p", "#{pane_pid}"))
        os.kill(pid, signal.SIGKILL)
        self.tmux("kill-server")
        until(lambda: self.tmux("ls", check=False) == "", "the old terminal to close")

    def stop(self):
        if not self.root.exists():
            return
        # Everything is killed at once: Claude Code writes files when it is asked
        # to end, which would bring the folder back after it is deleted.
        # tmux servers are named by their sockets. By TMUX_TMPDIR, tmux could pick
        # the user's own server instead.
        pids = []
        for server in (self.root / "tty", self.root / "t" / f"tmux-{os.getuid()}" / "default"):
            pids += self.output("tmux", "-S", str(server), "display", "-p", "#{pid}")
        # Session hosts outlive Herald on purpose.
        pids += self.output("pgrep", "-f", f"__host {self.root}/s/")
        pids += self.output("pgrep", "-f", f"fake_api.py {self.root}/port")
        for pid in with_descendants({int(p) for p in pids}):
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        for _ in range(20):
            shutil.rmtree(self.root, ignore_errors=True)
            if not self.root.exists():
                return
            time.sleep(0.1)
        raise Failure(f"could not delete {self.root}")

    @staticmethod
    def newest_binary():
        built = [p for p in (REPO / "target").glob("*/herald") if p.is_file()]
        if not built:
            raise Failure("Herald is not built: run `cargo build` first")
        return max(built, key=lambda p: p.stat().st_mtime)

    # ── Using it ────────────────────────────────────────────────────

    def key(self, *keys):
        self.tmux("send-keys", *keys)

    def type(self, text):
        self.tmux("send-keys", "-l", "--", text)

    def click(self, text):
        spot = []

        def found():
            for y, line in enumerate(self.screen().splitlines(), 1):
                before, match, _ = line.partition(text)
                if match:
                    spot[:] = width(before) + 1, y
                    return True
            return False

        until(found, f"{text!r} to show", screen=self.screen)
        x, y = spot
        raw = f"\x1b[<0;{x};{y}M\x1b[<0;{x};{y}m".encode()
        self.tmux("send-keys", "-H", *[f"{b:02x}" for b in raw])

    def wait(self, text, gone=False, timeout=30):
        what = f"{text!r} to {'go' if gone else 'show'}"
        until(lambda: (text in self.screen()) != gone, what, timeout, self.screen)

    def screen(self, colors=False):
        return self.tmux("capture-pane", "-p", *(["-e", "-N"] if colors else []))

    def log(self, lines=15):
        """The end of Herald's log, with the events it received and when."""
        logs = sorted((self.root / "home").glob("**/herald/logs/herald-*.log"))
        return "\n".join(logs[-1].read_text().splitlines()[-lines:]) if logs else ""

    def shot(self, target):
        target = Path(target).resolve()
        target.parent.mkdir(parents=True, exist_ok=True)
        state = self.state()
        page = self.root / "shot.html"
        page.write_text(to_html(self.screen(colors=True)))
        if target.suffix == ".html":
            shutil.copy(page, target)
            return
        size = f"{int(state['cols']) * 9 + 24},{int(state['rows']) * 19 + 24}"
        picture = self.root / "shot.png"
        picture.unlink(missing_ok=True)
        browser = subprocess.run([
            find_browser(), "--headless", "--no-sandbox", "--disable-gpu", "--hide-scrollbars",
            "--force-device-scale-factor=2", f"--user-data-dir={self.root / 'browser'}",
            f"--window-size={size}", f"--screenshot={picture}", page.as_uri(),
        ], capture_output=True, timeout=60)
        if browser.returncode or not picture.exists():
            raise Failure("the browser saved no picture; try a name ending in .html")
        shutil.copy(picture, target)

    # ── Plumbing ────────────────────────────────────────────────────

    def git_env(self):
        """An environment in which git can't find any repository of the user's."""
        return {"HOME": str(self.root / "home"), "PATH": os.environ["PATH"]}

    @staticmethod
    def output(*command):
        """The words that a command prints, or none if it fails."""
        out = subprocess.run(command, capture_output=True, text=True)
        return out.stdout.split() if out.returncode == 0 else []

    def tmux(self, *args, check=True, env=None):
        if not self.root.exists():
            raise Failure("Herald is not running: run `start` first")
        env = dict(env or os.environ)
        env.pop("TMUX", None)
        out = subprocess.run(["tmux", "-u", "-S", str(self.root / "tty"), *args],
                             capture_output=True, text=True, env=env)
        if check and out.returncode:
            raise Failure(f"tmux {args[0]}: {out.stderr.strip()}")
        return out.stdout.rstrip("\n")

    def state(self):
        return json.loads(self.state_file.read_text())

    def save(self, state):
        self.state_file.write_text(json.dumps(state))


def until(ready, what, timeout=30, screen=None):
    deadline = time.monotonic() + timeout
    while not ready():
        if time.monotonic() > deadline:
            shown = f"\n{screen()}" if screen else ""
            raise Failure(f"waited {timeout:g} s for {what}{shown}")
        time.sleep(0.05)


def width(text):
    """How many columns of the terminal a text takes up."""
    return sum(0 if unicodedata.combining(c) else 2 if unicodedata.east_asian_width(c) in "WF" else 1
               for c in text)


def with_descendants(pids):
    """These processes and all that they started."""
    table = subprocess.run(["ps", "-axo", "pid=,ppid="], capture_output=True, text=True).stdout
    parents = [tuple(map(int, line.split())) for line in table.splitlines()]
    found = set(pids)
    while more := {pid for pid, parent in parents if parent in found} - found:
        found |= more
    return found


def find_browser():
    names = ["google-chrome", "chromium", "chromium-browser", "chrome"]
    paths = ["/opt/pw-browsers/chromium",
             "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"]
    found = next(filter(None, map(shutil.which, names + paths)), None)
    if not found:
        raise Failure("pictures need Chrome or Chromium; a name ending in .html works without")
    return found


PALETTE = ["#1d1f21", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#c8ccd4",
           "#6b7280", "#ff7b86", "#b5e08c", "#ffd68a", "#7cc4ff", "#dd90f0", "#6fd6e2", "#ffffff"]


def color(index):
    if index < 16:
        return PALETTE[index]
    if index < 232:
        index -= 16
        steps = [0, 95, 135, 175, 215, 255]
        return "#%02x%02x%02x" % (steps[index // 36], steps[index // 6 % 6], steps[index % 6])
    return "#" + "%02x" % (8 + (index - 232) * 10) * 3


def to_html(text):
    """Turn text with terminal colours into a page."""
    out, style = [], {}
    for part in re.split(r"(\x1b\[[\d;:]*m)", text):
        if not part.startswith("\x1b["):
            if part:
                out.append(f'<span style="{css(style)}">{html.escape(part)}</span>')
            continue
        codes = [int(c or 0) for c in re.split("[;:]", part[2:-1])]
        while codes:
            code = codes.pop(0)
            if code == 0:
                style = {}
            elif code in (1, 2, 3, 4, 7, 9):
                style[code] = True
            elif code == 22:
                style.pop(1, None), style.pop(2, None)
            elif code in (23, 24, 27, 29):
                style.pop(code - 20, None)
            elif code in (38, 48) and codes:
                if codes.pop(0) == 5:
                    style[code] = color(codes.pop(0))
                else:
                    style[code] = "#%02x%02x%02x" % tuple(codes[:3])
                    del codes[:3]
            elif code in (39, 49):
                style.pop(code - 1, None)
            else:
                for base, key, bright in ((30, 38, 0), (40, 48, 0), (90, 38, 8), (100, 48, 8)):
                    if base <= code < base + 8:
                        style[key] = PALETTE[code - base + bright]
    return ("<!DOCTYPE html><meta charset=utf-8><style>body{margin:12px;background:#1d1f21}"
            "pre{margin:0;font:15px/19px 'JetBrains Mono',Menlo,'DejaVu Sans Mono',monospace}"
            "</style><pre>" + "".join(out) + "</pre>")


def css(style):
    fg, bg = style.get(38, "#c8ccd4"), style.get(48)
    if 7 in style:
        fg, bg = bg or "#1d1f21", fg
    rules = [f"color:{fg}"]
    if bg:
        rules.append(f"background:{bg}")
    for code, rule in ((1, "font-weight:bold"), (2, "opacity:.6"), (3, "font-style:italic"),
                       (4, "text-decoration:underline"), (9, "text-decoration:line-through")):
        if code in style:
            rules.append(rule)
    return ";".join(rules)


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--name", default="main", help="which running copy to use")
    commands = parser.add_subparsers(dest="command", required=True, metavar="command")

    def command(name, *arguments):
        sub = commands.add_parser(name)
        for flag, options in arguments:
            sub.add_argument(flag, **options)

    setup = [("--backend", {"default": "native", "choices": ["native", "tmux"]}),
             ("--size", {"default": "120x32"}), ("--binary", {})]
    command("start", ("folder", {"nargs": "?"}), *setup)
    command("key", ("keys", {"nargs": "+"}))
    command("type", ("text", {}))
    command("click", ("text", {}))
    command("wait", ("text", {}), ("--gone", {"action": "store_true"}),
            ("--timeout", {"type": float, "default": 30}))
    command("screen")
    command("shot", ("file", {}))
    command("restart")
    command("info")
    command("stop")
    command("check", ("only", {"nargs": "*", "help": "scenarios to run (default: all)"}), *setup,
            ("--shots", {"help": "folder to save pictures in"}))
    args = parser.parse_args()
    # The name is part of paths, and of patterns that find processes.
    if not re.fullmatch(r"[A-Za-z0-9_-]+", args.name):
        parser.error("--name may only have letters, digits, - and _")
    drive = Drive(args.name)
    try:
        if args.command == "start":
            try:
                drive.start(args.folder, args.backend, args.size, args.binary)
            except Failure:
                if drive.state_file.exists():
                    print("Herald did not start properly. Run `stop` when done looking.",
                          file=sys.stderr)
                raise
            print(drive.screen())
        elif args.command == "key":
            drive.key(*args.keys)
        elif args.command == "type":
            drive.type(args.text)
        elif args.command == "click":
            drive.click(args.text)
        elif args.command == "wait":
            drive.wait(args.text, args.gone, args.timeout)
            print(drive.screen())
        elif args.command == "screen":
            print(drive.screen())
        elif args.command == "shot":
            drive.shot(args.file)
        elif args.command == "restart":
            drive.restart()
        elif args.command == "info":
            print(json.dumps({**drive.state(), "root": str(drive.root)}, indent=2))
        elif args.command == "stop":
            drive.stop()
        elif args.command == "check":
            from check import check
            sys.exit(check(args))
    except Failure as failure:
        sys.exit(f"drive: {failure}")


if __name__ == "__main__":
    main()

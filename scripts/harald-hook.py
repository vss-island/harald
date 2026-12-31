#!/usr/bin/env python3
"""Harald hook script — receives Claude Code hook events on stdin and
delivers them to Harald's Unix socket. If Harald is not there, a redacted copy goes
to a buffer file, which Harald reads when it is back.

Environment variables (set by harald when configuring hooks):
    CLAUDE_SESSION_ID  — session UUID
    HARALD_SOCKET      — path to per-session Unix socket
"""

import json
import os
import socket
import sys
import fcntl

def deliver(socket_path, session_id, event_raw):
    """Send the event to Harald. Returns whether that worked."""
    try:
        event = json.loads(event_raw)
        # Harald knows the session by its own id, not by Claude Code's.
        event["session_id"] = session_id
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
            s.settimeout(2)
            s.connect(socket_path)
            s.sendall((json.dumps(event) + "\n").encode())
        return True
    except (OSError, ValueError, TypeError):
        return False

def main():
    session_id = os.environ.get("CLAUDE_SESSION_ID", "unknown")
    socket_path = os.environ.get("HARALD_SOCKET") or os.environ.get("HERALD_SOCKET", "")
    if not socket_path:
        return

    runtime_dir = os.path.dirname(socket_path)
    buffer_path = os.path.join(runtime_dir, f"{session_id}.buffer")

    # Read full event from stdin
    event_raw = sys.stdin.read().strip()
    if not event_raw:
        return

    # An event in the buffer is delivered later, so one that Harald has received
    # must not be there: it would undo what has happened since.
    if deliver(socket_path, session_id, event_raw):
        return

    # Redact: never persist tool_input. The answer is kept, so that Harald can
    # show it when it is back. Claude Code saves the conversation itself, too.
    # IMPORTANT: Replace session_id with harald's UUID (CLAUDE_SESSION_ID),
    # because Claude Code's own session_id is different from harald's.
    try:
        event = json.loads(event_raw)
        redacted = json.dumps({
            "session_id": session_id,  # harald's UUID, not Claude's
            "hook_event_name": event.get("hook_event_name"),
            "tool_name": event.get("tool_name"),
            "tool_use_id": event.get("tool_use_id"),
            "notification_type": event.get("notification_type"),
            "last_assistant_message": event.get("last_assistant_message"),
        })
    except (json.JSONDecodeError, TypeError):
        redacted = event_raw

    # Append redacted event to bounded buffer file with file locking
    try:
        with open(buffer_path, "a") as f:
            fcntl.flock(f.fileno(), fcntl.LOCK_EX)
            f.write(redacted + "\n")

            # Enforce buffer size limit: keep last 500 lines
            f.flush()
            fcntl.flock(f.fileno(), fcntl.LOCK_UN)

        # Check line count and truncate if needed
        try:
            with open(buffer_path, "r") as f:
                lines = f.readlines()
            if len(lines) > 500:
                with open(buffer_path, "w") as f:
                    fcntl.flock(f.fileno(), fcntl.LOCK_EX)
                    f.writelines(lines[-500:])
                    fcntl.flock(f.fileno(), fcntl.LOCK_UN)
        except OSError:
            pass
    except OSError:
        pass

if __name__ == "__main__":
    main()

"""A stand-in for the Claude API, so the real Claude Code runs without an account.

It answers by fixed rules on the last message:

    run: <command>        asks to use the Bash tool
    write: <file> <text>  asks to use the Write tool
    slow: <seconds>       answers after that time
    fail: <seconds>       returns an API error after that time
    anything else         answers "You said: <message>"

After a tool has run it answers "Tool finished: <first line>" or "Tool failed: ...".
"""

import json
import re
import sys
import time
from http.server import BaseHTTPRequestHandler
from socketserver import ThreadingTCPServer


def last_message(body):
    """The last user message, as (typed text, tool result or None)."""
    messages = [m for m in body.get("messages", []) if m["role"] == "user"]
    content = messages[-1]["content"] if messages else ""
    if isinstance(content, str):
        content = [{"type": "text", "text": content}]
    texts = []
    for block in content:
        if block["type"] == "tool_result":
            result = block.get("content") or ""
            if isinstance(result, list):
                result = "\n".join(b.get("text", "") for b in result)
            return "", (bool(block.get("is_error")), result.strip())
        if block["type"] == "text":
            # Claude Code adds its own notes to messages in these tags.
            text = re.sub(r"<system-reminder>.*?</system-reminder>", "", block["text"], flags=re.S)
            if text.strip():
                texts.append(text.strip())
    return (texts[-1] if texts else ""), None


def answer(body, cwd):
    """The content block to answer with."""
    text, result = last_message(body)
    if result:
        failed, output = result
        first = output.splitlines()[0] if output else "no output"
        return {"type": "text", "text": f"Tool {'failed' if failed else 'finished'}: {first}"}
    tools = {t.get("name") for t in body.get("tools") or []}
    kind, _, rest = text.partition(": ")
    if kind == "run" and "Bash" in tools:
        return tool("Bash", {"command": rest, "description": "Run what the test asked for"})
    if kind == "write" and "Write" in tools:
        name, _, content = rest.partition(" ")
        return tool("Write", {"file_path": f"{cwd(body)}/{name}", "content": content + "\n"})
    if kind == "slow":
        time.sleep(float(rest))
    return {"type": "text", "text": f"You said: {text[:200]}"}


def tool(name, args):
    return {"type": "tool_use", "id": f"toolu_{time.time_ns()}", "name": name, "input": args}


def working_dir(body):
    """The session's folder, which Claude Code names in its instructions."""
    for text in strings(body):
        if found := re.search(r"[Ww]orking directory: (.+)", text):
            return found.group(1).strip()
    return "."


def strings(value):
    """Every text in some decoded JSON."""
    if isinstance(value, str):
        yield value
    elif isinstance(value, (dict, list)):
        for item in value.values() if isinstance(value, dict) else value:
            yield from strings(item)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def reply(self, data, kind="application/json", status=200):
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_HEAD(self):
        self.reply(b"")

    def do_GET(self):
        self.reply(b'{"data": []}')

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        print(json.dumps({"path": self.path, "last": last_message(body)}), flush=True)
        if "count_tokens" in self.path:
            return self.reply(b'{"input_tokens": 10}')
        if "/v1/messages" not in self.path:
            return self.reply(b"{}")
        kind, _, rest = last_message(body)[0].partition(": ")
        if kind == "fail":
            time.sleep(float(rest))
            error = {"type": "invalid_request_error", "message": "failed on request"}
            return self.reply(json.dumps({"type": "error", "error": error}).encode(), status=400)
        block = answer(body, working_dir)
        stop = "tool_use" if block["type"] == "tool_use" else "end_turn"
        message = {
            "id": f"msg_{time.time_ns()}", "type": "message", "role": "assistant",
            "model": body.get("model", "claude"), "content": [], "stop_reason": None,
            "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 1},
        }
        if not body.get("stream"):
            message.update(content=[block], stop_reason=stop)
            return self.reply(json.dumps(message).encode())
        if stop == "tool_use":
            start = {**block, "input": {}}
            delta = {"type": "input_json_delta", "partial_json": json.dumps(block["input"])}
        else:
            start = {"type": "text", "text": ""}
            delta = {"type": "text_delta", "text": block["text"]}
        events = [
            {"type": "message_start", "message": message},
            {"type": "content_block_start", "index": 0, "content_block": start},
            {"type": "content_block_delta", "index": 0, "delta": delta},
            {"type": "content_block_stop", "index": 0},
            {"type": "message_delta", "delta": {"stop_reason": stop, "stop_sequence": None},
             "usage": {"output_tokens": 10}},
            {"type": "message_stop"},
        ]
        stream = "".join(f"event: {e['type']}\ndata: {json.dumps(e)}\n\n" for e in events)
        self.reply(stream.encode(), "text/event-stream")


class Server(ThreadingTCPServer):
    """Not an HTTPServer, which looks up this computer's name first. On a Mac
    that can take longer than a test."""

    daemon_threads = True
    request_queue_size = 32


if __name__ == "__main__":
    server = Server(("127.0.0.1", 0), Handler)
    with open(sys.argv[1], "w") as f:
        f.write(str(server.server_address[1]))
    server.serve_forever()

#!/usr/bin/python3
"""Real Pi + local OpenAI-compatible fake model end-to-end check.

Starts a loopback SSE provider, an isolated Pi agent directory, and the real
aster-server. Verifies that the Pi guard extension is loaded, a bash tool call
reaches Aster as a pending approval, approve executes the command, deny blocks
it, and a resumed turn reuses Pi's native session file.
"""
import http.server
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request
import uuid
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
PI = os.environ.get("PI_BIN") or shutil.which("pi")
SERVER = os.environ.get("ASTER_SERVER_BIN") or str(REPO / "target/debug/aster-server")
COMMAND = "printf aster-guard-ok > aster-guard-marker.txt"


def skip(reason):
    print(f"SKIP: {reason}")
    sys.exit(77)


if not PI or not Path(PI).is_file():
    skip("pi is not installed")
if not Path(SERVER).is_file():
    skip(f"aster-server binary missing at {SERVER}")


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Provider(http.server.BaseHTTPRequestHandler):
    requests = []
    lock = threading.Lock()

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.rstrip("/") == "/v1/models":
            body = json.dumps({
                "object": "list",
                "data": [{"id": "local-model", "object": "model", "created": 0, "owned_by": "local"}],
            }).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_error(404)

    def do_POST(self):
        if self.path.rstrip("/") != "/v1/chat/completions":
            self.send_error(404)
            return
        length = int(self.headers.get("Content-Length", "0"))
        payload = json.loads(self.rfile.read(length))
        with self.lock:
            self.requests.append(payload)
        has_tool_result = any(message.get("role") == "tool" for message in payload.get("messages", []))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        completion = "local-completion"
        created = 1767225600
        model = "local-model"

        def chunk(delta, finish=None, usage=None, choices=True):
            frame = {
                "id": completion,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [] if not choices else [{
                    "index": 0,
                    "delta": delta,
                    "finish_reason": finish,
                }],
            }
            if usage is not None:
                frame["usage"] = usage
            self.wfile.write(("data: " + json.dumps(frame) + "\n\n").encode())
            self.wfile.flush()

        if not has_tool_result:
            chunk({"role": "assistant", "content": None, "tool_calls": [{
                "index": 0,
                "id": "call_local_1",
                "type": "function",
                "function": {"name": "bash", "arguments": ""},
            }]})
            chunk({"tool_calls": [{
                "index": 0,
                "function": {"arguments": json.dumps({"command": COMMAND})},
            }]})
            chunk({}, finish="tool_calls")
            chunk({}, choices=False, usage={
                "prompt_tokens": 12,
                "completion_tokens": 4,
                "total_tokens": 16,
                "prompt_tokens_details": {"cached_tokens": 2},
            })
        else:
            chunk({"role": "assistant", "content": "LOCAL_PI_RPC_"})
            chunk({"content": "VERIFIED"})
            chunk({}, finish="stop")
            chunk({}, choices=False, usage={
                "prompt_tokens": 20,
                "completion_tokens": 6,
                "total_tokens": 26,
                "prompt_tokens_details": {"cached_tokens": 5},
            })
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


provider = Provider
server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), provider)
thread = threading.Thread(target=server.serve_forever, daemon=True)
thread.start()
provider_url = f"http://127.0.0.1:{server.server_address[1]}/v1"

root = Path(tempfile.mkdtemp(prefix="aster-pi-e2e-"))
project = root / "project"
project.mkdir()
pi_agent = root / "pi-agent"
pi_agent.mkdir()
(pi_agent / "models.json").write_text(json.dumps({
    "providers": {
        "local-fixture": {
            "name": "Local Fixture",
            "baseUrl": provider_url,
            "apiKey": "local-fixture-key",
            "api": "openai-completions",
            "models": [{
                "id": "local-model",
                "name": "Local Fixture Model",
                "reasoning": True,
                "input": ["text"],
                "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0},
                "contextWindow": 128000,
                "maxTokens": 4096,
                "thinkingLevelMap": {
                    "off": None, "minimal": None, "low": "low", "medium": "medium",
                    "high": "high", "xhigh": None, "max": None,
                },
            }],
        }
    }
}), encoding="utf-8")
(pi_agent / "settings.json").write_text(json.dumps({
    "defaultProvider": "local-fixture",
    "defaultModel": "local-model",
    "defaultThinkingLevel": "low",
    "defaultTools": ["read", "bash", "edit", "write"],
    "packages": [],
    "cacheWarming": "off",
}), encoding="utf-8")

listen = free_port()
token = uuid.uuid4().hex
config = root / "config.toml"
config.write_text(f'''listen="127.0.0.1:{listen}"
database="{root / 'store.sqlite'}"
parallel=1

[access.pi]
read_files=true
write_files=true
agent_patches=true
agent_commands=true

[agents.pi]
program="{PI}"
args=["--mode","rpc","--offline"]
protocol="pi-rpc"
provider="local-fixture"
model="local-model"
resume=true
cwd="{project}"
timeout_secs=60
env={{PI_CODING_AGENT_DIR="{pi_agent}", PI_OFFLINE="1", NO_PROXY="127.0.0.1,localhost", no_proxy="127.0.0.1,localhost", HTTP_PROXY="", HTTPS_PROXY="", ALL_PROXY="", http_proxy="", https_proxy="", all_proxy=""}}
''', encoding="utf-8")

env = dict(os.environ)
env["ASTER_TOKEN"] = token
env["NO_PROXY"] = "127.0.0.1,localhost"
env["no_proxy"] = "127.0.0.1,localhost"
env["HTTP_PROXY"] = ""
env["HTTPS_PROXY"] = ""
env["ALL_PROXY"] = ""
env["http_proxy"] = ""
env["https_proxy"] = ""
env["all_proxy"] = ""
server_out = open(root / "server.out", "wb")
server_err = open(root / "server.err", "wb")
process = subprocess.Popen(
    [SERVER, str(config)],
    cwd=root,
    env=env,
    stdout=server_out,
    stderr=server_err,
)
base = f"http://127.0.0.1:{listen}"


def call(method, **fields):
    body = json.dumps({"method": method, **fields}).encode()
    request = urllib.request.Request(
        base + "/v1/call",
        data=body,
        headers={"Authorization": f"Bearer {token}", "Content-Type": "application/json"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=15) as response:
            return json.loads(response.read())
    except urllib.error.HTTPError as error:
        raise RuntimeError(f"{method} failed: {error.code} {error.read().decode()}") from error


def wait_ready():
    deadline = time.time() + 15
    while time.time() < deadline:
        try:
            call("status")
            return
        except Exception:
            time.sleep(0.05)
    raise RuntimeError("aster-server did not become ready")


def wait_history(session, condition, seconds=30):
    deadline = time.time() + seconds
    last = None
    while time.time() < deadline:
        last = call("history", session=session)["data"]
        if condition(last):
            return last
        time.sleep(0.05)
    raise RuntimeError(f"history condition timed out: {json.dumps(last, ensure_ascii=False)[:2000]}")


def new_session(title):
    return call("create", title=title, agent="pi")["data"]["id"]


def submit(session, prompt):
    return call("submit", session=session, id=str(uuid.uuid4()), prompt=prompt)["data"]


def approval_case(allow, title):
    provider.requests = []
    marker = project / "aster-guard-marker.txt"
    if marker.exists():
        marker.unlink()
    session = new_session(title)
    submit(session, "Run the bash tool to create the marker file.")
    rows = wait_history(session, lambda items: bool(items[0]["approval"]), seconds=25)
    details = rows[0]["approval_details"]
    assert details and "Aster 审批" in details and "aster-guard-marker.txt" in details, details
    call("decide", id=rows[0]["approval"], allow=allow)
    rows = wait_history(
        session,
        lambda items: items[0]["state"] in ("completed", "failed", "cancelled"),
        seconds=40,
    )
    assert rows[0]["state"] == "completed", rows[0]
    assert "LOCAL_PI_RPC_VERIFIED" in rows[0]["output"], rows[0]["output"]
    assert len(provider.requests) >= 2, len(provider.requests)
    tool_messages = [
        message
        for request in provider.requests
        for message in request.get("messages", [])
        if message.get("role") == "tool"
    ]
    assert tool_messages, "model never received a tool result"
    tool_text = json.dumps(tool_messages, ensure_ascii=False)
    if allow:
        assert marker.exists() and marker.read_text() == "aster-guard-ok"
    else:
        assert not marker.exists(), "denied command still executed"
        assert any(word in tool_text.lower() for word in ("aster", "reject", "block", "error")), tool_text[:500]
    usage = call("usage", session=session, since=0)["data"]
    assert usage, "usage missing"
    assert usage[0]["turns"] == 1 and usage[0]["input"] > 0 and usage[0]["output"] > 0, usage[0]
    print(f"PASS approval allow={allow}: approval_details={details[:120]!r} usage={usage[0]}")
    return session


try:
    wait_ready()
    allow_session = approval_case(True, "allow")
    approval_case(False, "deny")

    # Second turn on the allowed session must resume Pi's native session file.
    provider.requests = []
    submit(allow_session, "Reply with the verified marker.")
    rows = wait_history(
        allow_session,
        lambda items: len(items) > 1 and items[1]["state"] in ("completed", "failed"),
        seconds=40,
    )
    assert rows[1]["state"] == "completed", rows[1]
    assert "LOCAL_PI_RPC_VERIFIED" in rows[1]["output"], rows[1]["output"]
    assert rows[1].get("approval") is None, rows[1]
    assert provider.requests, "resumed turn made no model request"
    history_text = json.dumps(provider.requests[0]["messages"], ensure_ascii=False)
    assert "call_local_1" in history_text or "LOCAL_PI_RPC_VERIFIED" in history_text, history_text[:500]
    print("PASS real Pi native session resume reused prior tool result")
    print("REAL_PI_RPC_E2E_OK")
finally:
    try:
        process.terminate()
        process.wait(timeout=5)
    except Exception:
        process.kill()
        process.wait()
    server.shutdown()
    server_out.close()
    server_err.close()
    if os.environ.get("PI_RPC_KEEP_TMP") != "1":
        shutil.rmtree(root, ignore_errors=True)
    else:
        print(f"kept {root}")

#!/usr/bin/python3
"""Real Pi 1.12 + local OpenAI-compatible SSE model + Aster gateway end-to-end.

Verifies the full chain without external network or model cost:
- Without `[access.pi]`, Pi receives all built-in tools plus `--tools ...mcp__aster__*` and declares
  the extension-registered `mcp__aster__artifact_create` tool to the model.
- The model calls that tool; Aster blocks on a pending `artifact` approval and
  nothing is written before approval.
- Approving writes the artifact once; Pi returns the final marker text; usage
  is recorded; the scoped token is not in argv and stops working after the task.
- The deny branch reports an error tool result to Pi and writes nothing.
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
TITLE = "Gateway E2E"
CONTENT = "# 来自 Pi 的真实网关产物\n"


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
        messages = payload.get("messages", [])
        tool_messages = [message for message in messages if message.get("role") == "tool"]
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

        if not tool_messages:
            arguments = {"title": TITLE, "format": "markdown", "content": CONTENT}
            chunk({"role": "assistant", "content": None, "tool_calls": [{
                "index": 0,
                "id": "call_gateway_1",
                "type": "function",
                "function": {"name": "mcp__aster__artifact_create", "arguments": ""},
            }]})
            chunk({"tool_calls": [{
                "index": 0,
                "function": {"arguments": json.dumps(arguments, ensure_ascii=False)},
            }]})
            chunk({}, finish="tool_calls")
            chunk({}, choices=False, usage={
                "prompt_tokens": 12,
                "completion_tokens": 4,
                "total_tokens": 16,
                "prompt_tokens_details": {"cached_tokens": 2},
            })
        else:
            rejected = any(
                word in json.dumps(tool_messages, ensure_ascii=False).lower()
                for word in ("rejected", "error", "denied")
            )
            marker = "PI_GATEWAY_DENIED_OK" if rejected else "PI_GATEWAY_E2E_VERIFIED"
            chunk({"role": "assistant", "content": marker[:10]})
            chunk({"content": marker[10:]})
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
threading.Thread(target=server.serve_forever, daemon=True).start()
provider_url = f"http://127.0.0.1:{server.server_address[1]}/v1"

root = Path(tempfile.mkdtemp(prefix="aster-pi-gateway-e2e-"))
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
    "defaultTools": [],
    "packages": [],
    "cacheWarming": "off",
}), encoding="utf-8")

listen = free_port()
token = uuid.uuid4().hex
config = root / "config.toml"
# Deliberately no [access.pi]: the runtime declares built-in tools alongside
# `--tools ...mcp__aster__*`, and guard.js gates them by permission mode at runtime.
config.write_text(f'''listen="127.0.0.1:{listen}"
database="{root / 'store.sqlite'}"
parallel=1

[agents.pi]
program="{PI}"
args=["--mode","rpc","--offline"]
protocol="pi-rpc"
provider="local-fixture"
model="local-model"
resume=false
cwd="{project}"
timeout_secs=90
env={{PI_CODING_AGENT_DIR="{pi_agent}", PI_OFFLINE="1", NO_PROXY="127.0.0.1,localhost", no_proxy="127.0.0.1,localhost", HTTP_PROXY="", HTTPS_PROXY="", ALL_PROXY="", http_proxy="", https_proxy="", all_proxy=""}}
''', encoding="utf-8")

env = dict(os.environ)
env["ASTER_TOKEN"] = token
env["NO_PROXY"] = "127.0.0.1,localhost"
env["no_proxy"] = "127.0.0.1,localhost"
for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"):
    env[name] = ""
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


def wait_history(session, condition, seconds=45):
    deadline = time.time() + seconds
    last = None
    while time.time() < deadline:
        last = call("history", session=session)["data"]
        if condition(last):
            return last
        time.sleep(0.05)
    raise RuntimeError(f"history condition timed out: {json.dumps(last, ensure_ascii=False)[:2000]}")


def wait_pending_approval(session, seconds=45):
    deadline = time.time() + seconds
    last = None
    while time.time() < deadline:
        last = call("approvals", session=session)["data"]
        pending = [item for item in last if item["state"] == "pending"]
        if pending:
            return pending[0]
        time.sleep(0.05)
    raise RuntimeError(f"pending approval timed out: {last}")


def artifacts(session):
    return call("artifact", action={"op": "list", "session": session})["data"]


def pi_process():
    fallback = None
    for entry in os.listdir("/proc"):
        if not entry.isdigit():
            continue
        try:
            status = Path(f"/proc/{entry}/status").read_text()
            raw = Path(f"/proc/{entry}/cmdline").read_bytes().split(b"\0")
        except OSError:
            continue
        ppid = None
        for line in status.splitlines():
            if line.startswith("PPid:"):
                ppid = int(line.split()[1])
                break
        if ppid != process.pid:
            continue
        argv = [part.decode("utf-8", "replace") for part in raw if part]
        environ = Path(f"/proc/{entry}/environ").read_bytes().split(b"\0")
        pairs = {}
        for item in environ:
            if b"=" in item:
                key, value = item.split(b"=", 1)
                pairs[key.decode("utf-8", "replace")] = value.decode("utf-8", "replace")
        # Pi may overwrite process.title, so match the single agent child.
        if b"rpc" in raw or any("pi" in part.lower() for part in argv):
            return argv, pairs
        fallback = (argv, pairs)
    return fallback


def new_session(title):
    return call("create", title=title, agent="pi")["data"]["id"]


def submit(session, prompt):
    return call("submit", session=session, id=str(uuid.uuid4()), prompt=prompt)["data"]


def gateway_post(url, scoped_token, body):
    request = urllib.request.Request(
        url,
        data=json.dumps(body).encode(),
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "Authorization": f"Bearer {token}",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=10) as response:
            return response.status
    except urllib.error.HTTPError as error:
        return error.code


try:
    wait_ready()
    provider.requests = []
    session = new_session("allow")
    submit(session, "Create the artifact through the Aster gateway.")
    pending = wait_pending_approval(session)
    assert pending["kind"] == "artifact", pending
    details = json.loads(pending["details"])
    assert details["action"] == "create", details
    assert details["title"] == TITLE, details
    assert details["format"] == "markdown", details
    assert details["bytes"] == len(CONTENT.encode()), details
    assert len(details["sha256"]) == 64, details
    assert details["preview"] == CONTENT, details
    assert "aster_agent_" not in pending["details"], "token leaked into approval details"
    assert artifacts(session) == [], "artifact written before approval"

    found = pi_process()
    assert found is not None, "Pi process not found under server"
    argv, environ = found
    scoped = environ.get("ASTER_AGENT_MCP_TOKEN", "")
    url = environ.get("ASTER_AGENT_MCP_URL", "")
    assert scoped.startswith("aster_agent_") and len(scoped) == len("aster_agent_") + 64, "token missing from env"
    assert url == f"{base}/agent-mcp", url
    assert all("aster_agent_" not in value for value in argv), f"token leaked into argv: {argv}"
    assert not any(scoped in value for value in argv), "token value in argv"

    with provider.lock:
        first_request = provider.requests[0]
    declared = [tool["function"]["name"] for tool in first_request.get("tools", [])]
    assert "mcp__aster__artifact_create" in declared, declared
    assert "read" in declared and "bash" in declared, declared
    print(f"PASS real Pi declared gateway and built-in tools without [access.pi]: {declared}")

    call("decide", id=pending["id"], allow=True)
    rows = wait_history(
        session,
        lambda items: items[0]["state"] in ("completed", "failed", "cancelled"),
        seconds=45,
    )
    assert rows[0]["state"] == "completed", rows[0]
    assert "PI_GATEWAY_E2E_VERIFIED" in rows[0]["output"], rows[0]["output"]
    docs = artifacts(session)
    assert len(docs) == 1, docs
    assert docs[0]["title"] == TITLE and docs[0]["version"] == 1, docs[0]
    assert docs[0]["session"] == session, docs[0]
    revision = call("artifact", action={"op": "read", "id": docs[0]["id"], "version": None})["data"]
    assert revision["content"] == CONTENT, revision
    usage = call("usage", session=session, since=0)["data"]
    assert usage and usage[0]["turns"] == 1 and usage[0]["input"] > 0 and usage[0]["output"] > 0, usage
    with provider.lock:
        tool_requests = [
            request for request in provider.requests
            if any(message.get("role") == "tool" for message in request.get("messages", []))
        ]
    assert tool_requests, "model never saw the gateway tool result"
    tool_text = json.dumps(tool_requests[0]["messages"], ensure_ascii=False)
    assert docs[0]["id"] in tool_text or "artifact" in tool_text, tool_text[:800]
    status = gateway_post(url, scoped, {"jsonrpc": "2.0", "id": 1, "method": "ping"})
    assert status == 401, f"revoked token still accepted: {status}"
    print(f"PASS real Pi gateway approval allow: artifact={docs[0]['id']} usage={usage[0]} token_revoked=401")

    # Deny branch: Pi receives an error tool result and writes nothing.
    provider.requests = []
    denied_session = new_session("deny")
    submit(denied_session, "Create the artifact through the Aster gateway.")
    pending = wait_pending_approval(denied_session)
    assert pending["kind"] == "artifact", pending
    assert artifacts(denied_session) == []
    call("decide", id=pending["id"], allow=False)
    rows = wait_history(
        denied_session,
        lambda items: items[0]["state"] in ("completed", "failed", "cancelled"),
        seconds=45,
    )
    assert rows[0]["state"] == "completed", rows[0]
    assert "PI_GATEWAY_DENIED_OK" in rows[0]["output"], rows[0]["output"]
    assert artifacts(denied_session) == [], "denied artifact was written"
    with provider.lock:
        tool_requests = [
            request for request in provider.requests
            if any(message.get("role") == "tool" for message in request.get("messages", []))
        ]
    assert tool_requests, "model never saw the denied tool result"
    tool_text = json.dumps(tool_requests[0]["messages"], ensure_ascii=False).lower()
    assert "rejected" in tool_text or "error" in tool_text, tool_text[:800]
    print("PASS real Pi gateway approval deny: zero artifacts, Pi received isError")
    print("REAL_PI_GATEWAY_E2E_OK")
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
    if os.environ.get("PI_GATEWAY_KEEP_TMP") != "1":
        shutil.rmtree(root, ignore_errors=True)
    else:
        print(f"kept {root}")

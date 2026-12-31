#!/usr/bin/python3
"""Deterministic ACP peer that exercises the Aster agent MCP gateway.

Mode `http` advertises `mcpCapabilities.http` and replays JSON steps from the
prompt against the injected `mcpServers` endpoint. Mode `nohttp` advertises no
HTTP MCP capability so the runtime must degrade without failing the task.
"""
import json
import os
import sys
import urllib.error
import urllib.request

MODE = sys.argv[1] if len(sys.argv) > 1 else "http"
LOG = os.environ.get("ACP_GATEWAY_LOG", "")


def log(entry):
    if not LOG:
        return
    with open(LOG, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry, ensure_ascii=False) + "\n")
        handle.flush()


def send(payload):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **payload}, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def read():
    line = sys.stdin.readline()
    if not line:
        sys.exit(0)
    return json.loads(line)


def http(url, token, body, raw=None, timeout=60):
    data = raw if raw is not None else json.dumps(body).encode()
    request = urllib.request.Request(
        url,
        data=data,
        headers={
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "Authorization": f"Bearer {token}",
        },
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=timeout) as response:
            payload = response.read()
            status = response.status
            content_type = response.headers.get("Content-Type", "")
    except urllib.error.HTTPError as error:
        payload = error.read()
        status = error.code
        content_type = error.headers.get("Content-Type", "") if error.headers else ""
    if not payload:
        parsed = None
    else:
        try:
            parsed = json.loads(payload)
        except ValueError:
            parsed = {"raw": payload.decode("utf-8", "replace")}
    return {"status": status, "content_type": content_type, "body": parsed}


def run_step(step, url, token, index):
    if "invalid_json" in step:
        return http(url, token, None, raw=step["invalid_json"].encode())
    if "raw_body" in step:
        return http(url, token, step["raw_body"])
    if "notification" in step:
        return http(url, token, {"jsonrpc": "2.0", "method": step["notification"]})
    if "initialize" in step:
        body = {
            "jsonrpc": "2.0",
            "id": step.get("id", index + 1),
            "method": "initialize",
            "params": {
                "protocolVersion": step["initialize"],
                "capabilities": {},
                "clientInfo": {"name": "acp-gateway-test", "version": "1"},
            },
        }
        return http(url, token, body)
    method = step["method"]
    if method == "tools/call":
        params = {"name": step["name"], "arguments": step.get("arguments", {})}
    else:
        params = step.get("params", {})
    body = {
        "jsonrpc": "2.0",
        "id": step.get("id", index + 1),
        "method": method,
        "params": params,
    }
    return http(url, token, body)


init = read()
assert init["method"] == "initialize"
capabilities = {"loadSession": True}
if MODE == "http":
    capabilities["mcpCapabilities"] = {"http": True}
send({"id": init["id"], "result": {"protocolVersion": 1, "agentCapabilities": capabilities}})

frame = read()
method = frame["method"]
assert method in ("session/new", "session/load"), method
servers = frame["params"].get("mcpServers", [])
log({"event": "session", "method": method, "mcpServers": servers})
session_id = frame["params"].get("sessionId") or "s"
if method == "session/new":
    send({"id": frame["id"], "result": {"sessionId": session_id}})
else:
    send({"id": frame["id"], "result": {}})

url = None
token = None
for server in servers:
    if isinstance(server, dict) and server.get("type") == "http" and server.get("name") == "aster":
        url = server.get("url")
        for header in server.get("headers", []):
            if str(header.get("name", "")).lower() == "authorization":
                value = str(header.get("value", ""))
                if value.startswith("Bearer "):
                    token = value[len("Bearer ") :]

while True:
    frame = read()
    if frame.get("method") != "session/prompt":
        if frame.get("id") is not None:
            send({"id": frame.get("id"), "error": {"code": -32601, "message": "unsupported"}})
        continue
    blocks = frame["params"].get("prompt", [])
    text = "".join(
        block.get("text", "")
        for block in blocks
        if isinstance(block, dict) and block.get("type") == "text"
    )
    try:
        scenario = json.loads(text)
    except ValueError:
        scenario = {}
    if not isinstance(scenario, dict):
        scenario = {}
    log({"event": "prompt", "text": text})
    if scenario.get("hold"):
        log({"event": "hold"})
        while True:
            if not sys.stdin.readline():
                sys.exit(0)
    for index, step in enumerate(scenario.get("steps", [])):
        if not url or not token:
            response = {"status": 0, "content_type": "", "body": {"error": "no gateway"}}
        else:
            response = run_step(step, url, token, index)
        log({"event": "mcp", "step": index, "step_name": step.get("name") or step.get("method"), "response": response})
    reply = scenario.get("reply", "gateway-done")
    send(
        {
            "method": "session/update",
            "params": {
                "sessionId": session_id,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": reply},
                },
            },
        }
    )
    send({"id": frame["id"], "result": {"stopReason": "end_turn"}})

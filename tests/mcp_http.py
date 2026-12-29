#!/usr/bin/env python3
"""Exercise the production v1 approval gate over both eras of Streamable HTTP."""
import base64
import contextlib
import http.client
import http.server
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import threading
import time

from mobile_fixture import ROOT, certificates


class Mcp(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_):
        pass

    def reply(self, status, data=b"", mime="application/json", **headers):
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(data)))
        for name, value in headers.items():
            self.send_header(name, value)
        self.end_headers()
        if data:
            self.wfile.write(data)

    def do_DELETE(self):
        state = self.server
        sid = self.headers.get("Mcp-Session-Id")
        assert self.headers.get("Authorization") == "Bearer " + state.key
        assert self.headers.get("Mcp-Protocol-Version") == "2025-06-18"
        assert self.path == "/legacy" and sid in state.sessions
        state.sessions.remove(sid)
        self.reply(204)

    def do_POST(self):
        state = self.server
        message = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        params = message.get("params", {})
        method = message.get("method")
        if self.headers.get("Authorization") != "Bearer " + state.key:
            self.reply(401)
            return
        assert self.headers["Accept"] == "application/json, text/event-stream"
        assert self.headers["Content-Type"] == "application/json"
        assert message["jsonrpc"] == "2.0"
        version = self.headers.get("Mcp-Protocol-Version")
        sid = self.headers.get("Mcp-Session-Id")
        modern = self.path == "/modern"

        def result(value, stream=False, **headers):
            packet = json.dumps(dict(jsonrpc="2.0", id=message["id"], result=value), ensure_ascii=False).encode()
            if not stream:
                self.reply(200, packet, "application/json; charset=utf-8", **headers)
                return
            payload = (b": connected\r\nid: 1\r\ndata:\r\n\r\n"
                       b'data: {"jsonrpc":"2.0","method":"notifications/message","params":{}}\n\n'
                       b"data: " + packet + b"\r\n\r\n")
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream; charset=utf-8")
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            for start in range(0, len(payload), 13):
                part = payload[start:start+13]
                self.wfile.write(f"{len(part):x}\r\n".encode() + part + b"\r\n")
            with contextlib.suppress(BrokenPipeError, ConnectionResetError):
                self.wfile.write(b"0\r\n\r\n")

        if self.path == "/redirect":
            self.reply(307, Location="/unexpected")
            return
        if self.path == "/unexpected":
            state.redirected = True
            self.reply(400)
            return
        if modern:
            assert not sid and version == "2026-07-28"
            assert self.headers.get("Mcp-Method") == method
            meta = params["_meta"]
            assert meta["io.modelcontextprotocol/protocolVersion"] == version
            assert meta["io.modelcontextprotocol/clientInfo"]["name"] == "Aster"
            assert meta["io.modelcontextprotocol/clientCapabilities"] == {}
            if method == "server/discover":
                result(dict(supportedVersions=[version], capabilities={"tools": {}},
                            serverInfo=dict(name="integration", version="1")))
                return
        else:
            assert self.path == "/legacy"
            if method == "initialize":
                assert params["protocolVersion"] == "2025-11-25" and sid is None
                sid = secrets.token_hex(12)
                state.sessions.add(sid)
                result(dict(protocolVersion="2025-06-18", capabilities={"tools": {}},
                            serverInfo=dict(name="legacy", version="1")), **{"Mcp-Session-Id": sid})
                return
            assert sid in state.sessions and version == "2025-06-18"
            if method == "notifications/initialized":
                self.reply(202)
                return
        if method == "tools/list":
            if "cursor" not in params:
                result({"tools": [], "nextCursor": "next"}, stream=True)
                return
            assert params["cursor"] == "next"
            schema = dict(type="object", properties={"text": {"type": "string", "x-mcp-header": "Text"}},
                          required=["text"], additionalProperties=False)
            options = [dict(name="test", description="Result", inputSchema=schema, outputSchema=schema,
                            annotations=dict(readOnlyHint=state.read_only))]
            if modern:
                options.append(dict(name="invalid", inputSchema={"items": {"type": "string", "x-mcp-header": "Bad"}}))
            result({"tools": options})
            return
        assert method == "tools/call" and params["name"] == "test"
        value = params["arguments"]["text"]
        if modern:
            assert self.headers.get("Mcp-Name") == "test"
            expected = value if value.isascii() else "=?base64?" + base64.b64encode(value.encode()).decode() + "?="
            assert self.headers.get("Mcp-Param-Text") == expected
        else:
            assert self.headers.get("Mcp-Param-Text") is None
        state.calls.append((self.path, value))
        if value == "lost":
            self.close_connection = True
            return
        if value == "expired":
            self.reply(404)
            return
        output = {"text": 1 if value == "invalid" else value}
        result(dict(content=[dict(type="text", text=value)], structuredContent=output), stream=True)


def test(root, peer):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        host, port = reserve.getsockname()
    token = secrets.token_hex(32)
    credential = root / "key"
    credential.write_text(peer.key + "\n")
    credential.chmod(0o600)
    origin = f"https://127.0.0.1:{peer.server_port}"
    config = f"""listen="{host}:{port}"
database="data.sqlite"
parallel=1
[agents.local]
program="/bin/cat"
protocol="text"
cwd="{root}"
timeout_secs=10
"""
    for name in ["legacy", "modern", "redirect"]:
        version = "2026-07-28" if name == "modern" else "2025-11-25"
        config += f"""[mcp.{name}]
url="{origin}/{name}"
ca_file="{root}/test.pem"
bearer_file="{credential}"
protocol="{version}"
"""
    (root / "server.toml").write_text(config)

    def call(method, status=200, **kwargs):
        with contextlib.closing(http.client.HTTPConnection(host, port, timeout=8)) as client:
            client.request("POST", "/v1/call", json.dumps(dict(method=method, **kwargs)), headers={
                "Content-Type": "application/json", "Authorization": "Bearer " + token})
            reply = client.getresponse()
            body = reply.read()
            assert reply.status == status, (reply.status, method)
            assert peer.key.encode() not in body and token.encode() not in body
            if status == 200:
                return json.loads(body).get("data")

    def extension(op, status=200, **kwargs):
        return call("extension", status, action=dict(op=op, **kwargs))

    process = subprocess.Popen([ROOT / "target" / os.getenv("PROFILE", "debug") / "aster-server", "server.toml"],
                               env=dict(os.environ, ASTER_TOKEN=token), cwd=root)
    try:
        for _ in range(80):
            try:
                call("status")
                break
            except ConnectionRefusedError:
                time.sleep(0.05)
        session = call("create", title="MCP", agent="local")["id"]
        assert sorted(extension("servers")) == ["legacy", "modern", "redirect"]
        services = extension("services")
        assert len(services) == 3 and all(s["origin"] == origin and s["authenticated"] for s in services)
        assert all(s["transport"] == "http" and "key" not in json.dumps(s) for s in services)
        extension("tools", 400, server="redirect")
        assert not peer.redirected
        credential.write_text("obsolete")
        extension("tools", 400, server="modern")
        peer.key = secrets.token_hex(24)
        credential.write_text(peer.key)
        for server in ["modern", "legacy"]:
            assert [v["name"] for v in extension("tools", server=server)] == ["test"]

            def invoke(value, status=200):
                return extension("invoke", status, server=server, tool="test", arguments=dict(text=value), session=session)

            invoke(2, 400)
            assert not call("approvals", session=session) or server == "legacy"
            for text in ["deny", "changed", "茶", "invalid", "lost", "expired", "again"]:
                count = len(peer.calls)
                gate = invoke(text)
                assert gate["state"] == "pending" and len(peer.calls) == count
                detail = json.loads(gate["details"])
                assert detail["destination"] == origin and detail["arguments"]["text"] == text
                assert detail["mirrored_headers"] == (["mcp-param-text"] if server == "modern" else [])
                if text == "changed":
                    peer.read_only = not peer.read_only
                call("decide", id=gate["id"], allow=text != "deny")
                if text == "deny":
                    assert len(peer.calls) == count
                    continue
                for _ in range(100):
                    state = next(a["state"] for a in call("approvals", session=session) if a["id"] == gate["id"])
                    if state in ("completed", "failed"):
                        break
                    time.sleep(0.045)
                response = extension("result", approval=gate["id"])
                if text in ["changed", "invalid", "lost", "expired"]:
                    assert state == "failed" and response["isError"] is True
                else:
                    assert state == "completed" and response["structuredContent"] == dict(text=text)
                assert len(peer.calls) == count + int(text != "changed"), "tool repeated or called without approval"
                if text != "changed":
                    assert peer.calls[-1] == ("/" + server, text)
            assert not peer.sessions
        print("PASS: HTTPS MCP, JSON/SSE, both revisions, approval binding, expiry, no replay, output validation, rotation")
    finally:
        process.terminate()
        process.wait(timeout=6)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="aster-http-mcp-") as directory, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Mcp) as httpd:
        folder = Path(directory)
        httpd.socket = certificates(folder).wrap_socket(httpd.socket, server_side=True)
        httpd.key = secrets.token_hex(24)
        httpd.sessions, httpd.calls = set(), []
        httpd.redirected, httpd.read_only = False, True
        thread = threading.Thread(target=httpd.serve_forever, daemon=True)
        thread.start()
        try:
            test(folder, httpd)
        finally:
            httpd.shutdown()
            thread.join()

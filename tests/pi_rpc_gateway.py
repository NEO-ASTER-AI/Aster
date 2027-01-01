#!/usr/bin/python3
"""Deterministic Pi RPC peer that drives the real gateway.js extension via Node.

It validates that the runtime passes the scoped token through the environment
(never argv), that the gateway extension is loaded with the `mcp__aster__*`
tool pattern, and then executes the extension against the live gateway.
"""
import json
import os
import subprocess
import sys

LOG = os.environ.get("PI_RPC_LOG", "")


def log(entry):
    if not LOG:
        return
    with open(LOG, "a", encoding="utf-8") as handle:
        handle.write(json.dumps(entry, ensure_ascii=False) + "\n")
        handle.flush()


def send(frame):
    sys.stdout.write(json.dumps(frame, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def read_record():
    line = sys.stdin.readline()
    if not line:
        return None
    return json.loads(line)


def option_values(flag):
    values = []
    args = sys.argv[1:]
    for index, value in enumerate(args):
        if value == flag and index + 1 < len(args):
            values.append(args[index + 1])
    return values


args = sys.argv[1:]
if "--version" in args:
    print("1.2.3")
    sys.exit(0)

probe = "--offline" in args
workspace = os.environ.get("ASTER_PI_WORKSPACE", "")
gateway_env = {
    key: value
    for key, value in os.environ.items()
    if key.startswith(("ASTER_PI_", "ASTER_AGENT_MCP_"))
}
log({"kind": "start", "probe": probe, "argv": args, "env": gateway_env})
assert not any(value.startswith("aster_agent_") for value in args), "token leaked into argv"
if probe:
    assert "ASTER_AGENT_MCP_TOKEN" not in os.environ, "probe received gateway token"
    assert "ASTER_AGENT_MCP_URL" not in os.environ, "probe received gateway url"
else:
    assert os.environ.get("ASTER_PI_GUARD") == "1", "guard env missing"
    assert workspace and os.path.isabs(workspace), "workspace env missing"
    assert os.environ.get("ASTER_AGENT_MCP_URL", "").startswith("http://127.0.0.1:"), (
        "gateway url missing"
    )
    assert os.environ.get("ASTER_AGENT_MCP_TOKEN", "").startswith("aster_agent_"), (
        "gateway token missing"
    )

extensions = option_values("-e")
gateway_js = extensions[-1] if len(extensions) >= 2 else ""
tools_arg = ""
args_list = sys.argv[1:]
if "--tools" in args_list:
    index = args_list.index("--tools")
    if index + 1 < len(args_list):
        tools_arg = args_list[index + 1]
log({"kind": "wiring", "probe": probe, "extensions": extensions, "tools": tools_arg})
if not probe:
    assert len(extensions) >= 2, "gateway extension missing from -e"
    assert "mcp__aster__*" in tools_arg.split(","), tools_arg


def assistant_message(text, stop="stop"):
    return {
        "role": "assistant",
        "content": [{"type": "text", "text": text}] if text else [],
        "api": "openai-completions",
        "provider": "fixture",
        "model": "fixture-model",
        "stopReason": stop,
        "timestamp": 1767225600000,
        "usage": {
            "input": 4,
            "output": 2,
            "cacheRead": 0,
            "cacheWrite": 0,
            "totalTokens": 6,
        },
    }


def finish(text, stop="stop"):
    send({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    send(
        {
            "type": "message_update",
            "usage": {"input": 1, "output": 1, "cacheRead": 0, "cacheWrite": 0, "totalTokens": 2},
            "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": text},
        }
    )
    send({"type": "message_end", "message": assistant_message(text, stop)})
    send({"type": "turn_end", "message": assistant_message(""), "toolResults": []})
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_prompt(command):
    message = str(command.get("message", "list"))
    tail = message.rsplit("User: ", 1)[-1].strip()
    mode = tail if tail in ("list", "write", "probe") else "list"
    client = os.environ.get("PI_GATEWAY_CLIENT", "")
    if not client or not gateway_js:
        finish("missing gateway client", "error")
        return
    env = dict(os.environ)
    completed = subprocess.run(
        ["node", client, gateway_js, mode],
        capture_output=True,
        text=True,
        env=env,
        timeout=55,
    )
    log(
        {
            "kind": "node",
            "code": completed.returncode,
            "stdout": completed.stdout,
            "stderr": completed.stderr,
        }
    )
    if completed.returncode != 0:
        finish(f"node gateway client failed: {completed.stderr.strip()[:400]}", "error")
        return
    finish(completed.stdout.strip())


send({"type": "agent_start"})
send({"type": "turn_start"})
while True:
    record = read_record()
    if record is None:
        break
    log({"kind": "command", "probe": probe, "cmd": record})
    kind = record.get("type")
    if kind == "get_state":
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": "get_state",
                "success": True,
                "data": {
                    "model": {"provider": "fixture", "id": "fixture-model"},
                    "thinkingLevel": "low",
                    "isStreaming": False,
                    "isCompacting": False,
                    "sessionId": "pi-session",
                    "messageCount": 0,
                },
            }
        )
    elif kind == "get_available_models":
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": "get_available_models",
                "success": True,
                "data": {
                    "models": [
                        {
                            "id": "fixture-model",
                            "provider": "fixture",
                            "name": "Fixture",
                            "reasoning": False,
                        }
                    ]
                },
            }
        )
    elif kind == "get_available_thinking_levels":
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": "get_available_thinking_levels",
                "success": True,
                "data": {"levels": ["low", "high"]},
            }
        )
    elif kind == "set_model":
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": "set_model",
                "success": True,
                "data": {"provider": record.get("provider"), "id": record.get("modelId")},
            }
        )
    elif kind == "set_thinking_level":
        send({"id": record.get("id"), "type": "response", "command": "set_thinking_level", "success": True})
    elif kind == "prompt":
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": "prompt",
                "success": True,
                "data": {"disposition": "started"},
            }
        )
        run_prompt(record)
    elif kind == "clear_queue":
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": "clear_queue",
                "success": True,
                "data": {"steering": [], "followUp": []},
            }
        )
    elif kind == "abort":
        send({"id": record.get("id"), "type": "response", "command": "abort", "success": True})
        send({"type": "agent_settled", "aborted": True})
        break
    else:
        send(
            {
                "id": record.get("id"),
                "type": "response",
                "command": kind,
                "success": False,
                "error": f"Unknown command: {kind}",
            }
        )

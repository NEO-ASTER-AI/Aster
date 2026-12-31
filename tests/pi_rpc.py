#!/usr/bin/python3
"""Deterministic Pi RPC peer for Aster integration tests."""
import json
import os
import sys
import time

assert "ASTER_TOKEN" not in os.environ
assert "ASTER_RELAY_TOKEN" not in os.environ


def log(entry):
    path = os.environ.get("PI_RPC_LOG")
    if not path:
        return
    with open(path, "a", encoding="utf-8") as handle:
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


def option(flag):
    args = sys.argv[1:]
    if flag in args:
        index = args.index(flag)
        if index + 1 < len(args):
            return args[index + 1]
    return None


args = sys.argv[1:]
if "--version" in args:
    print("1.2.3")
    sys.exit(0)

probe = "--offline" in args
workspace = os.environ.get("ASTER_PI_WORKSPACE", "")
if not probe:
    assert os.environ.get("ASTER_PI_GUARD") == "1", "guard env missing"
    assert workspace and os.path.isabs(workspace), "workspace env missing"
    assert os.path.realpath(os.getcwd()) == os.path.realpath(workspace), (
        "cwd does not match ASTER_PI_WORKSPACE"
    )

log({
    "kind": "start",
    "probe": probe,
    "argv": args,
    "cwd": os.getcwd(),
    "env": {k: v for k, v in os.environ.items() if k.startswith("ASTER_PI_")},
})

scenario = os.environ.get("PI_RPC_SCENARIO", "stream")
session_arg = option("--session")
no_session = "--no-session" in args

session_file = None
if not probe:
    if session_arg:
        session_file = session_arg
    elif no_session:
        session_file = None
    else:
        session_file = os.environ.get("PI_RPC_SESSION_FILE") or os.path.join(
            workspace, ".aster-pi-session.jsonl"
        )
        header = {
            "type": "session",
            "version": 3,
            "id": "pi-session",
            "timestamp": "2026-01-01T00:00:00.000Z",
            "cwd": workspace,
        }
        os.makedirs(os.path.dirname(session_file), exist_ok=True)
        with open(session_file, "w", encoding="utf-8") as handle:
            handle.write(json.dumps(header) + "\n")

reported_session_file = session_file
if (
    session_arg
    and os.environ.get("PI_RPC_REPORT_OTHER_SESSION") == "1"
):
    reported_session_file = os.path.join(workspace, ".other-pi-session.jsonl")
    with open(reported_session_file, "w", encoding="utf-8") as handle:
        handle.write(json.dumps({
            "type": "session", "version": 3, "id": "other",
            "timestamp": "2026-01-01T00:00:00.000Z", "cwd": workspace,
        }) + "\n")

MODELS = [
    {
        "id": "fixture-small",
        "provider": "fixture",
        "name": "Fixture Small",
        "reasoning": True,
        "thinkingLevelMap": {"low": "low", "high": "high"},
    },
    {
        "id": "fixture-large",
        "provider": "fixture",
        "name": "Fixture Large",
        "reasoning": True,
        "thinkingLevelMap": {"low": "low", "high": "high", "max": "max"},
    },
    {
        "id": "shared",
        "provider": "fixture-a",
        "name": "Shared A",
        "reasoning": True,
        "thinkingLevelMap": {
            "off": None,
            "minimal": None,
            "low": "low",
            "medium": "medium",
            "high": "high",
            "xhigh": "xhigh",
            "max": None,
        },
    },
    {
        "id": "shared",
        "provider": "fixture-b",
        "name": "Shared B",
        "reasoning": True,
        "thinkingLevelMap": {"off": "off", "low": "low", "high": "high"},
    },
    {"id": "plain", "provider": "fixture-a", "name": "Plain", "reasoning": False},
]

pending_ui = {}


def read_ui_response(target):
    while target not in pending_ui:
        record = read_record()
        assert record is not None, f"stdin closed while waiting for {target}"
        log({"kind": "ui_response", "frame": record})
        if record.get("type") == "extension_ui_response":
            pending_ui[record.get("id")] = record
        elif record.get("type") in ("clear_queue", "abort"):
            send({"id": record.get("id"), "type": "response", "command": record["type"], "success": True})
    return pending_ui.pop(target)


def state_data():
    model_arg = option("--model") or "fixture-model"
    provider = option("--provider")
    if "/" in model_arg:
        provider, model_arg = model_arg.split("/", 1)
    provider = provider or "fixture"
    data = {
        "model": {"provider": provider, "id": model_arg},
        "thinkingLevel": "low",
        "isStreaming": False,
        "isCompacting": False,
        "sessionId": "pi-session",
        "autoCompactionEnabled": True,
        "messageCount": 0,
        "pendingMessageCount": 0,
    }
    if reported_session_file:
        data["sessionFile"] = reported_session_file
    return data


def assistant_message(content, usage=None, stop="stop", provider="fixture", model="fixture-model"):
    message = {
        "role": "assistant",
        "content": content,
        "api": "openai-completions",
        "provider": provider,
        "model": model,
        "stopReason": stop,
        "timestamp": 1767225600000,
    }
    if usage is not None:
        message["usage"] = usage
    return message


def emit_text(message):
    send({"type": "message_start", "message": message})


def usage(input_tokens, output_tokens, cache_read=0, cache_write=0, cost_total=None):
    data = {
        "input": input_tokens,
        "output": output_tokens,
        "cacheRead": cache_read,
        "cacheWrite": cache_write,
        "totalTokens": input_tokens + output_tokens + cache_read + cache_write,
    }
    if cost_total is not None:
        data["cost"] = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": cost_total}
    return data


def finish_turn(text, text_chunks=None, usage_value=None, stop="stop"):
    if text_chunks is None:
        text_chunks = [text] if text else []
    send({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    for chunk in text_chunks:
        send({
            "type": "message_update",
            "usage": usage(1, 1, 0, 0, 0.0),
            "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": chunk},
        })
    send({
        "type": "message_end",
        "message": assistant_message(
            [{"type": "text", "text": text}] if text else [],
            usage=usage_value,
            stop=stop,
        ),
    })
    send({"type": "turn_end", "message": assistant_message([]), "toolResults": []})


def run_stream():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    send({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "First "}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "thinking_start", "contentIndex": 1}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "thinking_delta", "contentIndex": 1, "delta": "private-thinking"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "thinking_end", "contentIndex": 1, "content": "private-thinking"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "line"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_end", "contentIndex": 0, "content": "First line"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_start", "contentIndex": 2}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_delta", "contentIndex": 2, "delta": "Second"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_end", "contentIndex": 2, "content": "Second"}})
    send({
        "type": "message_end",
        "message": assistant_message(
            [
                {"type": "text", "text": "First line"},
                {"type": "thinking", "thinking": "private-thinking"},
                {"type": "text", "text": "Second"},
            ],
            usage=usage(10, 3, 2, 1, 0.01),
        ),
    })
    send({"type": "turn_end", "message": assistant_message([]), "toolResults": []})
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_tools():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    finish_turn("Start", usage_value=usage(4, 1, 0, 0, 0.01))
    calls = [
        ("t1", "bash", False),
        ("t2", "edit", True),
        ("t3", "write", False),
        ("t4", "grep", False),
        ("t5", "find", False),
        ("t6", "ls", False),
        ("t7", "read", False),
        ("t8", "mystery", False),
    ]
    for call_id, name, failed in calls:
        send({
            "type": "tool_execution_start",
            "toolCallId": call_id,
            "toolName": name,
            "args": {"command": "private-args", "path": "private-path"},
        })
        send({
            "type": "tool_execution_update",
            "toolCallId": call_id,
            "toolName": name,
            "args": {"command": "private-args"},
            "partialResult": {"content": [{"type": "text", "text": "private-partial"}]},
        })
        send({
            "type": "tool_execution_end",
            "toolCallId": call_id,
            "toolName": name,
            "result": {"content": [{"type": "text", "text": "private-result"}]},
            "isError": failed,
        })
    finish_turn("Done", usage_value=usage(3, 1, 0, 0, 0.02))
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_approval():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    send({"type": "tool_execution_start", "toolCallId": "t1", "toolName": "bash",
          "args": {"command": "printf verified-private"}})
    send({
        "type": "extension_ui_request",
        "id": "d1",
        "method": "confirm",
        "title": "Aster 审批 · 执行命令",
        "message": "printf verified-private",
    })
    response = read_ui_response("d1")
    confirmed = response.get("confirmed") is True
    send({
        "type": "tool_execution_end",
        "toolCallId": "t1",
        "toolName": "bash",
        "result": {"content": [{"type": "text", "text": "private-output"}]},
        "isError": not confirmed,
    })
    text = "approved" if confirmed else "denied"
    finish_turn(text, usage_value=usage(5, 2, 0, 0, 0.01))
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def send_ui_and_wait(frame):
    send({"type": "extension_ui_request", **frame})
    return read_ui_response(frame["id"])


def run_questions():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    response = send_ui_and_wait({
        "id": "sel1", "method": "select", "title": "Pick", "options": ["A", "B"],
    })
    assert response.get("value") == "B", response
    response = send_ui_and_wait({
        "id": "in1", "method": "input", "title": "Name", "placeholder": "hint",
    })
    assert response.get("value") == "Alice", response
    response = send_ui_and_wait({
        "id": "ed1", "method": "editor", "title": "Notes", "prefill": "line1\nline2",
    })
    assert response.get("value") == "edited", response

    response = send_ui_and_wait({
        "id": "to1", "method": "confirm", "title": "T", "message": "M", "timeout": 1000,
    })
    assert response.get("cancelled") is True, response

    send({"type": "extension_ui_request", "id": "slow1", "method": "input", "title": "Slow"})
    send({"type": "extension_ui_request", "id": "second1", "method": "confirm",
          "title": "T2", "message": "M2"})
    response = read_ui_response("second1")
    assert response.get("cancelled") is True, response
    response = read_ui_response("slow1")
    assert response.get("value") == "ok", response

    many = [f"o{i}" for i in range(33)]
    for frame in [
        {"id": "many1", "method": "select", "title": "Pick", "options": many},
        {"id": "dup1", "method": "select", "title": "Pick", "options": ["A", "A"]},
        {"id": "sec1", "method": "select", "title": "请输入密码", "options": ["A"]},
        {"id": "long1", "method": "editor", "title": "Notes", "prefill": "x" * 5000},
        {"id": "secpre1", "method": "editor", "title": "Notes", "prefill": "请输入密码"},
        {"id": "unk1", "method": "mystery", "title": "Unknown"},
    ]:
        response = send_ui_and_wait(frame)
        assert response.get("cancelled") is True, (frame, response)

    finish_turn("questions done", usage_value=usage(2, 1, 0, 0, 0.01))
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_usage():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    finish_turn("one", usage_value=usage(10, 3, 2, 1, 0.01))
    send({"type": "compaction_start", "reason": "threshold"})
    send({
        "type": "compaction_end",
        "reason": "threshold",
        "result": {"summary": "private-summary", "usage": usage(1, 0, 0, 0, 0.005)},
        "aborted": False,
        "willRetry": False,
    })
    finish_turn("two", usage_value=usage(5, 2, 0, 0, 0.02))
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_usage_nocost():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    finish_turn("nocost", usage_value=usage(7, 2, 0, 0, None))
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_steer():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    send({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    chunks = ["ready"]
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": chunks[0]}})
    outcomes = [
        ("success", {"disposition": "queued"}, "+accepted"),
        ("fail", None, "+rejected"),
        ("success", {"disposition": "weird"}, "+unknown"),
    ]
    for index, (kind, data, suffix) in enumerate(outcomes):
        record = read_record()
        assert record is not None and record.get("type") == "steer", record
        log({"kind": "command", "probe": False, "cmd": record})
        if kind == "success":
            send({"id": record["id"], "type": "response", "command": "steer",
                  "success": True, "data": data})
        else:
            send({"id": record["id"], "type": "response", "command": "steer",
                  "success": False, "error": "private-error"})
        chunks.append(suffix)
        send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
              "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": suffix}})
    send({"type": "message_end", "message": assistant_message(
        [{"type": "text", "text": "".join(chunks)}], usage=usage(3, 1, 0, 0, 0.01))})
    send({"type": "turn_end", "message": assistant_message([]), "toolResults": []})
    send({"type": "agent_end", "messages": [], "willRetry": False})
    send({"type": "agent_settled", "aborted": False})


def run_cancel():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    send({"type": "message_start", "message": {"role": "assistant", "content": [], "stopReason": "pending"}})
    send({"type": "message_update", "usage": usage(1, 0, 0, 0, 0.0),
          "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "working"}})
    while True:
        record = read_record()
        if record is None:
            return
        log({"kind": "cancel_command", "cmd": record})
        if record.get("type") == "clear_queue":
            send({"id": record.get("id"), "type": "response", "command": "clear_queue",
                  "success": True, "data": {"steering": [], "followUp": []}})
        elif record.get("type") == "abort":
            send({"id": record.get("id"), "type": "response", "command": "abort", "success": True})
            send({"type": "message_end", "message": assistant_message([], stop="aborted")})
            send({"type": "agent_end", "messages": [], "willRetry": False})
            send({"type": "agent_settled", "aborted": True})
            return


def run_eof():
    send({"type": "agent_start"})
    send({"type": "turn_start"})
    sys.exit(0)


def run_badjson():
    sys.stdout.write("not-json\n")
    sys.stdout.flush()
    time.sleep(5)
    sys.exit(0)


def run_noise_handshake():
    # Handled before get_state response in the main loop.
    pass


def handle_prompt(command):
    prompt = command.get("message", "")
    if scenario == "prompt_fail":
        send({"id": command.get("id"), "type": "response", "command": "prompt",
              "success": False, "error": "model unavailable"})
        return False
    if scenario == "handled":
        send({"id": command.get("id"), "type": "response", "command": "prompt",
              "success": True, "data": {"disposition": "handled"}})
        return False
    send({"id": command.get("id"), "type": "response", "command": "prompt",
          "success": True, "data": {"disposition": "started"}})
    if scenario == "stream":
        run_stream()
    elif scenario == "tools":
        run_tools()
    elif scenario == "approval":
        run_approval()
    elif scenario == "questions":
        run_questions()
    elif scenario == "usage":
        run_usage()
    elif scenario == "usage_nocost":
        run_usage_nocost()
    elif scenario == "steer":
        run_steer()
    elif scenario == "cancel":
        run_cancel()
        return True
    elif scenario == "eof":
        run_eof()
    elif scenario == "badjson":
        run_badjson()
    elif scenario == "noise":
        run_stream()
    elif scenario in ("resume",):
        run_stream()
    else:
        raise AssertionError(f"unknown scenario {scenario}")
    return True


first_state = True
while True:
    record = read_record()
    if record is None:
        break
    if record.get("type") == "extension_ui_response":
        pending_ui[record.get("id")] = record
        continue
    log({"kind": "command", "probe": probe, "cmd": record})
    kind = record.get("type")
    if kind == "get_state":
        if scenario == "noise" and first_state and not probe:
            first_state = False
            send({"type": "extension_ui_request", "id": "n1", "method": "notify",
                  "message": "starting", "notifyType": "info"})
            send({"type": "extension_ui_request", "id": "n2", "method": "setStatus",
                  "statusKey": "fixture", "statusText": "starting"})
            send({"type": "extension_ui_request", "id": "to-noise", "method": "confirm",
                  "title": "T", "message": "M", "timeout": 1000})
            send({"id": record.get("id"), "type": "response", "command": "get_state",
                  "success": True, "data": state_data()})
            response = read_record()
            assert response is not None and response.get("type") == "extension_ui_response", response
            assert response.get("id") == "to-noise" and response.get("cancelled") is True, response
            log({"kind": "ui_response", "frame": response})
            continue
        send({"id": record.get("id"), "type": "response", "command": "get_state",
              "success": True, "data": state_data()})
    elif kind == "get_available_models":
        send({"id": record.get("id"), "type": "response", "command": "get_available_models",
              "success": True, "data": {"models": MODELS}})
    elif kind == "get_available_thinking_levels":
        send({"id": record.get("id"), "type": "response", "command": "get_available_thinking_levels",
              "success": True, "data": {"levels": ["low", "high", "max"]}})
    elif kind == "set_model":
        if scenario == "set_model_fail":
            send({"id": record.get("id"), "type": "response", "command": "set_model",
                  "success": False, "error": "Model not found: bad/model"})
        else:
            send({"id": record.get("id"), "type": "response", "command": "set_model",
                  "success": True, "data": {"provider": record.get("provider"),
                                             "id": record.get("modelId")}})
    elif kind == "set_thinking_level":
        send({"id": record.get("id"), "type": "response", "command": "set_thinking_level",
              "success": True})
    elif kind == "prompt":
        if not handle_prompt(record):
            if scenario in ("handled", "prompt_fail"):
                continue
        if scenario == "handled":
            continue
        if scenario in ("stream", "tools", "approval", "questions", "usage", "usage_nocost",
                        "steer", "eof", "badjson", "noise", "resume"):
            continue
        if scenario in ("cancel", "prompt_fail"):
            continue
    elif kind == "clear_queue":
        send({"id": record.get("id"), "type": "response", "command": "clear_queue",
              "success": True, "data": {"steering": [], "followUp": []}})
    elif kind == "abort":
        send({"id": record.get("id"), "type": "response", "command": "abort", "success": True})
        send({"type": "agent_settled", "aborted": True})
        break
    else:
        send({"id": record.get("id"), "type": "response", "command": kind,
              "success": False, "error": f"Unknown command: {kind}"})

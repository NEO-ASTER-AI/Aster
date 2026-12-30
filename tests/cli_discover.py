#!/usr/bin/python3
"""Offline CLI contract peer. Copied onto a test Server's private PATH."""
import json
import os
import sys


def send(**frame):
    print(json.dumps(frame), flush=True)


def delta(index, text):
    send(type="stream_event", event=dict(type="content_block_delta", index=index,
                                        delta=dict(type="text_delta", text=text)))


def option(flag):
    return sys.argv[sys.argv.index(flag)+1]


# Discovery should not invoke the executable until the first turn.
assert "ASTER_TOKEN" not in os.environ
assert "ASTER_RELAY_TOKEN" not in os.environ
assert sys.stdin.read() == "hello 世界"
executable = os.path.basename(sys.argv[0])
if executable == "claude":
    assert option("--tools") == "" and option("--output-format") == "stream-json"
    assert all(flag in sys.argv for flag in ("--strict-mcp-config", "--no-session-persistence",
               "--safe-mode", "--include-partial-messages", "-p", "--verbose"))
    send(type="system", subtype="init", model="offline", session_id="bead")
    send(type="stream_event", event=dict(type="message_start"))
    send(type="stream_event", event=dict(type="content_block_delta", index=0,
         delta=dict(type="thinking_delta", thinking="private")))
    send(type="stream_event", event=dict(type="content_block_start", index=1,
         content_block=dict(type="text", text="First ")))
    delta(1, "line")
    delta(2, "第")
    send(type="assistant", message=dict(content=[dict(type="text", text="First line"),
         dict(type="text", text="第二行"), dict(type="tool_use", id="event", name="Example", input="private")]))
    send(type="user", message=dict(content=[dict(type="tool_result", tool_use_id="event",
         is_error=True, content="private")]))
    send(type="stream_event", parent_tool_use_id="event", event=dict(type="content_block_delta", index=1,
         delta=dict(type="text_delta", text="private")))
    send(type="stream_event", agent_id="nested", event=dict(type="content_block_delta", index=2,
         delta=dict(type="text_delta", text="private")))
    send(type="assistant", agent_id="nested", message=dict(content=[dict(type="text", text="private")]))
    send(type="assistant", parent_tool_use_id="event", message=dict(content=[dict(type="text", text="private")]))
    send(type="stream_event", event=dict(type="message_start"))
    delta(0, "Last")
    send(type="assistant", message=dict(content=[dict(type="text", text="Last")]))
    send(type="result", result="Last", usage=dict(input_tokens=8, output_tokens=4))
else:
    assert executable == "codex"
    assert sys.argv[1] == "exec" and sys.argv[-1] == "-"
    assert all(flag in sys.argv for flag in ("--json", "--ephemeral", "--no-subagents",
               "--ignore-user-config", "--no-read-memories"))
    assert option("--sandbox") == "read-only" and option("--web-search") == "disabled"
    send(type="thread.started", thread_id="bead")
    send(type="item.started", item=dict(type="command_execution", id="private", command="private"))
    send(type="item.completed", item=dict(type="command_execution", id="private", status="completed"))
    send(type="item.completed", item=dict(type="todo_list", items=[dict(text="Check", completed=True)]))
    send(type="item.completed", item=dict(type="agent_message", text="Complete"))
    send(type="turn.completed", usage=dict(input_tokens=8, output_tokens=4))

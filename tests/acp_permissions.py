"""ACP subprocess test peer. Echo the exact selections and cancellation result."""
import json
import sys


def send(**payload):
    print(json.dumps(dict(jsonrpc="2.0", **payload)), flush=True)


def read(method):
    msg = json.loads(sys.stdin.readline())
    assert msg["method"] == method
    return msg


send(id=read("initialize")["id"], result={"protocolVersion": 1})
send(id=read("session/new")["id"], result={"sessionId": "approval-test"})
request = read("session/prompt")
text = request["params"]["prompt"][-1]["text"]
options = [
    {"kind": "allow_always", "optionId": "server", "name": "Approve this server"},
    {"kind": "allow_always", "optionId": "tool", "name": "Approve this tool"},
    {"kind": "reject_always", "optionId": "never", "name": "Reject this tool"},
]
if "ALL_CHOICES" in text:
    options.extend([
        {"kind": "allow_once", "optionId": "once", "name": "Allow once"},
        {"kind": "reject_once", "optionId": "no", "name": "Reject once"},
    ])
if "DUPLICATE_IDS" in text:
    options.append({"kind": "allow_once", "optionId": "server", "name": "Once"})
if "TWO_ONCE" in text:
    options.extend([
        {"kind": "allow_once", "optionId": "first", "name": "First target"},
        {"kind": "allow_once", "optionId": "second", "name": "Second target"},
    ])
if "INVALID_OPTIONS" in text:
    options = [{"kind": "unknown", "optionId": "x"}, {"kind": "allow_once"}]

params = {
    "sessionId": "approval-test",
    "toolCall": {
        "title": "Review local test permission", "toolCallId": "t-1",
        "kind": "read", "rawInput": {"path": "example.txt"},
    },
    "options": options,
}
send(method="session/request_permission", params=params)  # Notification must be ignored.
answers = []
for index in range(2 if "TWO_REQUESTS" in text else 1):
    rid = f"req-{index}"
    send(id=rid, method="session/request_permission", params=params)
    message = json.loads(sys.stdin.readline())
    assert message["id"] == rid
    outcome = message["result"]["outcome"]
    if outcome["outcome"] == "selected":
        answers.append(outcome["optionId"])
    else:
        assert outcome == {"outcome": "cancelled"}
        answers.append("cancelled")
send(method="session/update", params={"sessionId": "approval-test", "update": {
    "sessionUpdate": "agent_message_chunk",
    "content": {"type": "text", "text": ",".join(answers)},
}})
send(id=request["id"], result={"stopReason": "end_turn"})

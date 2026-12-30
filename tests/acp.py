"""Deterministic ACP peer for subprocess integration tests only."""
import json
import sys


def send(**payload):
    print(json.dumps(dict(jsonrpc="2.0", **payload)), flush=True)


def read(method):
    request = json.loads(input())
    assert request["method"] == method
    return request["id"]


init = json.loads(input())
assert init["method"] == "initialize"
assert init["params"]["clientCapabilities"]["fs"] == {"readTextFile": False, "writeTextFile": False}
send(id=init["id"], result={"protocolVersion": 1})
send(id=read("session/new"), result={"sessionId": "s"})
prompt = read("session/prompt")
send(id=4, method="session/request_permission", params={
    "sessionId": "s",
    "toolCall": {"title": "Read file", "toolCallId": "1"},
    "options": [{"kind": "allow_once", "optionId": "yes"},
                {"kind": "reject_once", "optionId": "no"}]
})
line = sys.stdin.readline()
if line:
    answer = json.loads(line)["result"]["outcome"]["optionId"]
    send(method="session/update", params={"sessionId": "s", "update": {
        "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": answer}}})
    send(id=prompt, result={"stopReason": "end_turn"})

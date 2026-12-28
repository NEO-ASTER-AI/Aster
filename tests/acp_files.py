"""Deterministic ACP peer for filesystem capability integration tests."""
import json
import os
import sys


def send(**payload):
    print(json.dumps(dict(jsonrpc="2.0", **payload)), flush=True)


def read(method):
    request = json.loads(input())
    assert request["method"] == method
    return request


init = read("initialize")
assert init["params"]["clientCapabilities"]["fs"] == {
    "readTextFile": True, "writeTextFile": True}
send(id=init["id"], result={"protocolVersion": 1})
new = read("session/new")
send(id=new["id"], result={"sessionId": "files"})
prompt = read("session/prompt")
path = os.path.join(new["params"]["cwd"], "file.txt")
send(id=10, method="fs/read_text_file", params={
    "sessionId": "files", "path": path, "line": 2, "limit": 1})
response = json.loads(input())
assert response["id"] == 10 and response["result"]["content"] == "second\n"
send(id=11, method="fs/write_text_file", params={
    "sessionId": "files", "path": path, "content": "after\n"})
response = json.loads(input())
assert response["id"] == 11 and "error" not in response
send(method="session/update", params={"sessionId": "files", "update": {
    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "written"}}})
send(id=prompt["id"], result={"stopReason": "end_turn"})

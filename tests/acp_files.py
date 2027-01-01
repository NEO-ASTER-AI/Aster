"""ACP peer verifying the negotiated file policy and the result of each operation."""
import json
import os
import sys


def send(**payload):
    print(json.dumps(dict(jsonrpc="2.0", **payload)), flush=True)


def read(method):
    request = json.loads(input())
    assert request["method"] == method
    return request


def file_call(identifier, path, content=None, *, error=False, session="files", **options):
    method = "fs/read_text_file"
    params = dict(sessionId=session, path=path, **options)
    if content is not None:
        method = "fs/write_text_file"
        params["content"] = content
    send(id=identifier, method=method, params=params)
    response = json.loads(input())
    assert response["id"] == identifier
    if error:
        assert "error" in response and "result" not in response
    else:
        assert "result" in response and "error" not in response
        return response["result"]


init = read("initialize")
readonly = sys.argv[1:] == ["read-only"]
assert init["params"]["clientCapabilities"]["fs"] == {
    "readTextFile": True, "writeTextFile": not readonly}
send(id=init["id"], result={"protocolVersion": 1})
new = read("session/new")
send(id=new["id"], result={"sessionId": "files"})
prompt = read("session/prompt")
mode = prompt["params"]["prompt"][0]["text"]
root = new["params"]["cwd"]
path = os.path.join(root, "file.txt")
target = os.path.join(root, "src", "追加.txt")
if mode == "invalid":
    for index, bad in enumerate(["../relative", os.path.dirname(root) + "/other", root + "/../other",
                                 root + "/.git/config", root + "/link/file", root + "/broken",
                                 root + "/binary", root + "/missing/file", root + "/dir"]):
        file_call(index, bad, "new", error=True)
    file_call(10, path, "new", error=True, session="another")
    file_call(11, path, "new\0bad", error=True)
    file_call("alias", root + "/link/note", error=True)
    assert file_call("relative", "file.txt", line=2) == {"content": "second\n"}
    file_call(12, path, error=True, line=0)
    file_call(13, path, error=True, limit=-1)
    send(method="fs/write_text_file", params=dict(sessionId="files", path=target, content="ignore"))
    assert file_call(14, path, line=2, limit=1) == {"content": "second\n"}
    result = "guarded"
elif readonly:
    assert file_call(11, path, line=2, limit=1) == {"content": "second\n"}
    file_call(12, path, "after\n", error=True)
    file_call(13, target, "new", error=True)
    result = "read-only"
elif mode in ("create", "reject", "conflict", "moved"):
    reply = file_call("create-1", target, "你好\n", error=mode != "create")
    if mode == "create":
        assert reply == {}
        assert file_call("confirm", target) == {"content": "你好\n"}
    result = mode
elif mode == "checkpoint":
    assert file_call("edit-1", path, "intermediate\n") == {}
    assert file_call("new", target, "created\n") == {}
    assert file_call("edit-2", "./file.txt", "final\n") == {}
    result = "checkpoint ready"
else:
    assert file_call(10, path, line=2, limit=1) == {"content": "second\n"}
    assert file_call(11, path, "after\n") == {}
    result = "written"
send(method="session/update", params={"sessionId": "files", "update": {
    "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": result}}})
send(id=prompt["id"], result={"stopReason": "end_turn"})

"""Offline protocol peer for deterministic app-server interleaving and approval tests."""
import json
import os
import sys
from pathlib import Path

assert "ASTER_TOKEN" not in os.environ


def read(method=None):
    req = json.loads(input())
    if method:
        assert req["method"] == method
    return req


def send(**fields):
    print(json.dumps(fields), flush=True)


def notify(method, **params):
    send(method=method, params={**context, **params})


def callback(method, identifier, **params):
    send(id=identifier, method=method, params={**context, **params})
    response = read()
    assert response["id"] == identifier
    return response.get("result", response.get("error"))


def answer(command, result):
    send(id=command["id"], result=result)


def item_event(phase, **item):
    notify("item/" + phase, item=item)


def tokens(last, total):
    def usage(x):
        return dict(inputTokens=x, cachedInputTokens=x//2, outputTokens=x//2,
                    reasoningOutputTokens=0, totalTokens=x+x//2)
    notify("thread/tokenUsage/updated", tokenUsage=dict(last=usage(last), total=usage(total)))


hello = read("initialize")
assert hello["params"]["clientInfo"]["name"] == "aster"
answer(hello, dict(userAgent="offline"))
read("initialized")
thread = read()
settings = thread["params"]
assert settings["sandbox"] == "read-only" and settings["approvalPolicy"] == "untrusted"
assert settings["cwd"] == os.getcwd() and settings["approvalsReviewer"] == "user"
assert settings["model"] == "fixture"
assert settings["config"]["web_search"] == "disabled"
resume = thread["method"] == "thread/resume"
if resume:
    assert settings["threadId"] == "local" and settings["excludeTurns"]
else:
    assert thread["method"] == "thread/start" and settings["ephemeral"] is False
send(method="remoteControl/status/changed", params=dict(secret="do not store"))
answer(thread, dict(thread=dict(id="local"), cwd=settings["cwd"], approvalPolicy="untrusted",
                    approvalsReviewer="user", model="effective", modelProvider="test",
                    sandbox=dict(type="readOnly", networkAccess="mismatch" in sys.argv)))
if "mismatch" in sys.argv:
    if sys.stdin.readline():
        Path("unexpected-input").touch()
    sys.exit(0)
turn = read("turn/start")
assert turn["params"]["threadId"] == "local"
text, = turn["params"]["input"]
mode = text["text"]
assert resume == (mode == "follow")
context = dict(threadId="local", turnId="turn-1")
notify("item/agentMessage/delta", itemId="a", delta="begin")
answer(turn, dict(turn=dict(id="turn-1", status="inProgress")))
notify("item/agentMessage/delta", threadId="other", itemId="a", delta="do not store")
notify("item/agentMessage/delta", turnId="other", itemId="a", delta="do not store")
notify("item/reasoning/textDelta", itemId="hidden", delta="do not store")
send(method="turn/completed", params=dict(threadId="local", turn=dict(id="other", status="completed")))
if mode == "cancel":
    cmd = read("turn/interrupt")
    assert cmd["params"] == context
    Path("interrupted").touch()
    answer(cmd, {})
    send(method="turn/completed", params=dict(threadId="local", turn=dict(id="turn-1", status="interrupted")))
    sys.exit(0)

if mode == "steer":
    frame = json.dumps(dict(method="item/agentMessage/delta", params=dict(**context, itemId="a", delta="ning")))
    sys.stdout.write(frame[:23])
    sys.stdout.flush()
    for index, outcome in enumerate(["accepted", "rejected", "unknown"]):
        cmd = read("turn/steer")
        assert cmd["params"]["threadId"] == "local" and cmd["params"]["expectedTurnId"] == "turn-1"
        assert cmd["params"]["input"][0]["text"] == outcome
        if index == 0:
            print(frame[23:], flush=True)
            answer(cmd, dict(turnId="turn-1"))
        elif index == 1:
            send(id=cmd["id"], error=dict(code=-32602, message="do not store"))
        else:
            answer(cmd, dict(turnId="different"))
    item_event("completed", id="a", type="agentMessage", text="beginning!")
    notify("turn/plan/updated", plan=[dict(step="Review", status="completed")])
    item_event("started", id="do not store", type="fileChange", status="inProgress")
    item_event("completed", id="do not store", type="fileChange", status="declined")
    tokens(4, 100)
    tokens(6, 106)
    tokens(6, 106)
elif mode == "questions":
    request = "item/tool/requestUserInput"
    base = dict(header="Project", question="Which project?", id="project", isOther=True,
                options=[dict(label="Portal", description="Start with the current project")])
    params = dict(itemId="q1", isBlocking=True, questions=[base])
    for idx, change in enumerate([dict(threadId="other"), dict(turnId="past"), dict(isBlocking=False),
                                  dict(questions=[dict(**base, isSecret=True)])]):
        assert callback(request, idx, **{**params, **change}) == {"answers": {}}
    assert callback(request, "input", **params) == {"answers": {"project": {"answers": ["new"]}}}
    assert callback(request, "input", **params) == {"answers": {}}
    assert callback(request, "next", **params) == {"answers": {}}
    item_event("completed", id="a", type="agentMessage", text="begin-reviewed")
elif mode in ("approval", "disabled", "stale"):
    command = "item/commandExecution/requestApproval"
    patch = "item/fileChange/requestApproval"
    args = dict(itemId="x", cwd=os.getcwd(), command="printf verified")
    for number, change in enumerate([dict(turnId="wrong"), dict(cwd="/"), dict(threadId="wrong"),
                                     dict(networkApprovalContext=dict(host="test.invalid")),
                                     dict(additionalPermissions=dict(fileSystem=dict(write=["/"]))) ]):
        assert callback(command, number, **{**args, **change})["decision"] == "decline"
    assert callback("item/permissions/requestApproval", "scope")["permissions"] == {}
    assert callback("unknown", "unsupported")["code"] == -32601
    item_event("started", id="x", type="commandExecution", command=args["command"], aggregatedOutput="do not store")
    if mode != "stale":
        result = callback(command, "ask", **args)
        assert result["decision"] == ("accept" if mode == "approval" else "decline")
        assert callback(command, "ask", **args)["decision"] == "decline"
    item_event("completed", id="x", type="commandExecution", status="completed", aggregatedOutput="do not store")
    assert callback(patch, 6, itemId="unknown")["decision"] == "decline"
    assert callback(patch, 7, itemId="edit", grantRoot="/")["decision"] == "decline"
    item_event("started", id="escape", type="fileChange", changes=[
        dict(path="../other", kind=dict(type="add"), diff="+denied")])
    assert callback(patch, 8, itemId="escape")["decision"] == "decline"
    for target in ["approved.txt", "refused.txt"]:
        ident = "file-" + target
        item_event("started", id=ident, type="fileChange",
                   changes=[dict(path=target, kind=dict(type="add"), diff="+new text")])
        result = callback(patch, ident, itemId=ident)
        if mode == "approval" and target == "approved.txt":
            assert result["decision"] == "accept"
            with open(target, "x") as f:
                f.write("new text")
        else:
            assert result["decision"] == "decline"
        item_event("completed", id=ident, type="fileChange", status="completed" if result["decision"]=="accept" else "declined")
        if mode == "stale":
            break
    item_event("completed", id="a", type="agentMessage", text="begin-reviewed")
else:
    assert mode == "follow"
    item_event("completed", id="a", type="agentMessage", text="begin")
    item_event("completed", id="b", type="agentMessage", text="second")
    tokens(2, 108)
send(method="turn/completed", params=dict(threadId="local", turn=dict(id="turn-1", status="completed")))

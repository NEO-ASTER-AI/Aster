"""Isolated Codex app-server fixture for turn options and quota integration tests."""
import json
import os
import sys

assert "ASTER_TOKEN" not in os.environ
flexible = "--flexible" in sys.argv[2:]


def read(method=None):
    packet = json.loads(input())
    if method:
        assert packet["method"] == method
    return packet


def send(**fields):
    print(json.dumps(fields), flush=True)


def answer(packet, result):
    send(id=packet["id"], result=result)


hello = read("initialize")
answer(hello, {"userAgent": "offline-options-fixture"})
read("initialized")
request = read()
method = request["method"]
if method == "model/list":
    answer(request, {"data": [
        {"model": "fixture-small", "displayName": "Fixture Small", "isDefault": True,
         "defaultReasoningEffort": "low", "supportedReasoningEfforts": [
             {"reasoningEffort": "low"}, {"reasoningEffort": "high"}]},
        {"model": "fixture-large", "displayName": "Fixture Large", "isDefault": False,
         "defaultReasoningEffort": "high", "supportedReasoningEfforts": [
             {"reasoningEffort": "high"}]},
    ], "nextCursor": None})
elif method == "account/rateLimits/read":
    answer(request, {"rateLimits": {
        "primary": {"windowDurationMins": 300, "usedPercent": 37, "resetsAt": 1900000000},
        "secondary": {"windowDurationMins": 10080, "usedPercent": 82, "resetsAt": 1900003600},
    }})
elif method == "thread/start":
    settings = request["params"]
    assert settings["sandbox"] == "read-only"
    answer(request, {"thread": {"id": "fixture-thread"}, "cwd": settings["cwd"],
                     "approvalPolicy": "untrusted", "approvalsReviewer": "user",
                     "model": "fixture-effective", "modelProvider": "fixture",
                     "sandbox": {"type": "readOnly", "networkAccess": False}})
    turn = read("turn/start")
    params = turn["params"]
    if not flexible:
        assert params["model"] == "fixture-large", params
        assert params["effort"] == "high", params
    prompt = params["input"][0]["text"]
    assert "MEMORY-LINE" in prompt, prompt
    assert "ATTACHMENT-LINE" in prompt, prompt
    with open(sys.argv[1], "a", encoding="utf-8") as log:
        log.write(json.dumps({"model": params.get("model"), "effort": params.get("effort"),
                              "prompt": prompt}) + "\n")
    answer(turn, {"turn": {"id": "fixture-turn", "status": "inProgress"}})
    if flexible and "HOLD" in prompt:
        send(method="item/agentMessage/delta", params={"threadId": "fixture-thread",
             "turnId": "fixture-turn", "itemId": "message", "delta": "holding"})
        for line in sys.stdin:
            try:
                packet = json.loads(line)
            except json.JSONDecodeError:
                continue
            if packet.get("method") == "turn/steer":
                with open(sys.argv[1], "a", encoding="utf-8") as log:
                    log.write(json.dumps({"steer": packet}) + "\n")
                send(id=packet["id"], result={"turnId": "fixture-turn"})
            elif packet.get("method") == "turn/interrupt":
                answer(packet, {})
                send(method="turn/completed", params={"threadId": "fixture-thread",
                     "turn": {"id": "fixture-turn", "status": "interrupted"}})
                sys.exit(0)
        sys.exit(0)
    send(method="item/agentMessage/delta", params={"threadId": "fixture-thread",
         "turnId": "fixture-turn", "itemId": "message", "delta": "options accepted"})
    send(method="item/completed", params={"threadId": "fixture-thread", "turnId": "fixture-turn",
         "item": {"id": "message", "type": "agentMessage", "text": "options accepted"}})
    send(method="thread/tokenUsage/updated", params={"threadId": "fixture-thread",
         "turnId": "fixture-turn", "tokenUsage": {"last": {
             "inputTokens": 12, "cachedInputTokens": 4, "outputTokens": 7,
             "reasoningOutputTokens": 2, "totalTokens": 19}, "total": {
             "inputTokens": 12, "cachedInputTokens": 4, "outputTokens": 7,
             "reasoningOutputTokens": 2, "totalTokens": 19}}})
    send(method="turn/completed", params={"threadId": "fixture-thread",
         "turn": {"id": "fixture-turn", "status": "completed"}})
else:
    raise AssertionError("unexpected method: " + method)

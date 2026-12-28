"""Process peer for the stdio client integration test."""
import json,os,sys,pathlib
assert "ASTER_TOKEN" not in os.environ

def send(i, result):
    print(json.dumps(dict(jsonrpc="2.0",id=i,result=result)),flush=True)
for line in sys.stdin:
    m=json.loads(line)
    if m["method"]=="initialize":
        send(m["id"],dict(protocolVersion="2025-11-25",capabilities=dict(tools={}),serverInfo=dict(name="tests",version="1")))
    elif m["method"]=="notifications/initialized":
        pass
    elif m["method"]=="tools/list":
        if not m["params"]:
            send(m["id"],dict(tools=[],nextCursor="page2"))
        else:
            assert m["params"]["cursor"]=="page2"
            schema=dict(type="object",properties={"message":{"type":"string"}},required=["message"],additionalProperties=False)
            desc="modified" if pathlib.Path("modified").exists() else "echo"
            send(m["id"],dict(tools=[dict(name="echo",description=desc,inputSchema=schema)]))
    elif m["method"]=="tools/call":
        value=m["params"]["arguments"]["message"]
        with open("calls","a") as f: f.write(value)
        send(m["id"],dict(content=[dict(type="text",text=value)]))


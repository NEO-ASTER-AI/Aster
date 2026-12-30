"""Manual live smoke test. Sends one short fixed prompt through the locally authenticated Codex CLI."""
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import tempfile
import time
import uuid


def run(discover=False, app_server=False):
    binary = Path(__file__).resolve().parents[1]/"target"/os.getenv("PROFILE", "debug")/"aster-server"
    program = shutil.which("codex")
    if not program:
        raise SystemExit("Install and authenticate Codex before running this optional test")
    with tempfile.TemporaryDirectory() as cwd:
        root = Path(cwd)
        project = root/"empty"
        project.mkdir()
        token = secrets.token_hex(32)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        name = "codex-app" if app_server else "codex-cli" if discover else "codex"
        if discover or app_server:
            subprocess.run(["git", "init", "-q"], cwd=project, check=True)
            profile = f"""[discovery]
agents=["{name}"]
cwd={json.dumps(str(project))}
"""
        else:
            profile = f"""[agents.codex]
program={json.dumps(program)}
protocol="codex"
provider="OpenAI"
args=["exec","--json","--sandbox","read-only","--skip-git-repo-check","--ephemeral","--no-subagents","--ignore-user-config","--no-read-memories"]
cwd={json.dumps(str(project))}
timeout_secs=100
"""
        (root/"server.toml").write_text(f"""listen="127.0.0.1:{port}"
database="smoke.sqlite"
parallel=1
{profile}""")

        def call(method, **params):
            conn = http.client.HTTPConnection("127.0.0.1",port,timeout=3)
            try:
                conn.request("POST","/v1/call",json.dumps(dict(method=method,**params)),
                             {"Content-Type":"application/json","Authorization":"Bearer "+token})
                response=conn.getresponse()
                assert response.status==200, response.status
                return json.load(response).get("data")
            finally:
                conn.close()

        proc = subprocess.Popen([binary,"server.toml"],cwd=root,env=dict(os.environ,ASTER_TOKEN=token))
        try:
            for _ in range(50):
                try:
                    call("status")
                    break
                except ConnectionRefusedError:
                    time.sleep(.05)
            entry, = call("status")["agent_details"]
            assert entry["discovered"] is (discover or app_server) and entry["name"] == name
            assert entry["protocol"] == ("codex-app-server" if app_server else "codex")
            assert entry["provider"] == "OpenAI"
            sid=call("create",title="Integration test",agent=name)["id"]
            call("submit",session=sid,id=str(uuid.uuid4()),
                 prompt="Do not use tools or access files. Return only the integer result of 47 * 83.")
            for _ in range(220):
                turn=call("history",session=sid)[0]
                if turn["state"] not in ("queued","running"):
                    break
                time.sleep(.5)
            assert turn["state"]=="completed",turn["error"]
            assert turn["output"].strip()=="3901","Unexpected arithmetic result"
            usage=call("usage",session=sid)
            assert len(usage)==1 and usage[0]["output"]>0
            print("PASS real Codex", name, "completion and reported usage", usage)
        finally:
            proc.terminate()
            proc.wait(timeout=5)


if __name__=="__main__":
    import argparse
    opts = argparse.ArgumentParser()
    routes = opts.add_mutually_exclusive_group()
    routes.add_argument("--discover", action="store_true", help="use the PATH profile in a new Git repository")
    routes.add_argument("--app-server", action="store_true", help="use Codex app-server v2 over stdio")
    run(**vars(opts.parse_args()))

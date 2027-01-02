"""X11 visual checks using a private Xvfb display, real Server, Git and text CLI.
Run under xvfb-run -a -s '-screen 0 1440x960x24'. Snapshots go in target/screens.
"""
import ctypes as c
import http.client
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import uuid
from PIL import ImageChops, ImageGrab

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(os.environ.get("ASTER_BIN_DIR") or (ROOT / "target" / os.getenv("PROFILE", "debug")))
SHOTS = ROOT / "target" / "screens"
SHOTS.mkdir(exist_ok=True)

# Theme palette tokens for pixel probes; use bounded RGB distance for font AA.
C_ACCENT = (0, 96, 226)
C_DANGER = (172, 59, 45)
C_SUCCESS = (46, 117, 80)
C_WARNING = (147, 102, 0)
C_BORDER = (240, 240, 240)
C_MUTED = (244, 244, 245)
C_DESK = (248, 248, 248)


def rgb_close(a, b, tol=10):
    return all(abs(x - y) <= tol for x, y in zip(a[:3], b[:3]))


def run(root):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1",0))
        port=sock.getsockname()[1]
    token=secrets.token_hex(32)
    env=dict(os.environ, ASTER_TOKEN=token, ASTER_URL=f"http://127.0.0.1:{port}",
             ASTER_SETTINGS=str(root/"prefs.toml"), XDG_SESSION_TYPE="x11")
    for key in ("WAYLAND_DISPLAY","WAYLAND_SOCKET","ASTER_IDENTITY","ASTER_CA"):
        env.pop(key,None)
    project=root/"workspace"
    project.mkdir()
    subprocess.run(["git","init","-q"],cwd=project,check=True)
    for file in ("README.md","Cargo.toml","rust-toolchain.toml"):
        shutil.copy(ROOT/file,project/file)
    subprocess.run(["git","add","."],cwd=project,check=True)
    (root/"info.sh").write_text("""cat > "$(dirname "$0")/cli-input"
printf '### Rust 工具链\\n\\n'
printf '%s\\n' '- **Rust**'
rustc --version
printf '%s\\n' '- **Cargo**'
cargo --version
printf '\\n### 当前仓库\\n\\n'
printf '%s\\n' '```shell'
git status --short --branch
printf '%s\\n' '```'
""")
    # The text adapter delivers the entire prompt on stdin before reading the result.
    # uname alone may close its pipe before that write on fast runners.
    (root/"kernel.sh").write_text("cat >/dev/null && exec uname -sr\n")
    (root/"server.toml").write_text(f"""listen="127.0.0.1:{port}"
database="state.sqlite"
parallel=2
[[skills]]
name="环境审查"
version=1
description="检查当前项目工具链与版本控制状态"
instructions="检查开发环境并汇总结果。{{{{input}}}}"
[agents.local]
program="/bin/sh"
args=["{root}/info.sh"]
cwd="{project}"
protocol="text"
timeout_secs=10
[access.local]
read_files=true
write_files=true
git=true
git_write=true
shell="/bin/sh"
[agents.kernel]
program="/bin/sh"
args=["{root}/kernel.sh"]
cwd="{project}"
protocol="text"
timeout_secs=10
""")
    if "--workbench" in sys.argv or "--access" in sys.argv:
        config = root/"server.toml"
        config.write_text("allow_project_registration=true\nmanaged_project_access=true\n"+config.read_text())
        (root/"integrated").mkdir()
    if "--access" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.pi_mode]
program="/usr/bin/python3"
args=["{ROOT}/tests/pi_rpc.py"]
cwd="{project}"
protocol="pi-rpc"
provider="fixture"
model="fixture-model"
timeout_secs=20
[access.pi_mode]
read_files=true
write_files=true
agent_patches=true
agent_commands=true
""")
    env["ASTER_PLUGIN_DIR"]=str(root/"plugins")
    if "--models" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.options]
program="{sys.executable}"
args=["{ROOT}/tests/codex_app_options.py","{root}/options.jsonl"]
cwd="{project}"
protocol="codex-app-server"
provider="fixture"
model="fixture-small"
model_allowlist=["fixture-small","fixture-large"]
reasoning_efforts=["low","high"]
timeout_secs=35
""")
    if "--side-command" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.sideoptions]
program="{sys.executable}"
args=["{ROOT}/tests/codex_app_options.py","{root}/side-options.jsonl","--flexible"]
cwd="{project}"
protocol="codex-app-server"
provider="fixture"
model="fixture-small"
model_allowlist=["fixture-small","fixture-large"]
reasoning_efforts=["low","high"]
timeout_secs=90
[access.sideoptions]
read_files=true
write_files=true
git=true
git_write=true
shell="/bin/sh"
""")
    if "--side-rebind" in sys.argv:
        with (root/"server.toml").open("a") as config:
            for name, model in [("sideold","fixture-small"),("sidepnew","fixture-large")]:
                config.write(f"""
[agents.{name}]
program="{sys.executable}"
args=["{ROOT}/tests/codex_app_options.py","{root}/side-rebind.jsonl","--flexible"]
cwd="{project}"
protocol="codex-app-server"
provider="fixture"
model="{model}"
model_allowlist=["fixture-small","fixture-large"]
reasoning_efforts=["low","high"]
timeout_secs=90
[access.{name}]
read_files=true
write_files=true
git=true
git_write=true
shell="/bin/sh"
""")
    if "--projects" in sys.argv:
        checkout = root / "review"
        checkout.mkdir()
        subprocess.run(["git", "init", "-q"], cwd=checkout, check=True)
        (checkout / "project-marker.txt").write_text("Review checkout")
        with (root / "server.toml").open("a") as config:
            config.write(f"""
[projects.review]
title="Review API"
cwd="{checkout}"
agents=["local"]
""")
    if "--git-push" in sys.argv:
        subprocess.run(["git", "config", "user.name", "Aster Test"], cwd=project, check=True)
        subprocess.run(["git", "config", "user.email", "test@example.invalid"], cwd=project, check=True)
        subprocess.run(["git", "commit", "-q", "-m", "Initial commit"], cwd=project, check=True)
        bare = root / "remote.git"
        subprocess.run(["git", "init", "-q", "--bare", str(bare)], check=True)
        subprocess.run(["git", "remote", "add", "origin", str(bare)], cwd=project, check=True)
        branch = subprocess.check_output(["git", "symbolic-ref", "--quiet", "--short", "HEAD"], cwd=project).decode().strip()
        subprocess.run(["git", "config", f"branch.{branch}.remote", "origin"], cwd=project, check=True)
        subprocess.run(["git", "config", f"branch.{branch}.merge", f"refs/heads/{branch}"], cwd=project, check=True)
    if "--inbox-actions" in sys.argv:
        (root/"inbox-fail.sh").write_text("cat >/dev/null\nexit 1\n")
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.broken]
program="/bin/sh"
args=["{root}/inbox-fail.sh"]
cwd="{project}"
protocol="text"
timeout_secs=10
""")
    if "--questions" in sys.argv or "--progress" in sys.argv or "--inbox-actions" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.editor]
program="{sys.executable}"
args=["{ROOT}/tests/acp_questions.py"]
cwd="{project}"
protocol="acp"
timeout_secs=160
""")
    if "--steer" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.steer]
program="{sys.executable}"
args=["{ROOT}/tests/acp_steering.py"]
cwd="{project}"
protocol="acp"
timeout_secs=90
""")
    if "--agents" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.acp]
program="{sys.executable}"
args=["{ROOT}/tests/acp.py"]
cwd="{project}"
protocol="acp"
timeout_secs=35
""")
    if "--board" in sys.argv:
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.structured]
timeout_secs=15
program="{sys.executable}"
args=["{ROOT}/tests/agent_events.py","claude"]
protocol="claude"
provider="fixture"
env={{TEST_CONFIG="configured"}}
cwd="{project}"
""")
    if "--overview-actions" in sys.argv:
        (root/"overview.sh").write_text("""prompt=$(cat)
case "$prompt" in
  *idle*) printf 'idle complete\\n' ;;
  *hold*) printf 'holding\\n'; sleep 60 ;;
  *) printf 'overview done\\n' ;;
esac
""")
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.overview]
program="/bin/sh"
args=["{root}/overview.sh"]
cwd="{project}"
protocol="text"
timeout_secs=60
""")
    remote = None
    if "--browser" in sys.argv:
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        import threading

        class Preview(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                self.server.paths.append(self.path)
                html = b"""<!doctype html><meta charset="utf-8"><title>Workbench preview</title>
                <body style="background:#c2ebda;margin:0;padding:18px;font:18px sans-serif">
                <h3>Aster Browser</h3>
                <input placeholder="Write here" style="height:44px;width:85%"
                 oninput="fetch('/value/'+encodeURIComponent(this.value))">
                <p><a href="/next">Open next page</a></p></body>"""
                self.send_response(200)
                self.send_header("Content-Type", "text/html")
                self.send_header("Content-Length", str(len(html)))
                self.end_headers()
                self.wfile.write(html)

        with (root/"server.toml").open("a") as config:
            config.write(f"""
[agents.vision]
program="{sys.executable}"
args=["{ROOT}/tests/agent_events.py","browser"]
cwd="{project}"
protocol="acp"
timeout_secs=35
""")
        remote = ThreadingHTTPServer(("127.0.0.1",0), Preview)
        remote.paths = []
        preview_url = f"127.0.0.1:{remote.server_port}"
        threading.Thread(target=remote.serve_forever,daemon=True).start()
    if "--tools" in sys.argv:
        import threading
        from mcp_http import Mcp, certificates
        from http.server import ThreadingHTTPServer
        remote = ThreadingHTTPServer(("127.0.0.1",0), Mcp)
        remote.socket = certificates(root).wrap_socket(remote.socket, server_side=True)
        remote.sessions, remote.calls = set(), []
        remote.read_only, remote.redirected = True, False
        remote.key = secrets.token_hex(24)
        (root/"access").write_text(remote.key)
        (root/"access").chmod(0o600)
        threading.Thread(target=remote.serve_forever,daemon=True).start()
        with (root/"server.toml").open("a") as config:
            config.write(f"""
[mcp.review]
url="https://127.0.0.1:{remote.server_port}/modern"
ca_file="{root}/test.pem"
bearer_file="{root}/access"
protocol="2026-07-28"
[mcp.workspace]
program="{sys.executable}"
args=["{ROOT}/tests/mcp.py"]
cwd="{root}"
""")
    managed="--providers" in sys.argv
    harness="--harness" in sys.argv
    bundled=managed or harness
    server=None
    app=None
    if bundled:
        for key in ("ASTER_URL","ASTER_TOKEN"):
            env.pop(key,None)
        directory=root/"host"
        directory.mkdir(mode=0o700)
        (directory/"host.token").write_text(token)
        (directory/"host.token").chmod(0o600)
        if harness:
            bin_dir=root/"harness-bin"
            bin_dir.mkdir()
            pi=bin_dir/"pi"
            pi.write_text(f"""#!/bin/sh
if [ "$1" = "--version" ]; then printf '1.12.0\\n'; exit 0; fi
exec {sys.executable} {ROOT}/tests/pi_rpc.py "$@"
""")
            pi.chmod(0o755)
            home=root/"harness-home"
            home.mkdir()
            env.update(ASTER_DATA_DIR=str(directory),PATH=str(bin_dir),HOME=str(home),PI_RPC_SCENARIO="stream")
            (directory/"host.toml").write_text(f"""listen="127.0.0.1:{port}"
database="{root}/host.sqlite"
parallel=2
[discovery]
cwd="{project}"
agents=["pi","claude-cli"]
""")
        else:
            env.update(ASTER_DATA_DIR=str(directory),HOME=str(root))
            (directory/"host.toml").write_text(f'listen="127.0.0.1:{port}"\ndatabase="{root}/host.sqlite"\nparallel=2\n')
    if managed:
        import threading
        from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
        class LocalService(BaseHTTPRequestHandler):
            def log_message(self,*args): pass
            def do_GET(self):
                assert self.path in ("/v1/models","/alt/v1/models"),self.path
                self.server.queries+=1
                self.server.paths.append(self.path)
                data=json.dumps({"data":[{"id":"local-one"},{"id":"local-alt"}]}).encode()
                self.send_response(200)
                self.send_header("Content-Type","application/json")
                self.end_headers()
                self.wfile.write(data)
            def do_POST(self):
                assert self.path in ("/v1/chat/completions","/alt/v1/chat/completions"),self.path
                data=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                self.server.calls.append(data)
                self.server.paths.append(self.path)
                self.server.auths.append(self.headers.get("Authorization"))
                self.send_response(200)
                self.send_header("Content-Type","text/event-stream")
                self.end_headers()
                for part in ("local ", "reply"):
                    text={"choices":[{"index":0,"delta":{"content":part}}]}
                    self.wfile.write(("data: "+json.dumps(text)+"\n\n").encode())
                end={"choices":[],"usage":{"prompt_tokens":8,"completion_tokens":2,"total_tokens":10}}
                self.wfile.write(("data: "+json.dumps(end)+"\n\ndata: [DONE]\n\n").encode())
        remote=ThreadingHTTPServer(("127.0.0.1",0),LocalService)
        remote.queries=0
        remote.calls=[]
        remote.paths=[]
        remote.auths=[]
        threading.Thread(target=remote.serve_forever,daemon=True).start()
        preview_url=f"http://127.0.0.1:{remote.server_port}/v1"
    if bundled:
        app=subprocess.Popen([BIN/"aster-desktop"],cwd=root,env=env)
    else:
        server=subprocess.Popen([BIN/"aster-server","server.toml"],cwd=root,env=env)
    sshd=None
    def call(method,**params):
        conn=http.client.HTTPConnection("127.0.0.1",port,timeout=4)
        try:
            conn.request("POST","/v1/call",json.dumps(dict(method=method,**params)),
                         {"Content-Type":"application/json","Authorization":"Bearer "+token})
            response=conn.getresponse()
            assert response.status==200,(response.status,method)
            return json.load(response).get("data")
        finally:
            conn.close()

    try:
        for _ in range(80):
            try:
                call("status")
                break
            except ConnectionRefusedError:
                time.sleep(.04)
        if "--harness" in sys.argv:
            status=call("status")
            assert status["agents"]==["pi"],status["agents"]
            harnesses={item["id"]:item for item in status["harnesses"]}
            assert len(harnesses)==7,harnesses
            pi_info=harnesses["pi"]
            assert pi_info["label"]=="Pi",pi_info
            assert pi_info["protocol"]=="pi-rpc" and pi_info["provider"]=="Pi",pi_info
            assert pi_info["supported"] and pi_info["installed"],pi_info
            assert pi_info["version"]=="1.12.0",pi_info
            assert pi_info["path"]==str(pi.resolve()),(pi_info["path"],pi.resolve())
            assert "RPC" in pi_info["install_hint"] and "基础文本" not in pi_info["install_hint"],pi_info
            assert {name for name,item in harnesses.items() if item["installed"]}=={"pi"},harnesses
            for name,item in harnesses.items():
                if name=="pi":
                    continue
                assert not item["installed"] and item["version"]=="" and item["path"]=="",item
            pi_agent=next(item for item in status["agent_details"] if item["name"]=="pi")
            assert pi_agent["discovered"] and pi_agent["protocol"]=="pi-rpc" and pi_agent["provider"]=="Pi",pi_agent
            assert "claude-cli" not in status["agents"],status["agents"]
            pi_sid=call("create",agent="pi",title="Pi RPC 检查")["id"]
            pi_prompt="Pi RPC 验证"
            call("submit",session=pi_sid,prompt=pi_prompt,id=str(uuid.uuid4()))
            for _ in range(120):
                pi_history=call("history",session=pi_sid)
                if pi_history and pi_history[0]["state"] in ("completed","failed"):
                    break
                time.sleep(.08)
            assert pi_history and pi_history[0]["state"]=="completed",pi_history
            assert pi_history[0]["output"]=="First line\nSecond",pi_history[0]
            assert "private-thinking" not in pi_history[0]["output"]
        if not bundled and not os.getenv("ASTER_EMPTY_TEST") and "--first-memory" not in sys.argv and "--overview-actions" not in sys.argv and "--stash" not in sys.argv and "--inbox-actions" not in sys.argv and "--inbox-later" not in sys.argv:
            for agent,title,prompt in [("kernel","内核版本","查询当前操作系统与内核版本。"),
                                       ("local","检查开发环境","检查 Rust 工具链版本和工作区状态，列出当前暂存的文件。")]:
                sid=call("create",agent=agent,title=title)["id"]
                call("submit",session=sid,prompt=prompt,id=str(uuid.uuid4()))
                for _ in range(80):
                    turn=call("history",session=sid)[0]
                    if turn["state"]=="completed":
                        break
                    time.sleep(.08)
                assert turn["state"]=="completed",turn["error"]
        if "--first-memory" in sys.argv:
            note=call("draft_memory",agent="local",action=dict(op="save",scope="host",
                title="首次会话记忆 fm-alpha",text="按工具链、版本控制的顺序检查 fm-alpha-context。"))
            call("draft_memory",agent="local",action=dict(op="save",scope="host",
                title="其他记录 fm-beta",text="不应引用 fm-beta-context。"))
            assert call("sessions")==[]
        if "--stash" in sys.argv:
            stash_note=call("draft_memory",agent="local",action=dict(op="save",scope="host",
                title="暂存记忆 stash-memory",text="暂存上下文 stash-host-context。"))
            assert call("sessions")==[]
        if "--inbox-actions" in sys.argv:
            def inbox_task(session,prompt):
                task_id=str(uuid.uuid4())
                call("submit",session=session,prompt=prompt,id=task_id)
                for _ in range(120):
                    items=call("history",session=session)
                    if items and items[-1]["id"]==task_id and items[-1]["state"]=="completed":
                        return items[-1]
                    time.sleep(.05)
                raise AssertionError("inbox baseline task did not complete")
            new_sid=call("create",agent="kernel",title="未读基线")["id"]
            inbox_task(new_sid,"未读基线查询")
            seen_sid=call("create",agent="kernel",title="已读基线")["id"]
            inbox_task(seen_sid,"已读基线查询")
            failed_sid=call("create",agent="broken",title="失败基线")["id"]
            failed_task=str(uuid.uuid4())
            call("submit",session=failed_sid,prompt="fail",id=failed_task)
            for _ in range(120):
                failed_history=call("history",session=failed_sid)
                if failed_history and failed_history[0]["state"]=="failed":
                    break
                time.sleep(.05)
            assert failed_history[0]["state"]=="failed",failed_history
            approval_sid=call("create",agent="local",title="文件审批基线")["id"]
            inbox_approval=call("workspace",session=approval_sid,action=dict(
                op="create_file",path="inbox-approved.md",content="approved through inbox\n"))
            assert not (project/"inbox-approved.md").exists()
            workflow_sid=call("create",agent="kernel",title="工作流提问基线")["id"]
            flow=call("workflow",action=dict(op="save",workflow=dict(
                id=str(uuid.uuid4()),name="收件箱检查清单",nodes=[dict(key="scope",
                step=dict(type="question",question="本次检查应包含哪些模块？"))])))
            workflow_run=call("workflow",action=dict(op="start",session=workflow_sid,
                id=flow["id"],input="",request_id=str(uuid.uuid4())))
            for _ in range(100):
                details=call("workflow",action=dict(op="inspect",run=workflow_run["id"]))
                if details["run"]["state"]=="question":
                    break
                time.sleep(.05)
            assert details["run"]["state"]=="question",details
            question_sid=call("create",agent="editor",title="结构化提问基线")["id"]
            question_task=str(uuid.uuid4())
            call("submit",session=question_sid,prompt="检查文档和最近的改动，准备发布说明。",id=question_task)
            for _ in range(120):
                question_history=call("history",session=question_sid)
                if question_history and question_history[0].get("questions"):
                    break
                time.sleep(.05)
            assert question_history[0]["questions"][0]["state"]=="pending",question_history
            main_sid=call("create",agent="kernel",title="主会话基线")["id"]
            inbox_task(main_sid,"主会话基线查询")
            inbox_initial=call("inbox")
            seen_notice=next(n for n in inbox_initial if n["session"]==seen_sid)
            call("set_notice",seq=seen_notice["seq"],seen=True)
            expected={
                "waiting":[n["kind"] for n in inbox_initial if n["waiting"]],
                "new":[n["kind"] for n in inbox_initial if not n["waiting"] and not n["seen"] and n["seq"]!=seen_notice["seq"]],
                "seen":[n["kind"] for n in inbox_initial if not n["waiting"] and (n["seen"] or n["seq"]==seen_notice["seq"])],
            }
            assert expected["waiting"]==["AgentQuestion","WorkflowQuestion","PermissionRequested"],expected
            assert sorted(expected["new"])==["TaskCompleted","TaskCompleted","TaskFailed"],expected
            assert expected["seen"]==["TaskCompleted"],expected
        if "--inbox-later" in sys.argv:
            def inbox_later_task(session,prompt):
                task_id=str(uuid.uuid4())
                call("submit",session=session,prompt=prompt,id=task_id)
                for _ in range(120):
                    items=call("history",session=session)
                    if items and items[-1]["id"]==task_id and items[-1]["state"]=="completed":
                        return items[-1]
                    time.sleep(.05)
                raise AssertionError("inbox later baseline task did not complete")
            later_sid=call("create",agent="kernel",title="稍后记录基线")["id"]
            inbox_later_task(later_sid,"稍后基线查询")
            waiting_sid=call("create",agent="kernel",title="等待稍后基线")["id"]
            later_flow=call("workflow",action=dict(op="save",workflow=dict(
                id=str(uuid.uuid4()),name="稍后等待检查清单",nodes=[dict(key="scope",
                step=dict(type="question",question="稍后处理是否仍等待回答？"))])))
            later_run=call("workflow",action=dict(op="start",session=waiting_sid,
                id=later_flow["id"],input="",request_id=str(uuid.uuid4())))
            for _ in range(100):
                details=call("workflow",action=dict(op="inspect",run=later_run["id"]))
                if details["run"]["state"]=="question":
                    break
                time.sleep(.05)
            assert details["run"]["state"]=="question",details
            for _ in range(100):
                inbox_now=call("inbox")
                waiting_notice=next((n for n in inbox_now
                    if n["session"]==waiting_sid and n["kind"]=="WorkflowQuestion"),None)
                active_notice=next((n for n in inbox_now
                    if n["session"]==later_sid and n["kind"]=="TaskCompleted"),None)
                if waiting_notice and active_notice:
                    break
                time.sleep(.05)
            assert waiting_notice and waiting_notice["waiting"],waiting_notice
            assert active_notice and not active_notice["seen"] and not active_notice["waiting"],active_notice
            call("set_notice",seq=waiting_notice["seq"],seen=True)
            assert call("later_list")==[]
        if "--models" in sys.argv:
            sid=call("create",agent="options",title="模型与额度")["id"]
        if "--side-rebind" in sys.argv:
            sid=call("create",agent="sideold",title="侧聊重绑检查")["id"]
        if "--side-command" in sys.argv:
            sid=call("create",agent="sideoptions",title="侧聊命令检查")["id"]
            main_task=str(uuid.uuid4())
            call("submit",session=sid,prompt="MEMORY-LINE ATTACHMENT-LINE HOLD",id=main_task)
            for _ in range(100):
                cards=call("board")
                main_card=next((c for c in cards if c["session"]["id"]==sid),None)
                if main_card and main_card["state"]=="running" and main_card["current_task"]==main_task:
                    break
                time.sleep(.05)
            assert main_card and main_card["state"]=="running" and main_card["current_task"]==main_task,main_card
            main_before=call("history",session=sid)
            assert len(main_before)==1 and main_before[0]["id"]==main_task,main_before
            assert cards[0]["session"]["id"]==sid,cards
            log_file=root/"side-options.jsonl"
            for _ in range(100):
                if log_file.exists() and len(log_file.read_text().splitlines())==1:
                    break
                time.sleep(.05)
            assert len(log_file.read_text().splitlines())==1
        if "--browser" in sys.argv:
            sid=call("create",agent="vision",title="本地浏览器预览")["id"]
        if "--access" in sys.argv:
            marker=root/"integrated"/"marker.md"
            marker.write_text("project-local")
            call("register_project",id="isolated",title="授权测试",agents=["kernel","pi_mode"],
                 root=str(marker.parent))
            sid=call("create",agent="kernel",project="isolated",title="项目权限检查")["id"]
            assert "isolated" not in call("status").get("configured_projects",[])
        if "--files" in sys.argv:
            staged = call("workspace", session=sid, action=dict(
                op="create_file", path="history-check.md", content="version one\n"))
            call("decide", id=staged["id"], allow=True)
            for _ in range(80):
                if call("list_file_changes", session=sid):
                    break
                time.sleep(.1)
            assert (project/"history-check.md").read_text() == "version one\n"
            assert len(call("list_file_changes", session=sid)) == 1
        def question():
            flow=call("workflow",action=dict(op="save",workflow=dict(
                id=str(uuid.uuid4()),name="检查清单",nodes=[dict(key="scope",
                step=dict(type="question",question="本次检查应包含哪些模块？"))])))
            run=call("workflow",action=dict(op="start",session=sid,id=flow["id"],input="",request_id=str(uuid.uuid4())))
            for _ in range(60):
                board=call("board")
                if any(c.get("question_run")==run["id"] for c in board):
                    return run["id"]
                time.sleep(.08)
            raise AssertionError("workflow did not reach the question")
        def comment():
            def save(**params):
                return call("artifact",action=dict(op="save",session=sid,title="交付记录",format="markdown",**params))["artifact"]["id"]
            doc=save(expected=0,content="# 初版记录")
            save(id=doc,expected=1,content="# 更新记录")
            call("artifact",action=dict(op="comment",id=doc,version=1,anchor="L1",body="请保留初版检查结果。"))
            return doc
        def report():
            sample=call("create",agent="structured",title="协议测试")["id"]
            call("submit",session=sample,prompt="first",id=str(uuid.uuid4()))
            for _ in range(100):
                if call("history",session=sample)[0]["state"]=="completed":
                    break
                time.sleep(.08)
            result=call("usage_report",session=sample,days=7)
            assert result["rows"][0]["provider"]=="fixture"
            assert sum(d["turns"] for d in result["timeline"])==1
        if "--questions" in sys.argv or "--progress" in sys.argv:
            sid=call("create",agent="editor",title="整理项目的交付文档")["id"]
            prompt="整理工作区的最新改动，准备一份交付说明，附上测试结果。" if "--progress" in sys.argv else "检查文档和最近的改动，准备发布说明。"
            call("submit",session=sid,prompt=prompt,id=str(uuid.uuid4()))
            for _ in range(100):
                if call("history",session=sid)[0].get("questions"):
                    break
                time.sleep(.08)
            assert call("history",session=sid)[0]["questions"][0]["state"]=="pending"
        if "--steer" in sys.argv:
            sid=call("create",agent="steer",title="执行中补充指令")["id"]
            call("submit",session=sid,prompt="检查项目中待更新的文档。",id=str(uuid.uuid4()))
            for _ in range(100):
                if call("history",session=sid)[0]["steerable"]:
                    break
                time.sleep(.08)
            assert call("history",session=sid)[0]["steerable"]
        if "--overview-actions" in sys.argv:
            idle_task=str(uuid.uuid4())
            idle_sid=call("create",agent="overview",title="空闲归档检查")["id"]
            call("submit",session=idle_sid,prompt="idle",id=idle_task)
            for _ in range(100):
                idle_history=call("history",session=idle_sid)
                if idle_history and idle_history[0]["state"]=="completed":
                    break
                time.sleep(.05)
            assert idle_history[0]["state"]=="completed",idle_history
            running_sid=call("create",agent="overview",title="运行停止检查")["id"]
            running_task=str(uuid.uuid4())
            call("submit",session=running_sid,prompt="hold",id=running_task)
            for _ in range(100):
                cards=call("board")
                running_card=next((c for c in cards if c["session"]["id"]==running_sid),None)
                if running_card and running_card["state"]=="running" and running_card["current_task"]==running_task:
                    break
                time.sleep(.05)
            assert running_card and running_card["state"]=="running" and running_card["current_task"]==running_task,running_card
            queued_task=str(uuid.uuid4())
            call("submit",session=running_sid,prompt="hold-queued",id=queued_task)
            for _ in range(100):
                cards=call("board")
                running_card=next(c for c in cards if c["session"]["id"]==running_sid)
                if running_card["queued"]==1:
                    break
                time.sleep(.05)
            assert running_card["queued"]==1,running_card
            visible=[c["session"]["id"] for c in cards if not c["session"]["archived"]]
            assert visible==[running_sid,idle_sid],visible
        if "--terminal" in sys.argv:
            sid=call("create",agent="local",title="终端接续")["id"]
            terminal_id=call("workspace",session=sid,action=dict(op="open_terminal",rows=18,cols=58))
            call("workspace",session=sid,action=dict(op="input",id=terminal_id,
                 data="printf '\\033[2J\\033[Hready-to-reattach\\n'\n"))
        if os.getenv("ASTER_LOGIN_TEST"):
            env.pop("ASTER_TOKEN")
        if "--ssh" in sys.argv:
            from ssh_transport import start
            sshd=start(root,port,env)
        if not app:
            app=subprocess.Popen([BIN/"aster-desktop"],cwd=root,env=env)
        lib=c.CDLL("libX11.so.6")
        xt=c.CDLL("libXtst.so.6")
        lib.XOpenDisplay.restype=c.c_void_p
        display=c.c_void_p(lib.XOpenDisplay(None))
        assert display.value
        # A named X11 surface can still be unmapped while CPUI initializes graphics.
        # Only a viewable window is a valid XSetInputFocus destination.
        window=0
        environment={**os.environ,"LC_ALL":"C"}
        for _ in range(160):
            tree=subprocess.check_output(["xwininfo","-root","-tree"],env=environment).decode()
            for line in tree.splitlines():
                if '"Aster"' not in line:
                    continue
                identifier=line.split()[0]
                result=subprocess.run(["xwininfo","-id",identifier],capture_output=True,env=environment)
                if result.returncode==0 and b"Map State: IsViewable" in result.stdout:
                    window=int(identifier,16)
                    break
            if window:
                break
            assert app.poll() is None
            time.sleep(.08)
        assert window, "CPUI did not map its main window"
        lib.XSetInputFocus(display,c.c_ulong(window),1,c.c_ulong(0))
        lib.XMoveWindow.argtypes=[c.c_void_p,c.c_ulong,c.c_int,c.c_int]
        lib.XResizeWindow.argtypes=[c.c_void_p,c.c_ulong,c.c_uint,c.c_uint]
        lib.XMoveWindow(display,c.c_ulong(window),0,0)
        lib.XResizeWindow(display,c.c_ulong(window),1240,820)
        lib.XSync(display,0)
        width,height=1240,820
        def screenshot(name):
            time.sleep(.45)
            assert app.poll() is None
            frame=ImageGrab.grab(bbox=(0,0,width,height),xdisplay=os.environ['DISPLAY'])
            assert frame.getbbox() is not None and len(frame.getcolors(100000) or [])>50
            frame.save(SHOTS/(name+".png"))
            print("captured",name,flush=True)
        def primary_center(x, low, high, color=None):
            """Find a solid primary/danger button center by its vertical fill run."""
            from itertools import groupby
            color = C_ACCENT if color is None else color
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.35)
            for _ in range(50):
                strip=ImageGrab.grab(bbox=(x,low,x+1,high),xdisplay=os.environ["DISPLAY"])
                pos=low
                pixels=strip.convert("RGB").load()
                for rgb,run in groupby(pixels[0,i] for i in range(high-low)):
                    size=len(list(run))
                    if rgb_close(rgb,color,12) and 20<=size<=38:
                        return pos+size//2
                    pos+=size
                time.sleep(.1)
            raise AssertionError(("missing primary button",x,low,high))
        def text_field_center(x, low, high):
            # Measure the input itself. CPUI derives the preceding label heights
            # from the installed CJK font, so the y offset varies on CI.
            for _ in range(30):
                pixels=grab_rgb((x-12,low,x+13,high)).load()
                edges = []
                for y in range(high-low):
                    # Require a horizontal border run, not isolated anti-aliased
                    # label pixels that happen to share the border color.
                    if sum(1 for xx in range(25) if rgb_close(pixels[xx,y],C_BORDER,3))>=20:
                        edges.append(y)
                centers = [(a+b)//2 for a,b in zip(edges,edges[1:]) if 20<=b-a<=44]
                if centers:
                    # The first paired horizontal run is the requested field;
                    # later runs can be secret-tab container edges.
                    return low+centers[0]
                time.sleep(.1)
            raise AssertionError(("missing input",x,low,high))
        def click(x,y,button=1):
            xt.XTestFakeMotionEvent(display,0,x,y,0)
            lib.XFlush(display)
            time.sleep(.10)
            for down in (1,0):
                xt.XTestFakeButtonEvent(display,button,down,0)
                lib.XFlush(display)
                time.sleep(.07)
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.35)
        def drag(x,y,target_x,target_y):
            xt.XTestFakeMotionEvent(display,0,x,y,0)
            xt.XTestFakeButtonEvent(display,1,1,0)
            lib.XFlush(display)
            time.sleep(.12)
            for i in range(1,11):
                xt.XTestFakeMotionEvent(display,0,x+(target_x-x)*i//10,y+(target_y-y)*i//10,0)
                lib.XFlush(display)
                time.sleep(.04)
            xt.XTestFakeButtonEvent(display,1,0,0)
            lib.XFlush(display)
            time.sleep(.4)
        def scroll(x,y,clicks=5):
            xt.XTestFakeMotionEvent(display,0,x,y,0)
            lib.XFlush(display)
            button=4 if clicks<0 else 5
            for _ in range(abs(clicks)):
                for down in (1,0):
                    xt.XTestFakeButtonEvent(display,button,down,0)
                    lib.XFlush(display)
                    time.sleep(.025)
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.3)
        def key(name,command=False,shift=False,alt=False):
            """Send keys to this private Xvfb, with a real keyboard focus."""
            lib.XStringToKeysym.restype=c.c_ulong
            lib.XKeysymToKeycode.restype=c.c_ubyte
            def send(symbol,down):
                code=lib.XKeysymToKeycode(display,c.c_ulong(lib.XStringToKeysym(symbol.encode())))
                assert code, symbol
                xt.XTestFakeKeyEvent(display,code,down,0)
                lib.XFlush(display)
                time.sleep(.025)
            if command: send("Control_L",1)
            if alt: send("Alt_L",1)
            if shift: send("Shift_L",1)
            send(name,1)
            send(name,0)
            if shift: send("Shift_L",0)
            if alt: send("Alt_L",0)
            if command: send("Control_L",0)
        def type_text(value):
            symbols = {" ": "space", ".": "period", "/": "slash", "-": "minus",
                       "_": "minus", ":": "semicolon", "=": "equal", "?": "slash",
                       "&": "7", "#": "3", ",": "comma"}
            for char in value:
                key(symbols.get(char, char.lower()), shift=char.isupper() or char in "_:?&#")
            time.sleep(.2)
        time.sleep(.85)
        screenshot("desktop")
        def until(check,title):
            for _ in range(60):
                if check():
                    return
                time.sleep(.1)
            screenshot("failed-"+title)
            raise AssertionError(title)
        def grab_rgb(box=None):
            box=box or (0,0,width,height)
            return ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
        def find_until(probe,title):
            for _ in range(50):
                value=probe()
                if value:
                    return value
                time.sleep(.12)
            screenshot("failed-"+title)
            raise AssertionError(title)
        def band_centers(box,threshold=170):
            """Centers (cx, cy, text_width) of dark text rows inside a box."""
            x0,y0,x1,y1=box
            frame=grab_rgb(box)
            px=frame.load()
            bands=[]; current=[]; last=None
            for y in range(y1-y0):
                if any(max(px[x,y])<threshold for x in range(x1-x0)):
                    if current and y-last>=4:
                        bands.append((current[0],current[-1])); current=[]
                    current.append(y); last=y
                elif current:
                    bands.append((current[0],current[-1])); current=[]; last=None
            if current:
                bands.append((current[0],current[-1]))
            result=[]
            for top,bottom in bands:
                xs=[x for x in range(x1-x0) for y in range(top,bottom+1) if max(px[x,y])<threshold]
                if xs:
                    result.append((x0+(min(xs)+max(xs))//2,y0+(top+bottom)//2,max(xs)-min(xs)))
            return result
        def ocr_text(box,psm=6):
            # Text-region checks avoid guessing layout from accent/button pixels.
            image=grab_rgb(box)
            ocr_file=root/"harness-ocr.png"
            image.resize((image.width*3,image.height*3)).save(ocr_file)
            text=subprocess.check_output(
                ["tesseract",str(ocr_file),"stdout","-l","chi_sim+eng","--psm",str(psm)],
                stderr=subprocess.DEVNULL,timeout=15).decode()
            return "".join(text.split()).replace("未安装016","未安装0/6")
        def row_center(needle,box):
            image=grab_rgb(box)
            scale=3
            scaled=image.resize((image.width*scale,image.height*scale))
            ocr_file=root/"row-center-ocr.png"
            scaled.save(ocr_file)
            raw=subprocess.check_output(
                ["tesseract",str(ocr_file),"stdout","-l","chi_sim+eng","--psm","11","tsv"],
                stderr=subprocess.DEVNULL,timeout=15).decode()
            lines={}
            for row in raw.splitlines()[1:]:
                cols=row.split("\t")
                if len(cols)<12 or cols[0]!="5":
                    continue
                text="\t".join(cols[11:]).strip()
                if not text:
                    continue
                key=(cols[2],cols[3],cols[4])
                left,top,w,h=map(int,cols[6:10])
                entry=lines.setdefault(key,[left,top,left+w,top+h,""])
                entry[0]=min(entry[0],left)
                entry[1]=min(entry[1],top)
                entry[2]=max(entry[2],left+w)
                entry[3]=max(entry[3],top+h)
                entry[4]+=text
            for left,top,right,bottom,text in sorted(lines.values(),key=lambda e:e[1]):
                if needle in text.replace(" ",""):
                    return (box[0]+(left+right)//(2*scale),box[1]+(top+bottom)//(2*scale))
            return None
        def notice_row_bounds(include_snoozed=False):
            """Inbox rows from their leading icon and same-line title."""
            frame=grab_rgb()
            px=frame.load()
            icon_left,icon_right,title_left,title_right=\
                (25,55,65,260) if width<700 else (310,335,348,560)
            filter_bottom=200 if width<700 else 280
            time_left,time_right=(width-100,width-20) if width<700 else (560,625)
            groups=[]; current=[]; last=None
            for y in range(150,height-20):
                icon=any(min(px[x,y])<200 for x in range(icon_left,icon_right))
                if icon:
                    if current and y-last>2:
                        groups.append(current); current=[]
                    current.append(y); last=y
                elif current:
                    groups.append(current); current=[]; last=None
            if current:
                groups.append(current)
            # The filter glyphs also contain coloured anti-aliased pixels. Only
            # the undo banner has a solid run of the accent-coloured mail icon.
            undo_banner=(sum(1 for y in range(95,125) for x in range(300,325)
                if rgb_close(px[x,y],C_ACCENT,12))>=20
                or sum(1 for y in range(95,125) for x in range(300,325)
                if rgb_close(px[x,y],C_WARNING,12))>=5)
            bounds=[]
            for group in groups:
                if not 6<=len(group)<=24:
                    continue
                top,bottom=group[0],group[-1]
                title=sum(1 for y in range(max(0,top-3),min(height,bottom+4))
                    for x in range(title_left,title_right) if max(px[x,y])<170)
                if title>20:
                    cy=(top+bottom)//2
                    timestamp=sum(1 for y in range(max(0,top-3),min(height,bottom+4))
                        for x in range(time_left,time_right) if max(px[x,y])<170)
                    # Later rows carry a relative snooze deadline rather than
                    # a creation timestamp, and are only included by LaterList.
                    if timestamp<=5 and not include_snoozed:
                        continue
                    filter_tabs=sum(1 for y in range(max(0,top-3),min(height,bottom+4))
                        for x in range(480,550) if max(px[x,y])<170)
                    if (undo_banner and cy<190) or (filter_tabs>10 and cy<filter_bottom):
                        continue
                    bounds.append((cy-33,cy+32))
            return bounds
        def primary_button_center(box,color=C_ACCENT):
            """Center of a solid primary button (row count tolerates label glyphs)."""
            frame=grab_rgb(box)
            px=frame.load()
            rows=[y for y in range(frame.height)
                  if sum(1 for x in range(frame.width) if rgb_close(px[x,y],color,12))>=30]
            groups=[]
            for y in rows:
                if groups and y-groups[-1][-1]==1:
                    groups[-1].append(y)
                else:
                    groups.append([y])
            for group in groups:
                if 18<=len(group)<=36:
                    xs=[x for x in range(frame.width)
                        if any(rgb_close(px[x,yy],color,12) for yy in group[::3])]
                    if xs and max(xs)-min(xs)>=35:
                        return (box[0]+(min(xs)+max(xs))//2,box[1]+(group[0]+group[-1])//2)
            return None
        def outline_buttons(box,min_w=55,max_w=115):
            """Rects of outline buttons from paired border_strong top/bottom runs."""
            frame=grab_rgb(box)
            px=frame.load()
            border=(196,196,204)  # light theme border_strong (0xc4c4cc)
            runs=[]
            for y in range(frame.height):
                start=None
                for x in range(frame.width+1):
                    on=x<frame.width and (rgb_close(px[x,y],border,8)
                        or rgb_close(px[x,y],(227,227,227),3)
                        or rgb_close(px[x,y],(214,214,214),3))
                    if on and start is None:
                        start=x
                    elif not on and start is not None:
                        if min_w-20<=x-start<=max_w:
                            runs.append((y,start,x-1))
                        start=None
            buttons=[]
            for top,la,ra in runs:
                for bottom,lb,rb in runs:
                    if not 19<=bottom-top<=30:
                        continue
                    if abs(la-lb)<=3 and abs(ra-rb)<=3:
                        w=max(ra,rb)-min(la,lb)
                        if min_w<=w<=max_w:
                            rect=(box[0]+min(la,lb),box[1]+top,
                                  box[0]+max(ra,rb),box[1]+bottom)
                            if all(abs(rect[0]-b[0])>4 or abs(rect[1]-b[1])>4 for b in buttons):
                                buttons.append(rect)
            buttons.sort(key=lambda r:(r[1],r[0]))
            return buttons
        def launcher_card_center(color):
            """Center of a Kettu launcher card by its exact pastel fill.
            Right inspector defaults to 440px (main.rs inspector_width) with a
            two-column LauncherCard grid (inspector/launcher.rs backgrounds).
            """
            frame=grab_rgb((760,60,width-8,height-20))
            px=frame.load()
            pts=[(x,y) for y in range(0,frame.height,2) for x in range(0,frame.width,2)
                 if px[x,y]==color]
            if len(pts)<150:
                return None
            left,right=min(p[0] for p in pts),max(p[0] for p in pts)
            top,bottom=min(p[1] for p in pts),max(p[1] for p in pts)
            if right-left<100 or bottom-top<50:
                return None
            return (760+(left+right)//2,60+(top+bottom)//2)
        def open_tool(name,*,workspace=False,fleet=False):
            # Fleet pages omit Split and Inspector. Session permissions can add
            # a Files / Git / Terminal group before the agent and theme items.
            x=width-(140 if fleet else 200)
            y={"workflows":69,"agents":594 if workspace else 447,
               "dark":803 if workspace else 658}[name]
            click(x,22)
            click(x-100,y)
            if name=="dark":
                until(lambda:max(grab_rgb((400,400,401,401)).getpixel((0,0)))<80,"dark-theme")
        def open_card(name):
            color={"side":(251,238,244),"git":(243,239,251),"terminal":(242,240,251)}[name]
            key("j",True,True)
            click(*find_until(lambda:launcher_card_center(color),name+"-launcher-card"))
        def cite_memory():
            # New chats have an extra explanatory line above the memory cards.
            def cite():
                buttons=outline_buttons((1100,290,1190,485),min_w=40,max_w=65)
                if buttons:
                    left,top,right,bottom=buttons[0]
                    return ((left+right)//2,(top+bottom)//2)
            click(*find_until(cite,"cite-memory"))
        def first_session():
            # The optional "new agent" row moves the default folder and its sessions.
            icons=grab_rgb((18,300,35,365)).load()
            folder=next((y for y in range(65) if any(rgb_close(icons[x,y],C_ACCENT,30)
                         for x in range(17))),None)
            if folder is None:
                return None
            rows=band_centers((60,300+folder+18,164,height-65))
            return (100,rows[0][1]) if rows else None
        if managed and "--interactive" not in sys.argv:
            assert not call("status")["agents"] and remote.queries==0
            screenshot("providers-welcome")
            # First-run welcome uses the soft-primary "添加 Agent" pill.
            # The Agent entry is a separate dialog: programs only, no endpoint.
            click(*find_until(lambda:row_center("添加Agent",(280,355,450,415)),"welcome-add-agent"))
            def agent_form():
                # Include descenders in the title and keep the dialog frame out of OCR.
                title=ocr_text((380,192,520,229),7)
                if "Agent" not in title:
                    return None
                body=ocr_text((380,230,858,550))
                return (title,body) if "可执行程序" in body else None
            agent_title,agent_body=find_until(agent_form,"agent-form")
            screenshot("agent-form")
            assert "服务地址" not in agent_body and "读取模型" not in agent_body,agent_body
            key("Escape")
            time.sleep(.4)
            # The model endpoint has its own entry next to 添加 Agent.
            click(500,387)
            screenshot("provider-form")
            click(440,295)
            type_text("LocalModel")
            click(445,385)
            key("a",True)
            type_text(preview_url)
            click(560,445)
            type_text("first-fixture-key")
            # The model field is typed before reading so the service list never
            # replaces the explicit default chosen here.
            click(620,505)
            type_text("local-alt")
            click(817,445)
            until(lambda:remote.queries==1,"read-model-list")
            time.sleep(.35)
            screenshot("provider-list")
            # The service model picker sits above the model field, so the
            # primary action moved down; probe right of its label.
            click(845,primary_center(845,600,670))
            until(lambda:call("status")["agents"]==["LocalModel"],"provider-config")
            assert remote.calls==[] and call("status")["agent_details"][0]["model"]=="local-alt"
            time.sleep(.6)
            screenshot("provider-ready")
            click(508,335)
            type_text("first prompt")
            screenshot("provider-first-draft")
            key("Return",True)
            until(lambda:len(call("sessions"))==1,"provider-session")
            sid=call("sessions")[0]["id"]
            def first_chat():
                turns=call("history",session=sid)
                return turns and turns[-1]["state"]=="completed"
            until(first_chat,"provider-stream")
            first=call("history",session=sid)[0]
            assert first["prompt"]=="first prompt" and first["output"]=="local reply"
            assert len(remote.calls)==1 and remote.calls[0]["model"]=="local-alt"
            assert remote.calls[0]["messages"]==[{"role":"user","content":"first prompt"}]
            assert remote.auths[-1]=="Bearer first-fixture-key"
            screenshot("provider-connected")
            print("PASS: bundled host first-run model setup, explicit model list selection and streamed chat",flush=True)
            # Edit the local provider in the real dialog. Keeping the old key on
            # a changed address must fail and retain the form; clearing the key
            # and changing the model list then saves atomically.
            open_tool("agents")
            time.sleep(.6)
            screenshot("provider-agents")
            click(501,234)
            click(506,179)
            time.sleep(.5)
            screenshot("provider-edit")
            base_y=text_field_center(440,240,440)
            click(440,base_y)
            key("a",True)
            alt_url=f"http://127.0.0.1:{remote.server_port}/alt/v1"
            type_text(alt_url)
            screenshot("provider-edit-address")
            save_y=primary_center(780,480,800)
            queries_before=remote.queries
            click(814,save_y)
            time.sleep(.8)
            screenshot("provider-edit-error")
            assert remote.queries==queries_before
            config_file=next((directory/"providers").glob("*.json"))
            old_config=json.loads(config_file.read_text())
            assert old_config["base_url"]==preview_url and old_config["keyed"] is True,old_config
            # The dialog stayed open with the rejected form. Clear the key, edit
            # the model list and save again.
            base_y=text_field_center(440,240,440)
            click(595,base_y+62)
            time.sleep(.25)
            models_y=text_field_center(440,440,640)
            click(440,models_y)
            key("a",True)
            type_text("alt-one, alt-two")
            save_y=primary_center(780,460,790)
            click(814,save_y)
            until(lambda:call("status")["agent_details"][0]["model"]=="alt-one","provider-edit-save")
            new_config=json.loads(config_file.read_text())
            assert new_config["base_url"]==alt_url,new_config
            assert new_config["models"]==["alt-one","alt-two"],new_config
            assert new_config["keyed"] is False,new_config
            assert not list((directory/"providers").glob("*.key"))
            choices=call("turn_choices",agent="LocalModel")
            assert [item["model"] for item in choices["models"]]==["alt-one","alt-two"],choices
            screenshot("provider-edited")
            history=call("history",session=sid)
            assert len(history)==1 and history[0]["prompt"]=="first prompt" and history[0]["output"]=="local reply",history
            click(*find_until(first_session,"first-session"))
            time.sleep(.5)
            click(508,665)
            type_text("second prompt")
            key("Return",True)
            def second_chat():
                turns=call("history",session=sid)
                return len(turns)==2 and turns[-1]["state"]=="completed"
            until(second_chat,"provider-second-stream")
            turns=call("history",session=sid)
            assert turns[0]["prompt"]=="first prompt" and turns[0]["output"]=="local reply",turns
            assert turns[1]["output"]=="local reply",turns
            assert len(remote.calls)==2 and remote.calls[-1]["model"]=="alt-one",remote.calls
            assert remote.paths[-1]=="/alt/v1/chat/completions",remote.paths
            assert remote.auths[-1] is None,remote.auths
            screenshot("provider-edited-chat")
            print("PASS: bundled host provider edit, secret clear, model/address refresh and preserved history",flush=True)
        if "--plugins" in sys.argv and "--interactive" not in sys.argv:
            installed=root/"plugins"/"plugin-aster-markdown-quote.json"
            click(458,657)
            type_text("kept")
            click(52,179)
            click(480,66)
            click(336,primary_center(317,250,355))
            screenshot("plugin-review")
            assert not installed.exists()
            click(1155,primary_center(1186,246,462))
            until(installed.is_file,"plugin-install")
            assert json.loads(installed.read_text())["version"]==1
            screenshot("plugin-installed")
            click(463,305)
            type_text("hello")
            y=primary_center(1100,310,475)
            click(1144,y)
            screenshot("plugin-output")
            y=primary_center(470,y+38,y+170)
            screenshot("plugin-result")
            click(423,y)
            assert len(call("history",session=sid))==1
            screenshot("plugin-draft")
            key("Return",True)
            def done_plugin():
                items=call("history",session=sid)
                return len(items)==2 and items[-1]["state"]=="completed"
            until(done_plugin,"plugin-send")
            assert call("history",session=sid)[-1]["prompt"]=="kept\n> hello"
            click(52,179)
            click(480,66)
            click(1173,226)
            assert installed.is_file()
            screenshot("plugin-remove-review")
            point=find_until(lambda:primary_button_center((300,190,500,280),C_DANGER),
                             "plugin-remove-confirm")
            click(*point)
            until(lambda:not installed.exists(),"plugin-remove")
            print("PASS: review, install and run local WASM plugin, append draft, manual send, uninstall",flush=True)
        if "--access" in sys.argv and "--interactive" not in sys.argv:
            def mode_popover_box(point):
                return (max(0,point[0]-170),max(0,point[1]-370),min(width,point[0]+270),point[1]-4)

            # Kettu permission mode menu on a real Pi RPC agent.
            project_sid=sid
            call("create",agent="pi_mode",project="isolated",title="权限模式检查")
            mode_row=find_until(lambda:row_center("权限模式检查",(15,420,260,560)),"mode-session-row")
            click(*mode_row)
            mode_box=(410,705,780,760)
            auto_point=find_until(lambda:row_center("自动",mode_box),"auto-mode-pill")
            click(*auto_point)
            find_until(lambda:row_center("权限模式",mode_popover_box(auto_point)),"mode-menu-open")
            menu_text=ocr_text(mode_popover_box(auto_point))
            assert "接受编辑" in menu_text and "完全访问" in menu_text,("mode menu labels",menu_text)
            screenshot("permission-mode-menu")

            key("Tab",shift=True)
            find_until(lambda:row_center("计划",mode_box),"shift-tab-plan-pill")
            assert row_center("权限模式",mode_popover_box(auto_point)) is not None,"Shift+Tab keeps menu open"
            screenshot("permission-mode-shift-tab")

            key("5")
            find_until(lambda:row_center("完全访问",mode_box),"digit5-full-access-pill")
            assert row_center("权限模式",mode_popover_box(auto_point)) is None,"digit key closes menu"
            screenshot("permission-mode-full-access")
            pill_crop=grab_rgb((mode_box[0],mode_box[1],mode_box[0]+170,mode_box[3]))
            red_pixels=sum(1 for p in pill_crop.getdata() if rgb_close(p,C_DANGER,30))
            assert red_pixels>=5,("full access red pill",red_pixels)
            print("PASS: Kettu permission mode menu, Shift+Tab cycle and digit-5 full access",flush=True)

            # Project ACL management lives in project settings, not the agent mode menu.
            sid=project_sid
            project_row=find_until(lambda:row_center("项目权限检查",(15,420,260,580)),"project-session-row")
            click(*project_row)
            time.sleep(1.0)
            def open_folder_permissions():
                proj=find_until(lambda:row_center("授权测试",(10,320,270,520)),"sidebar-project-row")
                click(proj[0],proj[1],button=3)
                item=find_until(lambda:row_center("项目设置",(0,300,330,780)),
                                "project-settings-menu-item")
                click(*item)
                # Project settings opens on 通用 (blue tab at x332..474, y372..395);
                # 文件夹 is the next left-nav row directly below it at y≈412.
                general=find_until(lambda:primary_button_center((330,368,476,398)),"general-tab-blue")
                click(general[0],general[1]+29)
                time.sleep(.8)
            def click_grant_label(needle):
                # First text band below the section header is the 读取项目文件 row; click its checkbox on the left.
                bands=band_centers((525,193,760,222))
                assert bands,("grant label band missing",needle)
                click(495,bands[0][1])
            def grant():
                return call("project_access",project="isolated")["access"]
            assert not any(grant().values())
            open_folder_permissions()
            screenshot("project-authorization")
            click_grant_label("读取项目文件")
            point=find_until(lambda:primary_button_center((1100,330,1215,455)),
                             "grant-read-save")
            click(*point)
            until(lambda:grant()["read_files"],"grant-read")
            assert sum(grant().values())==1
            assert call("workspace",session=sid,action={"op":"read","path":"marker.md"})=="project-local"
            screenshot("project-allowed")
            key("Escape")
            time.sleep(.5)
            open_folder_permissions()
            click_grant_label("读取项目文件")
            point=find_until(lambda:primary_button_center((1100,330,1215,455)),
                             "revoke-read-save")
            click(*point)
            until(lambda:not grant()["read_files"],"revoke-read")
            assert "isolated" in call("status")["configured_projects"]
            assert not call("status")["project_access"]["isolated"]["files"]
            print("PASS: native project grant, read and revocation",flush=True)
        if "--files" in sys.argv and "--interactive" not in sys.argv:
            path=project/"history-check.md"
            for side,direction in [(0,"undo"),(1,"redo")]:
                # Kettu 1240x820 layout: header trailing icons are 30px apart from
                # the right; x=1117 is "更多操作". Its centered "会话操作" dialog
                # (width 512, center x=620) has full-width buttons on a 44px pitch
                # from y=253: 重命名(253) / 从这里重新编辑(297) / 文件变更历史(341).
                click(1117,22)
                time.sleep(.3)
                # "文件变更历史" is the 3rd menu item after 重命名 / 从这里重新编辑.
                # Locate its rendered label band instead of a fixed y so item additions above do not miss.
                def history_menu_item():
                    bands=[b for b in band_centers((555,205,690,650)) if abs(b[0]-620)<60]
                    bands.sort(key=lambda b:b[1])
                    for b in bands:
                        txt=ocr_text((545,b[1]-12,705,b[1]+12)).replace(" ","")
                        if "文件变更历史" in txt or (len(bands)>=3 and b is bands[2] and not txt):
                            return b[0],b[1]
                    return None
                click(*find_until(history_menu_item,"session-file-history-item"))
                screenshot("file-history-"+direction)
                # Right file-history sheet is 485px wide at an 8px edge gap
                # (x 747..1232). The single change card spans y 155..232 with its
                # restore button at (1157,209); rows load asynchronously.
                time.sleep(.35)
                click(1157,209)
                def pending():
                    return [a for a in call("approvals",session=sid) if a["state"]=="pending"]
                until(pending,"request-"+direction)
                requests=pending()
                assert len(requests)==1 and json.loads(requests[0]["details"])["direction"]==direction
                assert path.exists() == (side==0)
                assert call("list_file_changes",session=sid)[0]["side"]!=side
                # Workspace approvals render in the top thread banner with the
                # "批准一次" primary button on the bottom-right of review details.
                point=find_until(lambda:primary_button_center((1100,200,1220,420)),
                                 "approve-button-"+direction)
                screenshot("file-approval-"+direction)
                click(*point)
                until(lambda:call("list_file_changes",session=sid)[0]["side"]==side,"approve-"+direction)
                assert path.exists() == (side==1)
            assert path.read_text()=="version one\n"
            print("PASS: native file history, approved undo and redo",flush=True)
        if "--browser" in sys.argv and "--interactive" not in sys.argv:
            key("l",True,True)
            time.sleep(.5)
            click(1000,146)
            type_text(preview_url)
            key("Return")
            until(lambda: "/" in remote.paths, "browser-start")
            time.sleep(.9)
            # The browser DOM viewport starts below the two toolbar rows. Its
            # fixture input occupies x806..1133, y260..310 at 1240x820.
            click(970,285)
            type_text("test")
            until(lambda: "/value/test" in remote.paths, "browser-input")
            screenshot("browser-side")
            click(870,335)
            until(lambda: "/next" in remote.paths, "browser-link")
            time.sleep(.55)
            click(1134,112)
            time.sleep(.35)
            assert not call("history",session=sid)
            click(1190,112)
            screenshot("browser-screenshot-draft")
            click(565,663)
            type_text("preview")
            key("Return",True)
            def image_received():
                tasks=call("history",session=sid)
                return tasks and tasks[0]["state"]=="completed"
            # Screenshot capture plus the ACP round trip is the slowest step of
            # this scenario; a loaded machine needs more than the default window.
            for _ in range(240):
                if image_received():
                    break
                time.sleep(.1)
            else:
                screenshot("failed-browser-attachment")
                raise AssertionError("browser-attachment")
            task=call("history",session=sid)[0]
            assert task["output"]=="preview"
            assert len(task["files"])==1 and task["files"][0]["mime"]=="image/jpeg"
            print("PASS: isolated browser navigation, text input and explicit screenshot submission to ACP", flush=True)
        if "--models" in sys.argv and "--interactive" not in sys.argv:
            # The subprocess requires exactly the chosen model and effort.
            # It also supplies 5-hour and weekly usage windows.
            # Locate controls from the current frame so CJK font metrics and
            # the composer's stash button do not drift the clicks.
            def capture():
                return ImageGrab.grab(bbox=(0,0,width,height),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
            def popover_box():
                frame = capture()
                columns = []
                for x in range(280,1225):
                    best = 0; start = None; prev = None; best_start = None
                    for y in range(300,780):
                        if rgb_close(frame.getpixel((x,y)),C_BORDER,3):
                            if prev is None or y != prev + 1:
                                start = y
                            if y - start + 1 > best:
                                best = y - start + 1
                                best_start = start
                            prev = y
                        else:
                            prev = None
                    if best >= 80:
                        columns.append((x,best_start,best_start+best-1))
                for index,(x1,s1,e1) in enumerate(columns):
                    for x2,s2,e2 in columns[index+1:]:
                        if 150 <= x2-x1 <= 450 and abs(s1-s2) <= 3 and abs(e1-e2) <= 3:
                            ys = [y for y in range(max(0,s1-30),min(height,e1+31))
                                  for x in range(x1,x2+1)
                                  if rgb_close(frame.getpixel((x,y)),C_BORDER,3)]
                            return (x1,min(ys),x2,max(ys))
                return None
            def wait_popover():
                for _ in range(30):
                    box = popover_box()
                    if box:
                        return box
                    time.sleep(.1)
                raise AssertionError("missing popover")
            def wait_popover_closed():
                for _ in range(30):
                    if popover_box() is None:
                        return
                    time.sleep(.1)
                raise AssertionError("popover did not close")
            def text_bands(box):
                left,top,right,bottom = box
                frame = capture()
                bands = []; current = []; last = None
                for y in range(top+12,bottom-11):
                    count = sum(1 for x in range(left+16,right-15)
                                if max(frame.getpixel((x,y))) < 200)
                    if count:
                        if current and y-last >= 4:
                            bands.append(current); current = []
                        current.append(y); last = y
                if current:
                    bands.append(current)
                return [(band[0],band[-1]) for band in bands]
            def dark_clusters(box,threshold=200,gap=8):
                x0,y0,x1,y1 = box
                frame = capture()
                columns = [x for x in range(x0,x1+1)
                           if any(max(frame.getpixel((x,y))) < threshold
                                  for y in range(y0,y1+1))]
                groups = []
                for x in columns:
                    if groups and x-groups[-1][-1] <= gap:
                        groups[-1].append(x)
                    else:
                        groups.append([x])
                result = []
                for group in groups:
                    ys = [y for y in range(y0,y1+1) for x in group
                          if max(frame.getpixel((x,y))) < threshold]
                    result.append(((group[0]+group[-1])//2,
                                   (min(ys)+max(ys))//2,group[0],group[-1]))
                return result
            def composer_box():
                for _ in range(30):
                    frame = capture()
                    points = [(x,y) for y in range(520,800) for x in range(280,1225)
                              if rgb_close(frame.getpixel((x,y)),C_BORDER,3)]
                    footer_rows = [y for y in range(600,800)
                                   if sum(1 for x in range(280,1225)
                                          if frame.getpixel((x,y)) == (245,245,245)) >= 500]
                    if points and footer_rows:
                        xs = [p[0] for p in points]
                        rows = {}
                        for x,y in points:
                            rows.setdefault(y,[]).append(x)
                        lines = sorted(y for y,items in rows.items() if len(items) >= 500)
                        if lines and max(xs)-min(xs) > 600:
                            inner_bottom = footer_rows[0]
                            bottom = max(footer_rows)
                            return (min(xs),lines[0],max(xs),bottom,inner_bottom)
                    time.sleep(.1)
                screenshot("missing-composer")
                raise AssertionError("missing composer")
            def model_trigger_center():
                left,top,right,bottom,inner_bottom = composer_box()
                frame = capture()
                points = [(x,y) for y in range(inner_bottom-45,inner_bottom-8)
                          for x in range(left+10,right-44)
                          if rgb_close(frame.getpixel((x,y)),(10,89,204),12)]
                if not points:
                    raise AssertionError("missing model trigger")
                xs = [p[0] for p in points]; ys = [p[1] for p in points]
                return ((min(xs)+max(xs))//2,(min(ys)+max(ys))//2)
            def effort_trigger_center():
                left,top,right,bottom,inner_bottom = composer_box()
                clusters = dark_clusters((left+10,inner_bottom-45,
                                          right-44,inner_bottom-8))
                gaps = [(clusters[i][2]-clusters[i-1][3],i)
                        for i in range(1,len(clusters))]
                if len(gaps) < 2:
                    raise AssertionError("missing effort trigger")
                _,index = max(gaps)
                if index < 2:
                    raise AssertionError("missing effort trigger")
                return clusters[index-2][0],clusters[index-2][1]
            def input_center():
                left,top,right,bottom,inner_bottom = composer_box()
                return left+160,inner_bottom-68
            def click_reedit():
                # Single "从这里重新编辑" action lives on every turn row and in session actions.
                click(1117,22)
                time.sleep(.3)
                def reedit_menu_item():
                    bands=[b for b in band_centers((555,205,690,650)) if abs(b[0]-620)<60]
                    bands.sort(key=lambda b:b[1])
                    for b in bands:
                        txt=ocr_text((545,b[1]-12,705,b[1]+12)).replace(" ","")
                        if "从这里重新编辑" in txt:
                            return b[0],b[1]
                    return None
                click(*find_until(reedit_menu_item,"reedit-menu-item"))
            def redo_center():
                left,top,right,bottom,inner_bottom = composer_box()
                # Restored drafts expose "放回原处" on their receipt row.
                return (right-48,top+20)
            click(*model_trigger_center())
            screenshot("model-trigger")
            model_menu = wait_popover()
            screenshot("models")
            bands = text_bands(model_menu)
            # Model titles and subtitles form one dark band. The bands are
            # provider heading, search, default, Fixture Small, Fixture Large.
            if len(bands) < 5:
                raise AssertionError("missing Fixture Large item")
            # Keep the named row fixed while filtering out Fixture Small and
            # the Agent handoff choices, then click its title directly.
            type_text("Fixture Large")
            click(750,406)
            key("Escape")
            wait_popover_closed()
            time.sleep(.35)
            # Kettu keeps reasoning effort in the same model popover rather
            # than a separate composer menu. Reopen and choose High's pill.
            click(*model_trigger_center())
            effort_menu = wait_popover()
            screenshot("model-efforts")
            # Fixture Large offers only the non-default High effort, so its
            # pill is the first one after Default.
            click(724,625)
            key("Escape")
            wait_popover_closed()
            click(*input_center())
            type_text("MEMORY-LINE ATTACHMENT-LINE")
            key("Return", True)
            def completed():
                turns = call("history",session=sid)
                return len(turns)==1 and turns[0]["state"]=="completed"
            until(completed,"model-submit")
            task=call("history",session=sid)[0]
            assert task["output"]=="options accepted", task
            log = json.loads((root/"options.jsonl").read_text())
            assert log["model"]=="fixture-large" and log["effort"]=="high"
            time.sleep(.35)
            click_reedit()
            until(lambda: not call("history",session=sid),"rewind")
            assert call("rewound",session=sid)["redo"]["id"]==task["id"]
            screenshot("rewound-composer")
            click(*redo_center())
            until(completed,"redo")
            assert call("history",session=sid)[0]["id"]==task["id"]
            assert len((root/"options.jsonl").read_text().splitlines())==1
            print("PASS: native model selection, effort, quota, rewind and redo without re-execution",flush=True)
        if "--shelf" in sys.argv and "--interactive" not in sys.argv:
            click(1208,22)
            click(1088,430)
            click(1145,112)
            click(920,191)
            type_text("Shelf Notes")
            click(940,250)
            type_text("Shelf draft v1")
            click(1165,145)
            def shelf_docs():
                return call("artifact",action=dict(op="list",session=sid))
            until(lambda:len(shelf_docs())==1,"shelf-artifact-create")
            doc=shelf_docs()[0]
            assert doc["title"]=="Shelf Notes" and doc["version"]==1
            screenshot("shelf-artifact-saved")
            click(1144,139)
            click(940,250)
            key("a",True)
            type_text("Shelf draft v2")
            click(1160,139)
            until(lambda:shelf_docs()[0]["version"]==2,"shelf-artifact-edit")
            saved=call("artifact",action=dict(op="read",id=doc["id"],version=None))
            assert saved["content"]=="Shelf draft v2"
            click(1160,73)
            click(885,300)
            click(990,720)
            type_text("Side question")
            click(1164,776)
            def side_card():
                return next((card for card in call("board")
                             if card.get("parent")==sid and card.get("origin")=="side"),None)
            until(side_card,"side-session-create")
            child=side_card()["session"]["id"]
            def side_done():
                turns=call("history",session=child)
                return any(turn["prompt"]=="Side question" and turn["state"]=="completed"
                           for turn in turns)
            until(side_done,"side-session-submit")
            assert len(call("history",session=sid))==1
            screenshot("shelf-side-completed")
            print("PASS: session artifact create/edit and isolated side chat",flush=True)
        if "--side-command" in sys.argv and "--interactive" not in sys.argv:
            def main_history():
                return call("history",session=sid)
            def main_task_ids():
                return [(task["id"],task["prompt"]) for task in main_history()]
            main_ids_before=main_task_ids()
            def side_children():
                return [card for card in call("board")
                        if card.get("parent")==sid and card.get("origin")=="side"]
            def option_log():
                path=root/"side-options.jsonl"
                return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]
            def dark_pixels(box):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<100)
            def danger_pixels(box):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if rgb_close(color,C_DANGER,18))
            def model_agent_count(box):
                # Count icons in the rail below Manage Agents. The active icon
                # is blue and handoff targets are grey. Both have low red values.
                rail=grab_rgb(box).getchannel("R")
                rows=[y for y in range(rail.height)
                      if any(rail.getpixel((x,y))<160 for x in range(rail.width))]
                return int(bool(rows))+sum(b-a>10 for a,b in zip(rows,rows[1:]))
            main_editor=(285,640,765,700)
            side_editor=(785,690,1205,750)
            banner=(280,45,1200,81)
            # Open the side panel without a child so its draft shares the
            # new-side slot used by the /side command.
            open_card("side")
            time.sleep(.35)
            click(900,720)
            type_text("keep side draft")
            until(lambda: dark_pixels(side_editor)>0,"side-draft-visible")
            screenshot("side-command-draft")
            click(500,660)
            type_text("/side blocked by draft")
            until(lambda: dark_pixels(main_editor)>0,"main-draft-visible")
            screenshot("side-command-draft-ready")
            key("Return",True)
            time.sleep(.45)
            screenshot("side-command-draft-protected")
            assert danger_pixels(banner)>20,"existing side draft should show an error banner"
            assert dark_pixels(main_editor)>0,"blocked slash command must keep the main draft"
            assert dark_pixels(side_editor)>0,"existing side draft must be preserved"
            assert main_task_ids()==main_ids_before
            assert side_children()==[]
            # Clear the side draft and replace the main draft with the command.
            click(900,720)
            key("a",True)
            key("BackSpace")
            until(lambda: dark_pixels(side_editor)==0,"side-draft-cleared")
            click(500,660)
            key("a",True)
            type_text("/side MEMORY-LINE ATTACHMENT-LINE side question")
            until(lambda: dark_pixels(main_editor)>0,"main-command-typed")
            screenshot("side-command-ready")
            key("Return",True)
            def side_card():
                cards=side_children()
                return cards[0] if cards else None
            until(side_card,"side-command-child")
            child=side_card()["session"]["id"]
            def side_done():
                turns=call("history",session=child)
                return (len(turns)==1 and turns[0]["state"]=="completed"
                        and turns[0]["prompt"]=="MEMORY-LINE ATTACHMENT-LINE side question")
            until(side_done,"side-command-submit")
            assert call("history",session=child)[0]["output"]=="options accepted"
            assert side_card()["state"]=="completed",side_card()
            assert main_task_ids()==main_ids_before,"main history must not gain a task"
            assert not main_history()[0].get("steering"),main_history()[0]
            main_card=next(c for c in call("board") if c["session"]["id"]==sid)
            assert main_card["turns"]==1 and main_card["queued"]==0,main_card
            assert main_card["state"]=="running" and main_card["current_task"]==main_task,main_card
            entries=option_log()
            assert len(entries)==2,entries
            assert not any("steer" in entry for entry in entries),entries
            assert entries[0]["prompt"]=="MEMORY-LINE ATTACHMENT-LINE HOLD",entries
            assert entries[1]["prompt"]=="MEMORY-LINE ATTACHMENT-LINE side question",entries
            until(lambda: dark_pixels(main_editor)==0,"main-draft-cleared")
            time.sleep(.45)
            screenshot("side-command-completed")
            # The side model menu is visible and omits the Agent Handoff section.
            click(900,204)
            until(lambda:model_agent_count((557,265,592,387))==1,"side-model-menu")
            screenshot("side-command-model-menu")
            click(675,380)  # Fixture Large
            time.sleep(.35)
            click(900,204)
            time.sleep(.2)
            click(950,432)  # Effort selector for Fixture Large.
            click(930,497)  # High
            key("Escape")
            screenshot("side-command-options")
            click(900,720)
            type_text("MEMORY-LINE ATTACHMENT-LINE side options")
            click(1164,776)
            def side_options_done():
                turns=call("history",session=child)
                return (len(turns)==2 and turns[1]["state"]=="completed"
                        and turns[1]["prompt"]=="MEMORY-LINE ATTACHMENT-LINE side options")
            until(side_options_done,"side-command-options-submit")
            assert call("history",session=child)[1]["output"]=="options accepted"
            entries=option_log()
            assert len(entries)==3,entries
            assert not any("steer" in entry for entry in entries),entries
            assert entries[2]["model"]=="fixture-large" and entries[2]["effort"]=="high",entries
            assert entries[2]["prompt"].endswith("MEMORY-LINE ATTACHMENT-LINE side options"),entries
            assert main_task_ids()==main_ids_before,"side model send must not reach main"
            assert not main_history()[0].get("steering"),main_history()[0]
            main_card=next(c for c in call("board") if c["session"]["id"]==sid)
            assert main_card["state"]=="running" and main_card["queued"]==0,main_card
            assert main_card["turns"]==1 and main_card["current_task"]==main_task,main_card
            time.sleep(.35)
            screenshot("side-command-options-completed")
            # Compare with the main composer menu, which includes Agent Handoff.
            click(675,730)
            main_rail=(303,503,340,605)
            agents=call("status")["agents"]
            assert len(agents)>1,agents
            until(lambda:model_agent_count(main_rail)==len(agents),"main-model-menu")
            screenshot("side-command-main-menu")
            key("Escape")
            until(lambda:model_agent_count(main_rail)==0,"main-model-menu-close")
            print("PASS: /side command from running main composer, draft protection, isolated side child and side model menu",flush=True)
        if "--side-rebind" in sys.argv and "--interactive" not in sys.argv:
            def main_history():
                return call("history",session=sid)
            def side_children():
                return [card for card in call("board")
                        if card.get("parent")==sid and card.get("origin")=="side"]
            def side_card():
                cards=side_children()
                return cards[0] if cards else None
            def log_entries():
                path=root/"side-rebind.jsonl"
                return [json.loads(line) for line in path.read_text().splitlines() if line.strip()]
            def dark_pixels(box):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<100)
            def side_editor_focused():
                box=(775,680,1215,760)
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if rgb_close(color,C_ACCENT,12))>100
            def rejected(method,**params):
                try:
                    call(method,**params)
                except AssertionError:
                    return True
                return False
            def accent_center(box):
                # Locate the primary switch-back button by its accent fill rather
                # than a hard-coded x/y that drifts with layout and window size.
                for _ in range(30):
                    region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                    width,height=region.size
                    pixels=region.load()
                    points=[]
                    for y in range(0,height,2):
                        for x in range(0,width,2):
                            r,g,b=pixels[x,y]
                            if rgb_close(pixels[x,y],C_ACCENT,18):
                                points.append((x,y))
                    if len(points)>=20:
                        cx=sum(p[0] for p in points)//len(points)
                        cy=sum(p[1] for p in points)//len(points)
                        return (box[0]+cx,box[1]+cy)
                    time.sleep(.1)
                raise AssertionError("missing switch-back accent button")
            main_ids_before=[(task["id"],task["prompt"]) for task in main_history()]
            side_editor=(785,690,1205,750)
            open_card("side")
            time.sleep(.35)
            click(500,660)
            type_text("/side MEMORY-LINE ATTACHMENT-LINE first side")
            key("Return",True)
            until(side_card,"side-rebind-child")
            child=side_card()["session"]["id"]
            until(lambda: len(call("history",session=child))==1
                  and call("history",session=child)[0]["state"]=="completed","side-rebind-first")
            assert call("history",session=child)[0]["output"]=="options accepted"
            assert log_entries()[-1]["model"]=="fixture-small",log_entries()
            # Wait for the completed snapshot to enable the side editor before clicking it.
            time.sleep(.45)
            # Leave a side draft and switch Agent; history and draft survive.
            click(900,720)
            until(side_editor_focused,"side-rebind-editor-focus")
            type_text("keep side draft")
            until(lambda: dark_pixels(side_editor)>0,"side-rebind-draft")
            click(980,174)
            time.sleep(.2)
            # Agent options are kernel, local, sideold, then sidepnew.
            click(900,300)
            until(lambda: side_card()["session"]["agent"]=="sidepnew","side-rebind-switch")
            assert dark_pixels(side_editor)>0,"draft must survive Agent switch"
            assert len(call("history",session=child))==1
            assert [(task["id"],task["prompt"]) for task in main_history()]==main_ids_before
            screenshot("side-rebind-switched")
            # New submissions use the new Agent's default model.
            click(900,720)
            until(side_editor_focused,"side-rebind-switched-editor-focus")
            type_text(" MEMORY-LINE ATTACHMENT-LINE after switch")
            click(1164,776)
            until(lambda: len(call("history",session=child))==2
                  and call("history",session=child)[1]["state"]=="completed","side-rebind-new-model")
            assert log_entries()[-1]["model"]=="fixture-large",log_entries()
            assert [(task["id"],task["prompt"]) for task in main_history()]==main_ids_before
            # One-click switch back to the previous Agent.
            click(*accent_center((780,90,1225,500)))
            until(lambda: side_card()["session"]["agent"]=="sideold","side-rebind-back")
            screenshot("side-rebind-back")
            # A running side turn rejects switching with feedback and keeps the draft.
            task=str(uuid.uuid4())
            call("submit",session=child,prompt="MEMORY-LINE ATTACHMENT-LINE HOLD",id=task)
            until(lambda: side_card()["state"]=="running","side-rebind-running")
            assert rejected("set_side_agent",session=child,agent="sidepnew",expected_agent="sideold")
            time.sleep(.45)
            click(900,720)
            until(side_editor_focused,"side-rebind-running-editor-focus")
            type_text(" keep running draft")
            until(lambda: dark_pixels(side_editor)>0,"side-rebind-running-draft")
            call("cancel",id=task)
            until(lambda: side_card()["state"]=="cancelled","side-rebind-cancelled")
            screenshot("side-rebind-running-rejected")
            # Compact layout still exposes a working switch-back control.
            lib.XResizeWindow(display,window,820,620)
            width,height=820,620
            lib.XFlush(display)
            lib.XSync(display,0)
            time.sleep(.7)
            screenshot("side-rebind-compact")
            assert side_card()["session"]["agent"]=="sideold"
            # Compact layout puts the side chat at full width with the sidebar
            # hidden; scan the panel area above the composer for the accent
            # switch-back button after the resize frame has settled.
            click(*accent_center((10,70,width-10,height-140)))
            until(lambda: side_card()["session"]["agent"]=="sidepnew","side-rebind-compact-switch")
            screenshot("side-rebind-compact-switched")
            print("PASS: idle side Agent rebind, draft/history preservation, new model, switch back and running guard",flush=True)
        if "--keyboard-parity" in sys.argv and "--interactive" not in sys.argv:
            key("n",True,True)
            time.sleep(.35)
            screenshot("keyboard-unscoped-dialog")
            click(657,531)
            time.sleep(.45)
            screenshot("keyboard-home-centered")
            click(600,300)
            prompt="keyboard-unscoped"
            type_text(prompt)
            key("Return",True)
            def keyboard_created():
                sessions=call("sessions")
                item=next((s for s in sessions if s["title"]==prompt),None)
                if not item:
                    return False
                history=call("history",session=item["id"])
                return history and history[0]["state"]=="completed"
            until(keyboard_created,"keyboard-unscoped-created")
            created=next(s for s in call("sessions") if s["title"]==prompt)
            assert created.get("project") is None,created
            screenshot("keyboard-unscoped-created")
            key("o",True)
            time.sleep(.45)
            screenshot("keyboard-open-project")
            key("Escape")
            key("bracketleft",True,True)
            time.sleep(.45)
            screenshot("keyboard-previous-session")
            key("bracketright",True,True)
            time.sleep(.45)
            screenshot("keyboard-next-session")
            key("comma",True)
            time.sleep(.45)
            key("f",True)
            type_text("Alt")
            screenshot("keyboard-settings-filter")
            key("a",True)
            type_text("zzzz")
            screenshot("keyboard-settings-empty")
            key("a",True)
            key("Delete")
            print("PASS: unscoped create, project shortcut, adjacent sessions, centered home and settings search",flush=True)
            return
        if "--workbench" in sys.argv and "--interactive" not in sys.argv:
            key("n", True)
            time.sleep(.45)
            click(427,328)
            click(425,349)
            type_text(str(root/"integrated"))
            click(429,410)
            key("a",True)
            type_text("Workbench")
            screenshot("register-project")
            click(802,564)
            until(lambda: any(p["title"]=="Workbench" for p in call("status")["projects"]), "register-project")
            time.sleep(.35)
            type_text("NewProject")
            click(813,567)
            def created(title):
                return next((s for s in call("sessions") if s["title"]==title),None)
            until(lambda: created("NewProject"),"new-project-session")
            initial=created("NewProject")
            assert initial["agent"]=="local" and initial["project"]
            (root/"integrated"/"check.txt").write_text("project scoped")
            assert call("workspace",session=initial["id"],action={"op":"read","path":"check.txt"})=="project scoped"
            time.sleep(.4)
            for _ in range(8):
                key("d",True,True)
                time.sleep(.23)
            time.sleep(.75)
            screenshot("nine-panes")
            click(1011,707)
            type_text("ninth")
            key("Return",True)
            until(lambda: created("ninth"),"ninth-pane")
            linked=created("ninth")
            assert linked["project"]==initial["project"]
            assert call("history",session=initial["id"])==[]
            def ninth_done():
                items=call("history",session=linked["id"])
                return len(items)==1 and items[0]["prompt"]=="ninth" and items[0]["state"]=="completed"
            until(ninth_done,"pane-submission")
            drag(934,566,377,152)
            screenshot("reordered-panes")
            click(536,18)
            screenshot("focused-pane")
            width,height=810,584
            lib.XResizeWindow(display,window,width,height)
            lib.XFlush(display)
            screenshot("narrow-pane")
            assert len(call("sessions"))==4
            print("PASS: project registration, nine panes, focused submit and resize",flush=True)
        if "--projects" in sys.argv and "--interactive" not in sys.argv:
            click(74,92)
            screenshot("project-overview")
            # Create from the named project group, where the project is fixed
            # before opening the title editor.
            def review_add_button():
                # Review API is the only named project and has no sessions yet.
                rows=band_centers((40,320,150,height-60))
                return (248,rows[-1][1]) if rows else None
            click(*find_until(review_add_button,"review-add-button"))
            screenshot("project-dialog")
            type_text("scoped conversation")
            key("Return",True)
            def scoped_session():
                return next((item for item in call("sessions")
                             if item["title"]=="scoped conversation"),None)
            until(scoped_session,"project-session")
            session=scoped_session()
            assert session["project"]=="review" and session["agent"]=="local"
            marker=call("workspace",session=session["id"],action={"op":"read","path":"project-marker.txt"})
            assert marker=="Review checkout"
            open_card("git")
            def git_viewport():
                return ImageGrab.grab(bbox=(802,136,1170,245),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
            until(lambda: any(r < 120 and g < 140 and b < 165 for _,(r,g,b) in git_viewport().getcolors(100000)),
                  "git-initial-view")
            before=git_viewport()
            (checkout/"external-marker.txt").write_text("Outside Aster")
            until(lambda:ImageChops.difference(before,git_viewport()).getbbox(),"git-auto-update")
            screenshot("project-git-updated")
            print("PASS: project selection, scoped workspace and live external Git changes",flush=True)
        if "--git-push" in sys.argv and "--interactive" not in sys.argv:
            session=next(item["id"] for item in call("sessions") if item["agent"]=="local")
            head=subprocess.check_output(["git","rev-parse","HEAD"],cwd=project).decode().strip()
            def bare_refs():
                return subprocess.run(["git","--git-dir",str(bare),"show-ref"],
                    capture_output=True,text=True)
            assert bare_refs().returncode==1 and not bare_refs().stdout
            # Ctrl+Shift+J (ToggleInspector) opens the Kettu launcher in the right
            # 440px inspector; Git is LauncherCard #4 with fill 0xf3effb.
            open_card("git")
            # Git Status pins "申请 Git 变更" card at panel bottom (panel x 781..1207);
            # "推送当前分支" outline button sits at x 794..881, y 753..779 on 1240x820.
            def push_label():
                bands=[b for b in band_centers((788,740,884,790)) if b[2]>=40]
                return bands[0] if bands else None
            label=find_until(push_label,"git-push-button")
            push_box=(788,label[1]-16,1100,label[1]+16)
            # Git status branch line renders below the mode toolbar at y~140..165.
            top_box=(790,136,1150,168)
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.35)
            ready_row=grab_rgb(push_box)
            ready_top=grab_rgb(top_box)
            screenshot("git-push-ready")
            click(label[0],label[1])
            def pending():
                return [a for a in call("approvals",session=session)
                        if a["kind"]=="git" and a["state"]=="pending"]
            until(pending,"git-push-request")
            requests=pending()
            assert len(requests)==1
            review=requests[0]
            details=json.loads(review["details"])
            assert details["change"]=={"operation":"push"}
            assert details["head"]==head and details["branch"]==branch
            assert details["remote"]=="origin"
            assert details["upstream_ref"]==f"refs/heads/{branch}"
            assert not bare_refs().stdout
            until(lambda:ImageChops.difference(ready_row,grab_rgb(push_box)).getbbox() is not None,
                  "git-push-pending-ui")
            pending_row=grab_rgb(push_box)
            assert ImageChops.difference(ready_row,pending_row).getbbox()
            point=find_until(lambda:primary_button_center((1100,200,1220,430)),"git-push-approve")
            screenshot("git-push-pending")
            click(*point)
            def completed():
                return any(a["id"]==review["id"] and a["state"]=="completed"
                           for a in call("approvals",session=session))
            until(completed,"git-push-approval")
            refs=bare_refs()
            assert refs.returncode==0 and refs.stdout.strip()==f"{head} refs/heads/{branch}"
            assert subprocess.check_output(["git","rev-parse","HEAD"],
                cwd=project).decode().strip()==head
            def refreshed():
                if pending():
                    return False
                row=grab_rgb(push_box)
                return not ImageChops.difference(ready_row,row).getbbox()
            until(refreshed,"git-push-refresh")
            top=grab_rgb(top_box)
            assert ImageChops.difference(ready_top,top).getbbox()
            screenshot("git-push-completed")
            print("PASS: Git push approval, bare remote update and desktop refresh",flush=True)
        if "--terminal" in sys.argv and "--interactive" not in sys.argv:
            def viewport():
                return call("workspace",session=sid,action=dict(op="observe_terminal",id=terminal_id))
            until(lambda:any("ready-to-reattach" in line for line in viewport()["lines"]),
                  "terminal-fixture-screen")
            # Ctrl+Shift+J opens the launcher; Terminal is LauncherCard #0 with
            # fill 0xf2f0fb. Opening Tab::Terminal lists existing backends, so
            # the panel top row offers "新建终端" then "附加终端" outline buttons.
            open_card("terminal")
            # Terminal panel starts at x~775 in the 440px inspector: "新建终端"
            # is x 781..866 and "附加终端" is x 874..958 on the y 102..126 row.
            click(916,114)
            def terminal_has_text():
                # Terminal rows paint #101827 with #bde9df text inside inspector.
                region=grab_rgb((800,110,1230,660))
                colors=region.getcolors(maxcolors=region.width*region.height) or []
                dark=sum(count for count,color in colors if rgb_close(color,(16,24,39),3))
                text=sum(count for count,(red,green,blue) in colors
                         if 100<=red<=200 and green>=170 and blue>=165)
                return dark>5000 and text>20
            until(terminal_has_text,"terminal-reattach")
            screenshot("terminal-reattached")
            # On 1240x820, the bottom-pinned terminal controls put the size
            # selector ("保持尺寸", Size::OPTIONS[0]) at x 788..884, y 633..657,
            # directly above the two Ctrl-key rows and "输入命令" footer.
            sel=(836,645)
            click(*sel)
            screenshot("terminal-size-menu")
            # This 5-row menu opens above the selector. Probe just its label
            # column so the PTY background and Ctrl keys cannot count as options.
            choices=band_centers((sel[0]-46,sel[1]-165,sel[0]+23,sel[1]-16))
            assert len(choices)==5,choices
            click(*choices[1][:2])  # Fit
            def fitted():
                screen=viewport()
                return screen["rows"]>18 and 0<screen["cols"]<58
            until(fitted,"terminal-auto-size")
            wide=viewport()
            width,height=900,650
            lib.XResizeWindow(display,window,width,height)
            lib.XFlush(display)
            # Compact windows give the terminal all of the conversation area.
            until(lambda:viewport()["rows"]<wide["rows"] and viewport()["cols"]>wide["cols"],
                  "terminal-window-resize")
            screenshot("terminal-fitted")
            call("workspace",session=sid,action=dict(op="input",id=terminal_id,
                 data="printf 'terminal-completed\\n'; exit\n"))
            until(lambda:viewport()["closed"] and any("terminal-completed" in line for line in viewport()["lines"]),
                  "terminal-final-screen")
            screenshot("terminal-closed")
            print("PASS: terminal reattach, viewport fit and final screen",flush=True)
        if "--progress" in sys.argv and "--interactive" not in sys.argv:
            def sheet_open():
                return "执行进度" in ocr_text((770,45,920,100),7)
            screenshot("progress-active")
            # Process summary bar collapses and reopens the blue timeline rail.
            click(*find_until(lambda:row_center("运行了",(425,385,820,432)),"process-summary-bar"))
            until(lambda:row_center("搜索了",(440,420,1000,560)) is None,"rail-collapsed")
            click(*find_until(lambda:row_center("运行了",(425,385,820,432)),"process-summary-bar"))
            first_tool=find_until(lambda:row_center("搜索了",(440,420,1000,470)),"rail-expanded")
            # Icon-only row action toggles full arguments/output inline; its x is
            # anchored to the fixed window's right padding and y to the row text.
            click(1072,first_tool[1])
            until(lambda:"cmd" in ocr_text((445,452,1085,590)),"tool-detail-input")
            screenshot("progress-tool-detail")
            click(1072,first_tool[1])
            until(lambda:"cmd" not in ocr_text((445,452,1085,560)),"tool-detail-collapsed")
            # The progress detail sheet is still reachable from the task panel.
            click(width-200,22)
            click(*find_until(lambda:row_center("任务面板",(width-360,30,width-80,760)),"tasks-panel-menu"))
            summary=find_until(lambda:row_center("计划",(width-430,70,width-180,700)),"task-panel-summary")
            screenshot("progress-task-panel")
            click(width-70,summary[1])
            until(sheet_open,"plan-sheet")
            screenshot("progress-sheet")
            key("Escape")
            until(lambda: not sheet_open(),"close-plan")
            key("j",True,True)
            open_tool("dark")
            screenshot("progress-dark")
            click(1044,86)
            click(521,320)
            click(1033,758)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","finish-plan")
            progress=call("history",session=sid)[0]["progress"]
            assert len(progress["plan"])==4 and len(progress["tools"])==3
            assert all(row["state"]=="completed" for row in progress["plan"]+progress["tools"])
            assert len(progress.get("items",[]))==3
            screenshot("progress-completed")
            print("PASS: CPUI plan card, inline tool details, progress sheet, dark theme and completion")
        if "--questions" in sys.argv and "--interactive" not in sys.argv:
            click(1044,86)
            assert call("history",session=sid)[0]["questions"][0]["state"]=="pending"
            click(521,320)
            click(496,text_field_center(856,390,530))
            type_text("keep summary")
            # Returning to the thread and reopening must retain the draft.
            click(1034,91)
            click(1044,86)
            screenshot("question-form")
            open_tool("dark")
            screenshot("question-dark")
            click(1033,758)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","answer")
            task,=call("history",session=sid)
            assert task["output"]=="answer verified" and task["questions"][0]["state"]=="accepted"
            assert call("board")[0]["questions"]==0
            screenshot("question-receipt")
            print("PASS: CPUI validates, retains and submits a typed ACP answer")
        if "--steer" in sys.argv and "--interactive" not in sys.argv:
            # Composer textarea in the centered Kettu column (x~418..1092).
            click(551,665)
            type_text("include tests")
            screenshot("steering-active")
            # Explicit "补充本轮" button in the steering banner (composer/steering.rs)
            # injects into the live turn; banner button rect is x 1001..1066, y 615..638.
            # (The bottom-right send arrow queues for the next turn instead.)
            click(1034,627)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","steer")
            task,=call("history",session=sid)
            assert task["output"]=="ready+accepted" and not task["steerable"]
            receipt,=task["steering"]
            assert receipt["text"]=="include tests" and receipt["state"]=="injected"
            screenshot("steering-injected")
            print("PASS: CPUI sends an instruction during the same live ACP turn")
        if "--agents" in sys.argv and "--interactive" not in sys.argv:
            def state():
                return next(item["runtime"] for item in call("status")["agent_details"] if item["name"]=="acp")
            open_tool("agents",workspace=True)
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            edge=next(y for y in range(265,420) if shot.getpixel((574,y))!=(255,255,255))
            buttons=edge-26
            click(446,buttons)
            click(436,179)
            until(lambda: not state()["enabled"],"agent-drain")
            sid2=call("create",agent="acp",title="代理调度检查")["id"]
            for _ in range(2):
                call("submit",session=sid2,id=str(uuid.uuid4()),prompt="检查项目")
            assert state()["queued"]==2 and not state()["active"]
            # Reload the OCC-protected detail after backend-created sessions
            # and queued turns have advanced the runtime revision.
            click(330,75)
            click(500,230)
            click(900,560)
            click(900,618)
            click(1170,560)
            until(lambda: state()["concurrency"]==1,"agent-limit")
            click(436,179)
            until(lambda: state()["approvals"]==1,"agent-resume")
            assert state()["queued"]==1
            screenshot("agent-fleet")
            screenshot("agent-control")
            click(756,539)
            click(520,677)
            screenshot("agent-stop")
            assert state()["revision"]==3 and state()["approvals"]==1
            click(*find_until(lambda:primary_button_center((900,620,1220,700),C_DANGER),
                              "agent-stop-confirm"))
            until(lambda: not state()["enabled"] and not state()["active"],"agent-stop")
            assert [v["state"] for v in call("history",session=sid2)]==["cancelled","queued"]
            click(756,539)
            click(980,677)
            click(*find_until(lambda:primary_button_center((900,620,1220,700),C_DANGER),
                              "agent-restart-confirm"))
            until(lambda: state()["enabled"] and state()["approvals"]==1,"agent-restart")
            assert state()["revision"]==5 and state()["queued"]==0
            pending=call("history",session=sid2)
            call("decide",id=pending[-1]["approval"],allow=True)
            until(lambda: call("history",session=sid2)[-1]["output"]=="yes","agent-answer")
            click(230,790)
            lib.XResizeWindow(display,window,690,750)
            lib.XFlush(display)
            width,height=690,750
            screenshot("agent-compact")
            print("PASS: CPUI drain, per-agent limit, resume, confirmed stop and restart, queued ACP approval")
        if "--harness" in sys.argv and "--interactive" not in sys.argv:
            def harness_status():
                status=call("status")
                return status,{item["id"]:item for item in status["harnesses"]}
            def has_text(box,*needles,psm=6):
                text=ocr_text(box,psm)
                return all(needle in text for needle in needles)
            policy_box=(290,540,1220,570)
            policy_note="本机管理员可从npm官方源安装到Aster专用目录。仅在点击检查后联网，不修改PATH，不运行包生命周期脚本。"
            back_button=(330,75)
            rescan_button=(350,144)
            search_input=(1075,291)
            # Read titles without the separator and count, which can cause
            # Tesseract to classify a short Chinese heading as Latin text.
            installed_title=(288,164,350,197)
            uninstalled_title=(288,276,350,307)
            def dismiss_notice():
                banner=(290,45,1160,82)
                until(lambda:"已重新扫描" in ocr_text(banner,7),"harness-rescan-notice")
                click(1198,61)
                until(lambda:"已重新扫描" not in ocr_text(banner,7),"harness-rescan-notice-close")

            # The fleet page now defaults to registered agent instances, not catalog cards.
            open_tool("agents")
            until(lambda:"智能体实例" in ocr_text((290,165,600,198),7),"agents-instances-page")
            screenshot("harness-agents-instances")
            # Agent instance row opens its detail overlay; its independent session button is on the right.
            click(500,236)
            until(lambda:has_text((290,100,1220,520),"程序与配置","1.12.0","Pi"),"agent-detail-open")
            assert "返回" in ocr_text((290,58,380,92),7)
            screenshot("harness-agent-detail")
            click(*back_button)
            until(lambda:"智能体实例" in ocr_text((290,165,600,198),7),"agent-detail-back")

            # Switch to the two-group Harness catalog and verify the policy note verbatim.
            click(1170,90)
            until(lambda:"未安装" in ocr_text(uninstalled_title,7)
                  and "已安装" in ocr_text(installed_title,7),"harness-page")
            assert ocr_text(policy_box,7)==policy_note,ocr_text(policy_box,7)
            screenshot("harness-light-1240x820")

            # Installed card -> Harness detail -> Back restores the catalog.
            click(400,235)
            until(lambda:has_text((290,95,1220,740),"协议与版本","安装提示","1.12.0"),"harness-card-detail")
            scroll(1100,700,8)
            screenshot("harness-card-detail")
            assert policy_note in ocr_text((290,45,1220,810),6)
            scroll(1100,300,-12)
            click(*back_button)
            until(lambda:"未安装" in ocr_text(uninstalled_title,7),"harness-card-detail-back")

            # Uninstalled card opens its install hint page (the old modal is gone).
            click(400,355)
            until(lambda:has_text((290,95,1220,640),"安装提示","ClaudeCode","PATH","未检测"),"missing-harness-detail")
            screenshot("harness-install-detail")
            click(*back_button)
            until(lambda:"未安装" in ocr_text(uninstalled_title,7),"missing-harness-detail-back")

            # Profiles for the same product share a single card. Searching
            # uninstalled products should leave the installed group untouched.
            click(*search_input)
            type_text("claude")
            # Read the smaller match counter separately from the bold group heading.
            match_counter=(380,279,520,308)
            until(lambda:"匹配" in ocr_text(match_counter,7),"harness-search-count")
            time.sleep(.35)
            search_text=ocr_text((290,315,1220,440),6)
            assert search_text.count("ClaudeCode")==1,search_text
            assert "Codex" not in search_text and "Gemini" not in search_text,search_text
            # The installed group must stay complete and unfiltered by the
            # uninstalled search; pixel equality would be brittle against a
            # focus scroll, so assert the real content instead.
            assert "已安装" in ocr_text(installed_title,7)
            assert "Pi" in ocr_text((345,207,460,236),7)
            assert {name for name,info in harness_status()[1].items() if info["installed"]}=={"pi"}
            screenshot("harness-search")

            click(*search_input)
            key("a",True)
            type_text("no-such-harness")
            until(lambda:"匹配" in ocr_text(match_counter,7)
                  and has_text((290,310,1220,360),"没有匹配的Harness","清除搜索"),"harness-empty")
            screenshot("harness-empty")
            click(1178,330)
            until(lambda:"未安装" in ocr_text(uninstalled_title,7)
                  and "ClaudeCode" in ocr_text((300,320,740,395),6),"harness-clear-search")

            # Rescan adds a newly present harness and removes it again.
            claude=bin_dir/"claude"
            claude.write_text("""#!/bin/sh
if [ "$1" = "--version" ]; then printf '2.0.0\n'; exit 0; fi
exit 1
""")
            claude.chmod(0o755)
            click(*rescan_button)
            until(lambda: harness_status()[1]["claude-cli"]["installed"],"harness-rescan-add")
            status,harnesses=harness_status()
            claude_info=harnesses["claude-cli"]
            assert claude_info["version"]=="2.0.0",claude_info
            assert claude_info["path"]==str(claude.resolve()),claude_info
            assert "claude-cli" in status["agents"],status["agents"]
            claude_agent=next(item for item in status["agent_details"] if item["name"]=="claude-cli")
            assert claude_agent["discovered"] and claude_agent["protocol"]=="claude",claude_agent
            assert claude_agent["provider"]=="Anthropic",claude_agent
            dismiss_notice()
            until(lambda:"ClaudeCode" in ocr_text((290,160,1220,340),6),
                  "harness-installed-group-claude")
            screenshot("harness-rescan-added")

            claude.unlink()
            click(*rescan_button)
            until(lambda: not harness_status()[1]["claude-cli"]["installed"],"harness-rescan-remove")
            status,harnesses=harness_status()
            assert harnesses["claude-cli"]["version"]=="" and harnesses["claude-cli"]["path"]=="",harnesses["claude-cli"]
            assert "claude-cli" not in status["agents"],status["agents"]
            dismiss_notice()
            until(lambda:"ClaudeCode" not in ocr_text((290,160,1220,278),6),
                  "harness-installed-group-claude-removed")
            screenshot("harness-rescan-removed")

            # Removing Pi clears the discovered agent and its catalog state.
            pi_source=pi.read_text()
            pi.unlink()
            click(*rescan_button)
            until(lambda: not harness_status()[1]["pi"]["installed"],"harness-rescan-remove-pi")
            status,harnesses=harness_status()
            assert status["agents"]==[],status["agents"]
            assert harnesses["pi"]["version"]=="" and harnesses["pi"]["path"]=="",harnesses["pi"]
            dismiss_notice()
            until(lambda:"尚未检测到已安装的" in ocr_text((290,160,1000,240),6)
                  and "Pi" in ocr_text((290,300,1220,680),6),"harness-empty-installed-group")
            click(1098,90)
            until(lambda:"还没有智能体" in ocr_text((290,200,1220,420),6),"harness-empty-agent-instances")
            screenshot("harness-empty-agents")
            click(1170,90)
            until(lambda:"尚未检测到已安装的" in ocr_text((290,160,1000,240),6)
                  and "Pi" in ocr_text((290,300,1220,680),6),"harness-return-after-pi-removal")

            pi.write_text(pi_source)
            pi.chmod(0o755)
            click(*rescan_button)
            until(lambda: harness_status()[1]["pi"]["installed"],"harness-rescan-add-pi")
            status,harnesses=harness_status()
            assert status["agents"]==["pi"],status["agents"]
            assert harnesses["pi"]["version"]=="1.12.0",harnesses["pi"]
            assert harnesses["pi"]["path"]==str(pi.resolve()),harnesses["pi"]
            dismiss_notice()
            until(lambda:"1.12.0" in ocr_text((290,160,1220,300),6)
                  and "未安装" in ocr_text(uninstalled_title,7),"harness-pi-restored-ui")

            # Dark 560x700 capture on the compact Harness catalog.
            open_tool("dark",fleet=True)
            lib.XResizeWindow(display,window,560,700)
            lib.XFlush(display)
            width,height=560,700
            time.sleep(.7)
            screenshot("harness-dark-560x700")
            assert max(grab_rgb().getpixel((300,600)))<80,grab_rgb().getpixel((300,600))
            assert "Harness" in ocr_text((15,65,150,98),7)
            dark_installed=ocr_text((69,208,501,256),6)
            assert "Pi" in dark_installed and "1.12.0" in dark_installed,dark_installed
            assert "未安装" in ocr_text((15,160,540,420),6)
            print("PASS: Harness install policy and hint details, agent/Harness detail round-trips, uninstalled-only search and empty clear, Claude and Pi rescan add/remove, dark 560x700",flush=True)
        if "--board" in sys.argv and "--interactive" not in sys.argv:
            run_id=question()
            until(lambda: call("inbox")[0]["kind"]=="WorkflowQuestion","workflow-question")
            click(52,92)
            if "--direct-answer" in sys.argv:
                rows=find_until(lambda:band_centers((330,120,760,240)),"overview-question-row")
                click(1191,rows[0][1])
                items=find_until(lambda:(lambda rows:rows if len(rows)>=4 else None)(
                    band_centers((1030,180,1205,390))),"overview-question-menu")
                screenshot("overview-question-menu")
                click(items[3][0],items[3][1])  # 查看提问
                click(535,245)
                type_text("core")
                screenshot("overview-answer-ready")
                submit=find_until(lambda:primary_button_center((300,260,410,315)),
                    "overview-submit-answer")
                click(*submit)
                def completed_in_place():
                    run=call("workflow",action=dict(op="inspect",run=run_id))["run"]
                    return run["state"]=="completed" and run["output"]=="core"
                until(completed_in_place,"overview-workflow-answer")
                until(lambda: not any(c["questions"] for c in call("board")),"overview-cleared")
                screenshot("overview-answered")
                print("PASS: overview workflow answer and cleared waiting count")
                return
            # Pin from the session row's More menu in the compact overview.
            rows=find_until(lambda:band_centers((330,120,760,240)),"overview-session-rows")
            click(1191,rows[1][1])
            click(1110,rows[1][1]+90)  # 置顶会话
            until(lambda: call("board")[0]["pinned"],"pin")
            assert call("board")[0]["session"]["agent"]=="kernel"
            screenshot("session-board")
            click(230,22)
            # The narrow list column keeps the row read toggle before the
            # right-hand detail pane. The undo bar shifts the list down by
            # one row of height; select the waiting notice after that shift.
            bounds=notice_row_bounds()
            click(610,(bounds[1][0]+bounds[1][1])//2)
            until(lambda: call("inbox")[1]["seen"],"single-notice")
            assert not call("inbox")[0]["seen"] and not call("inbox")[2]["seen"]
            screenshot("notification-center")
            bounds=notice_row_bounds()
            click(420,(bounds[0][0]+bounds[0][1])//2)
            actions=find_until(lambda:outline_buttons((660,140,900,350),min_w=55,max_w=160) or None,
                "open-question-actions")
            action=actions[-1]
            click((action[0]+action[2])//2,(action[1]+action[3])//2)
            until(lambda: call("inbox")[0]["seen"],"open-question")
            screenshot("question-notice")
            click(535,245)
            type_text("core")
            screenshot("board-answer-ready")
            submit=find_until(lambda:primary_button_center((300,260,410,315)),
                "board-submit-answer")
            click(*submit)
            def answered():
                details=call("workflow",action=dict(op="inspect",run=run_id))
                return details["run"]["state"]=="completed" and details["run"]["output"]=="core"
            until(answered,"workflow-answer")
            artifact=comment()
            click(230,22)
            until(lambda: call("inbox")[0].get("reference")==artifact,"notice-reference")
            assert call("inbox")[0]["version"]==1
            screenshot("board-comment-notice")
            bounds=notice_row_bounds()
            click(420,(bounds[0][0]+bounds[0][1])//2)
            actions=find_until(lambda:outline_buttons((660,140,900,350),min_w=55,max_w=160) or None,
                "open-comment-actions")
            action=actions[-1]
            click((action[0]+action[2])//2,(action[1]+action[3])//2)
            until(lambda: call("inbox")[0]["seen"],"open-comment")
            screenshot("archive-comment")
            actions=find_until(lambda:outline_buttons((1060,280,1210,400),
                min_w=55,max_w=160) or None,"resolve-comment-button")
            action=actions[-1]
            click((action[0]+action[2])//2,(action[1]+action[3])//2)
            def resolved():
                doc=call("artifact",action=dict(op="read",id=artifact,version=1))
                return doc["comments"][0]["resolved"]
            until(resolved,"resolve-old-comment")
            report()
            click(52,220)
            screenshot("usage-fixture")
            click(227,788)
            click(52,92)
            click(383,302)
            lib.XResizeWindow(display,window,560,760)
            lib.XFlush(display)
            width,height=560,760
            screenshot("compact-pins")
            print("PASS: CPUI pin, isolated notice, workflow answer, historical annotation and usage")
        if "--inbox-actions" in sys.argv and "--interactive" not in sys.argv:
            def inbox_grab():
                return ImageGrab.grab(bbox=(0,0,width,height),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
            def inbox_bounds():
                return notice_row_bounds()
            def inbox_order():
                notices=call("inbox")
                return ([n for n in notices if n["waiting"]]
                    +[n for n in notices if not n["waiting"] and not n["seen"]]
                    +[n for n in notices if not n["waiting"] and n["seen"]])
            def inbox_selected_row():
                frame=inbox_grab()
                for index,(top,bottom) in enumerate(inbox_bounds()):
                    for y in (top+4,bottom-4):
                        if sum(1 for x in range(350,570)
                               if all(230<=v<=245 for v in frame.getpixel((x,y))))>200:
                            return index
                return None
            def inbox_wait_rows(count):
                for _ in range(60):
                    bounds=inbox_bounds()
                    if len(bounds)==count:
                        return bounds
                    time.sleep(.1)
                screenshot("failed-inbox-rows")
                raise AssertionError(("inbox rows",count,len(inbox_bounds())))
            def inbox_click(predicate):
                order=inbox_order()
                index=next(i for i,n in enumerate(order) if predicate(n))
                bounds=inbox_bounds()
                assert index<len(bounds),(index,len(order),len(bounds))
                click(420,(bounds[index][0]+bounds[index][1])//2)
                return order[index],index,order
            def inbox_selected_seq(expected=None):
                for _ in range(60):
                    order=inbox_order()
                    index=inbox_selected_row()
                    if index is not None and index<len(order):
                        if expected is None or order[index]["seq"]==expected:
                            return order[index]
                    time.sleep(.1)
                screenshot("failed-inbox-selected")
                raise AssertionError(("inbox selected notice",expected,inbox_selected_row()))
            def inbox_dark(box,threshold=100):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<threshold)
            def inbox_primary(box):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if rgb_close(color,C_ACCENT,12))
            def inbox_danger(box):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors
                           if color[0]>180 and color[1]<120 and color[2]<120)
            def inbox_outline_buttons(x0=660,x1=900,y0=105,y1=None):
                frame=inbox_grab()
                # Only the detail header actions; Later preset buttons below
                # must not become the open-target click candidate.
                y1=y0+110 if y1 is None else min(y1,height)
                runs=[]
                for y in range(y0,y1):
                    start=None
                    for x in range(x0,min(x1,width)):
                        r,g,b=frame.getpixel((x,y))
                        edge=214<=r<=222 and 214<=g<=222 and 214<=b<=224 and abs(r-g)<=1 and abs(b-r)<=3
                        if edge and start is None:
                            start=x
                        elif not edge and start is not None:
                            if 28<=x-start<=160:
                                runs.append((y,start,x-1))
                            start=None
                    if start is not None and 28<=min(x1,width)-start<=160:
                        runs.append((y,start,min(x1,width)-1))
                buttons=[]
                for index,(yt,a,b) in enumerate(runs):
                    for yb,a2,b2 in runs[index+1:]:
                        if yb-yt>40:
                            break
                        if 16<=yb-yt<=38 and abs(a-a2)<=3 and abs(b-b2)<=3:
                            buttons.append(((a+b)//2,(yt+yb)//2))
                            break
                return sorted(set(buttons),key=lambda point:(point[1],point[0]))
            def inbox_undo_read():
                rect=find_until(lambda:outline_buttons((1000,80,1210,145),
                    min_w=55,max_w=160) or None,"inbox-undo-read")[0]
                click((rect[0]+rect[2])//2,(rect[1]+rect[3])//2)
            def inbox_border(pixel):
                return rgb_close(pixel,C_BORDER,3) or rgb_close(pixel,(214,214,214),3)
            def inbox_option_cards(top):
                frame=inbox_grab()
                edges=[y for y in range(top+260,min(top+620,height))
                       if sum(1 for x in range(690,1170)
                              if inbox_border(frame.getpixel((x,y))))>350]
                # Include the first option's top border. Later input/card edges
                # can form a phantom pair, so only the two option cards count.
                return [(a+b)//2 for a,b in zip(edges,edges[1:]) if 42<=b-a<=70][:2]
            def inbox_input_center(top):
                frame=inbox_grab()
                edges=[y for y in range(top+430,min(top+740,height))
                       if sum(1 for x in range(690,1170)
                              if inbox_border(frame.getpixel((x,y))))>350]
                centers=[(a+b)//2 for a,b in zip(edges,edges[1:]) if 24<=b-a<=38]
                assert centers,"missing inbox text input"
                return centers[0]
            def inbox_textarea_center(top):
                frame=inbox_grab()
                # "打开运行" leaves the inbox and opens the full workflow page;
                # inbox_top() no longer describes the form's vertical position.
                edges=[y for y in range(160,height-20)
                       if sum(1 for x in range(315,1190)
                              if inbox_border(frame.getpixel((x,y)))
                              or frame.getpixel((x,y))==(240,240,240))>600]
                centers=[(a+b)//2 for a,b in zip(edges,edges[1:]) if 42<=b-a<=65]
                assert centers,("missing workflow textarea",top)
                return centers[0]
            def inbox_textarea(top):
                try:
                    inbox_textarea_center(top)
                    return True
                except AssertionError:
                    return False
            def inbox_input(top):
                try:
                    inbox_input_center(top)
                    return True
                except AssertionError:
                    return False
            def inbox_top():
                bounds=inbox_bounds()
                assert bounds,"missing inbox list"
                return bounds[0][0]-30
            assert call("board")[0]["session"]["id"]==main_sid
            click(600,660)
            type_text("main draft keep")
            time.sleep(.35)
            assert inbox_dark((345,height-190,900,height-100))>0,"main draft missing"
            screenshot("inbox-main-draft")
            height=930
            lib.XResizeWindow(display,window,width,height)
            lib.XFlush(display)
            time.sleep(.8)
            click(230,22)
            inbox_wait_rows(7)
            initial=call("inbox")
            assert len(initial)==7,initial
            assert [n["kind"] for n in initial if n["waiting"]]==[
                "AgentQuestion","WorkflowQuestion","PermissionRequested"],initial
            assert sorted(n["kind"] for n in initial
                          if not n["waiting"] and not n["seen"])==[
                "TaskCompleted","TaskCompleted","TaskFailed"],initial
            assert [n["kind"] for n in initial
                    if not n["waiting"] and n["seen"]]==["TaskCompleted"],initial
            screenshot("inbox-two-column-groups")
            sidebar_before=ImageGrab.grab(bbox=(0,300,262,760),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            _,agent_index,_=inbox_click(lambda n:n["kind"]=="AgentQuestion")
            assert inbox_selected_row()==agent_index
            assert ImageChops.difference(sidebar_before,
                ImageGrab.grab(bbox=(0,300,262,760),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")).getbbox() is None
            _,seen_index,_=inbox_click(lambda n:n["seen"] and n["kind"]=="TaskCompleted")
            assert inbox_selected_row()==seen_index
            assert ImageChops.difference(sidebar_before,
                ImageGrab.grab(bbox=(0,300,262,760),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")).getbbox() is None
            assert call("inbox")==initial
            screenshot("inbox-selection-kept-session")
            click(*find_until(first_session,"first-session"))
            until(lambda: inbox_dark((345,height-190,900,height-100))>0,"main-draft-kept")
            screenshot("inbox-selection-kept-main")
            click(230,22)
            inbox_wait_rows(7)
            _,agent_index,agent_order=inbox_click(lambda n:n["kind"]=="AgentQuestion")
            assert inbox_selected_row()==agent_index
            top=inbox_top()
            for _ in range(50):
                if inbox_input(top):
                    break
                time.sleep(.1)
            assert inbox_input(top),"agent question form did not load"
            option_cards=inbox_option_cards(top)
            click(850,option_cards[1])
            click(850,inbox_input_center(top))
            type_text("token=abcd")
            time.sleep(.25)
            screenshot("inbox-agent-failure-ready")
            submit=find_until(lambda:primary_button_center((1080,top+500,1180,height-10)),
                "inbox-agent-submit")
            click(*submit)
            time.sleep(.7)
            history=call("history",session=question_sid)
            assert history[0]["state"]=="running" and history[0]["questions"][0]["state"]=="pending",history
            assert next(n for n in call("inbox")
                        if n["session"]==question_sid and n["kind"]=="AgentQuestion")["waiting"]
            # The Server rejects credential-like input. The failure prompt must
            # survive the automatic reload so it can be read and retried, and
            # the form keeps its structured draft.
            until(lambda: inbox_danger((680,top+160,1100,top+225))>50,
                  "inbox-write-error-visible")
            time.sleep(.4)
            assert inbox_danger((680,top+160,1100,top+225))>50,\
                "write error prompt was cleared by the automatic reload"
            screenshot("inbox-agent-write-rejected")
            click(850,inbox_input_center(top))
            key("a",True)
            key("BackSpace")
            type_text("keep summary")
            time.sleep(.25)
            assert inbox_danger((680,top+160,1100,top+225))>50,\
                "write error prompt disappeared while retrying"
            screenshot("inbox-agent-answer-ready")
            submit=find_until(lambda:primary_button_center((1080,top+500,1180,height-10)),
                "inbox-agent-retry")
            click(*submit)
            for _ in range(150):
                history=call("history",session=question_sid)
                if history and history[0]["state"]=="completed" and history[0]["questions"]:
                    break
                time.sleep(.08)
            assert history[0]["state"]=="completed" and history[0]["output"]=="answer verified",history
            assert history[0]["questions"][0]["state"]=="accepted",history
            for _ in range(100):
                agent_notice=next(n for n in call("inbox")
                    if n["session"]==question_sid and n["kind"]=="AgentQuestion")
                if agent_notice["seen"] and not agent_notice["waiting"]:
                    break
                time.sleep(.08)
            assert agent_notice["seen"] and not agent_notice["waiting"],agent_notice
            workflow_notice=next(n for n in call("inbox")
                if n["session"]==workflow_sid and n["kind"]=="WorkflowQuestion")
            inbox_selected_seq(workflow_notice["seq"])
            screenshot("inbox-agent-answered-next")
            inbox_undo_read()
            for _ in range(100):
                agent_notice=next(n for n in call("inbox")
                    if n["session"]==question_sid and n["kind"]=="AgentQuestion")
                if not agent_notice["seen"] and not agent_notice["waiting"]:
                    break
                time.sleep(.08)
            assert not agent_notice["seen"] and not agent_notice["waiting"],agent_notice
            history=call("history",session=question_sid)
            assert history[0]["state"]=="completed" and history[0]["output"]=="answer verified",history
            assert history[0]["questions"][0]["state"]=="accepted",history
            inbox_selected_seq(agent_notice["seq"])
            screenshot("inbox-undo-reading")
            _,workflow_index,_=inbox_click(
                lambda n:n["session"]==workflow_sid and n["kind"]=="WorkflowQuestion")
            assert inbox_selected_row()==workflow_index
            top=inbox_top()
            click(*inbox_outline_buttons(y0=top+70)[-1])
            screenshot("inbox-workflow-open")
            for _ in range(50):
                if inbox_textarea(top):
                    break
                time.sleep(.1)
            assert inbox_textarea(top),"workflow question form did not load"
            click(850,inbox_textarea_center(top))
            type_text("core")
            time.sleep(.25)
            screenshot("inbox-workflow-ready")
            point=find_until(lambda:primary_button_center((300,250,420,320)),
                             "workflow-submit")
            click(*point)
            for _ in range(150):
                details=call("workflow",action=dict(op="inspect",run=workflow_run["id"]))
                if details["run"]["state"]=="completed":
                    break
                time.sleep(.08)
            assert details["run"]["state"]=="completed" and details["run"]["output"]=="core",details
            for _ in range(100):
                workflow_notice=next(n for n in call("inbox")
                    if n["session"]==workflow_sid and n["kind"]=="WorkflowQuestion")
                if workflow_notice["seen"] and not workflow_notice["waiting"]:
                    break
                time.sleep(.08)
            assert workflow_notice["seen"] and not workflow_notice["waiting"],workflow_notice
            approval_notice=next(n for n in call("inbox")
                if n["session"]==approval_sid and n["kind"]=="PermissionRequested")
            # The completed run is a full workflow page, not the inbox list.
            # Return to the inbox before selecting the next approval target.
            click(52,90)
            click(362,22)
            inbox_selected_seq(approval_notice["seq"])
            screenshot("inbox-workflow-answered-next")
            top=inbox_top()
            point=find_until(lambda:primary_button_center(
                (1080,top+250,1180,height-10),(232,241,252)),"approve-once")
            screenshot("inbox-approval-ready")
            order_before=inbox_order()
            approval_index=next(i for i,n in enumerate(order_before)
                                if n["seq"]==approval_notice["seq"])
            expected_next=(order_before[approval_index+1] if approval_index+1<len(order_before)
                           else order_before[approval_index-1])["seq"]
            click(*point)
            for _ in range(150):
                approvals=call("approvals",session=approval_sid)
                if approvals and approvals[0]["state"]!="pending":
                    break
                time.sleep(.08)
            assert approvals[0]["id"]==inbox_approval["id"],approvals
            assert approvals[0]["state"]=="completed",approvals
            target=project/"inbox-approved.md"
            for _ in range(100):
                if target.exists() and target.read_text()=="approved through inbox\n":
                    break
                time.sleep(.08)
            assert target.read_text()=="approved through inbox\n"
            inbox_selected_seq(expected_next)
            screenshot("inbox-approval-decided")
            inbox_undo_read()
            for _ in range(100):
                approval_notice=next(n for n in call("inbox") if n["seq"]==approval_notice["seq"])
                if not approval_notice["seen"] and not approval_notice["waiting"]:
                    break
                time.sleep(.08)
            assert not approval_notice["seen"] and not approval_notice["waiting"],approval_notice
            approvals=call("approvals",session=approval_sid)
            assert approvals[0]["state"]=="completed",approvals
            assert target.read_text()=="approved through inbox\n"
            inbox_selected_seq(approval_notice["seq"])
            screenshot("inbox-approval-undo-reading")
            order_before=inbox_order()
            approval_index=next(i for i,n in enumerate(order_before)
                                if n["seq"]==approval_notice["seq"])
            expected_next=(order_before[approval_index+1] if approval_index+1<len(order_before)
                           else order_before[approval_index-1])["seq"]
            top=inbox_top()
            click(705,top+92)
            for _ in range(100):
                approval_notice=next(n for n in call("inbox") if n["seq"]==approval_notice["seq"])
                if approval_notice["seen"]:
                    break
                time.sleep(.08)
            assert approval_notice["seen"] and not approval_notice["waiting"],approval_notice
            next_notice=inbox_selected_seq(expected_next)
            assert next_notice["kind"]=="TaskFailed",next_notice
            screenshot("inbox-mark-read-advanced")
            screenshot("inbox-failure-notice")
            inbox_undo_read()
            for _ in range(100):
                approval_notice=next(n for n in call("inbox") if n["seq"]==approval_notice["seq"])
                if not approval_notice["seen"]:
                    break
                time.sleep(.08)
            assert not approval_notice["seen"]
            approvals=call("approvals",session=approval_sid)
            assert approvals[0]["state"]=="completed",approvals
            inbox_selected_seq(approval_notice["seq"])
            stale_sid=call("create",agent="kernel",title="旧目标提问基线")["id"]
            stale_flow=call("workflow",action=dict(op="save",workflow=dict(
                id=str(uuid.uuid4()),name="旧目标流程",nodes=[
                    dict(key="scope",next="next",
                         step=dict(type="question",question="第一问？")),
                    dict(key="next",
                         step=dict(type="question",question="第二问？"))])))
            stale_run=call("workflow",action=dict(op="start",session=stale_sid,
                id=stale_flow["id"],input="",request_id=str(uuid.uuid4())))
            for _ in range(100):
                stale=call("workflow",action=dict(op="inspect",run=stale_run["id"]))
                if stale["run"]["state"]=="question":
                    break
                time.sleep(.05)
            assert stale["run"]["node"]=="scope",stale
            for _ in range(80):
                stale_notice=next((n for n in call("inbox")
                    if n["session"]==stale_sid and n["kind"]=="WorkflowQuestion"),None)
                if stale_notice and stale_notice["waiting"]:
                    break
                time.sleep(.08)
            assert stale_notice and stale_notice["waiting"],stale_notice
            time.sleep(.45)
            _,stale_index,_=inbox_click(
                lambda n:n["session"]==stale_sid and n["kind"]=="WorkflowQuestion")
            assert inbox_selected_row()==stale_index
            top=inbox_top()
            click(*inbox_outline_buttons(y0=top+70)[-1])
            for _ in range(50):
                if inbox_textarea(top):
                    break
                time.sleep(.1)
            assert inbox_textarea(top),"stale workflow question did not load"
            call("workflow",action=dict(op="answer",run=stale_run["id"],node="scope",text="advance"))
            for _ in range(100):
                stale=call("workflow",action=dict(op="inspect",run=stale_run["id"]))
                if stale["run"]["state"]=="question" and stale["run"]["node"]=="next":
                    break
                time.sleep(.05)
            assert stale["run"]["question"]=="第二问？",stale
            for _ in range(100):
                stale_notices=[n for n in call("inbox")
                    if n["session"]==stale_sid and n["kind"]=="WorkflowQuestion"]
                if len(stale_notices)==2 and stale_notices[0]["waiting"] \
                        and not stale_notices[1]["waiting"]:
                    break
                time.sleep(.08)
            assert len(stale_notices)==2,stale_notices
            assert stale_notices[0]["waiting"] and not stale_notices[1]["waiting"],stale_notices
            # Opening the first question marks it read. Advancing creates only
            # the second unread question; it must not resurrect the old read state.
            assert not stale_notices[0]["seen"] and stale_notices[1]["seen"],stale_notices
            assert [n["seq"] for n in inbox_order() if n["waiting"]]==[stale_notices[0]["seq"]]
            time.sleep(.6)
            click(52,90)
            click(362,22)
            _,stale_index,_=inbox_click(lambda n:n["seq"]==stale_notices[0]["seq"])
            assert inbox_selected_row()==stale_index
            top=inbox_top()
            click(*inbox_outline_buttons(y0=top+70)[-1])
            for _ in range(50):
                if inbox_textarea(top):
                    break
                time.sleep(.1)
            assert inbox_textarea(top),"stale workflow second question did not load"
            call("workflow",action=dict(op="pause",run=stale_run["id"],paused=True))
            for _ in range(100):
                stale=call("workflow",action=dict(op="inspect",run=stale_run["id"]))
                if stale["run"]["paused"]:
                    break
                time.sleep(.05)
            assert stale["run"]["paused"],stale
            click(850,inbox_textarea_center(top))
            type_text("stale")
            time.sleep(.25)
            # Do not click a stale submit: the paused run must keep it hidden.
            # The state and zero-primary assertions below verify this directly.
            time.sleep(.8)
            stale=call("workflow",action=dict(op="inspect",run=stale_run["id"]))
            assert stale["run"]["state"]=="question" and stale["run"]["paused"],stale
            assert stale["run"]["node"]=="next" and stale["run"]["question"]=="第二问？",stale
            assert all(step["state"]!="answered" for step in stale["steps"]
                       if step["node"]=="next"),stale
            assert inbox_primary((1090,top+380,1180,height-20))==0,"paused workflow still shows submit"
            screenshot("inbox-stale-target-paused")
            click(52,90)
            click(362,22)
            time.sleep(.3)
            width,height=640,700
            lib.XResizeWindow(display,window,width,height)
            lib.XFlush(display)
            time.sleep(.7)
            screenshot("inbox-narrow-initial")
            narrow_list=inbox_bounds()
            assert len(narrow_list)>=3,narrow_list
            screenshot("inbox-narrow-list")
            narrow_row=narrow_list[min(1,len(narrow_list)-1)]
            click(420,(narrow_row[0]+narrow_row[1])//2)
            time.sleep(.5)
            screenshot("inbox-narrow-detail")
            assert inbox_bounds()==[],inbox_bounds()
            click(69,158)
            time.sleep(.5)
            assert len(inbox_bounds())>=len(narrow_list),(len(inbox_bounds()),len(narrow_list))
            screenshot("inbox-narrow-back")
            print("PASS: two-column inbox groups, structured question, workflow answer, read next/undo, approval, failure and stale target, narrow navigation",flush=True)
        if "--inbox-later" in sys.argv and "--interactive" not in sys.argv:
            def later_grab():
                return ImageGrab.grab(bbox=(0,0,width,height),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
            def later_bounds():
                return notice_row_bounds(True)
            def later_list():
                return call("later_list") or []
            def later_order():
                notices=call("inbox")
                return ([n for n in notices if n["waiting"]]
                    +[n for n in notices if not n["waiting"] and not n["seen"]]
                    +[n for n in notices if not n["waiting"] and n["seen"]]
                    +sorted(later_list(),key=lambda n:(n["snooze_until"] or 0,-n["seq"])))
            def later_wait_rows(count,title):
                for _ in range(80):
                    bounds=later_bounds()
                    if len(bounds)==count:
                        return bounds
                    time.sleep(.1)
                screenshot("failed-"+title)
                raise AssertionError((title,count,len(later_bounds())))
            def later_click_row(predicate):
                for _ in range(80):
                    order=later_order()
                    index=next(i for i,n in enumerate(order) if predicate(n))
                    bounds=later_bounds()
                    if len(bounds)==len(order):
                        expected=66
                        if bounds[index][1]-bounds[index][0]+1==expected:
                            click(420,(bounds[index][0]+bounds[index][1])//2)
                            return order[index],index
                    time.sleep(.1)
                screenshot("failed-inbox-later-row")
                raise AssertionError(("inbox later row",later_order(),later_bounds()))
            def later_outline_buttons(x0=660,x1=1210,y0=85,y1=None):
                y1=height-20 if y1 is None else min(y1,height)
                rects=outline_buttons((x0,y0,x1,y1),min_w=28,max_w=160)
                return [((rect[0]+rect[2])//2,(rect[1]+rect[3])//2)
                    for rect in rects]
            def later_read_button():
                buttons=sorted((b for b in later_outline_buttons() if b[0]<900),
                               key=lambda point:(point[1],point[0]))
                assert buttons,("missing read toggle",later_outline_buttons())
                return buttons[0]
            def later_preset_row():
                for _ in range(80):
                    rows={}
                    for point in later_outline_buttons():
                        if point[1]<300:
                            continue
                        key=next((k for k in rows if abs(k-point[1])<=4),point[1])
                        rows.setdefault(key,[]).append(point)
                    for cy in sorted(rows):
                        row=sorted(rows[cy])
                        if len(row)>=3 and len({p[1] for p in row[:3]})==1:
                            return row
                    time.sleep(.1)
                screenshot("failed-inbox-later-presets")
                raise AssertionError(("missing later presets",later_outline_buttons()))
            def later_preset(index):
                row=[point for point in later_preset_row() if point[0]<950][:3]
                assert len(row)==3,row
                return row[index]
            def later_cancel_button():
                cy=later_preset_row()[0][1]
                return (1140,cy)
            def later_wait_undo(count,title):
                for _ in range(80):
                    buttons=sorted((b for b in later_outline_buttons()
                        if b[0]>=1000 and b[1]<320),key=lambda point:point[1])
                    if len(buttons)==count:
                        return buttons
                    time.sleep(.1)
                screenshot("failed-"+title)
                raise AssertionError((title,count,later_outline_buttons()))
            def exact_pixels(box,color):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,value in colors if rgb_close(value,color,10))
            def header_badges():
                # The navigation badge includes Later items; the content header
                # separately labels active unread and snoozed notice counts.
                header=grab_rgb((290,50,380,82))
                path=root/"inbox-later-header.png"
                header.resize((header.width*4,header.height*4)).save(path)
                text=subprocess.check_output(["tesseract",str(path),"stdout",
                    "-l","chi_sim+eng","--psm","7"],stderr=subprocess.DEVNULL,
                    timeout=15).decode()
                return (int("未读" in text),int("稍后" in text))
            def later_wait_header(check,title):
                for _ in range(80):
                    accent,warning=header_badges()
                    if check(accent,warning):
                        return accent,warning
                    time.sleep(.1)
                screenshot("failed-"+title)
                raise AssertionError((title,header_badges()))
            def snooze_rows(seq):
                import sqlite3
                last=None
                for _ in range(30):
                    try:
                        db=sqlite3.connect(root/"state.sqlite",timeout=5)
                        try:
                            return db.execute(
                                "SELECT actor,seq,until FROM notice_snoozes WHERE seq=?",
                                (seq,)).fetchall()
                        finally:
                            db.close()
                    except sqlite3.OperationalError as error:
                        last=error
                        time.sleep(.1)
                raise AssertionError(("read notice_snoozes",last))
            status=call("status")
            assert status.get("later") is True,status
            assert isinstance(status.get("now"),int) and status["now"]>0,status
            assert abs(status["now"]-time.time())<120,status
            later_notice=next(n for n in call("inbox") if n["session"]==later_sid)
            waiting_notice=next(n for n in call("inbox") if n["session"]==waiting_sid)
            assert not later_notice["seen"] and not later_notice["waiting"],later_notice
            assert waiting_notice["waiting"] and waiting_notice["seen"],waiting_notice
            assert later_list()==[]
            assert snooze_rows(later_notice["seq"])==[]
            assert snooze_rows(waiting_notice["seq"])==[]
            click(230,22)
            later_wait_rows(2,"inbox-later-initial")
            accent,warning=later_wait_header(lambda a,w:a>0 and w==0,"inbox-later-initial-badges")
            assert accent>0 and warning==0,(accent,warning)
            screenshot("inbox-later-initial")
            # 1 小时: the active unread notice moves into Later and no longer
            # contributes to the active unread badge.
            later_click_row(lambda n:n["seq"]==later_notice["seq"])
            time.sleep(.5)
            assert later_read_button()
            screenshot("inbox-later-active-detail")
            before_one_hour=call("status")["now"]
            click(*later_preset(0))
            def snoozed_later():
                return next((n for n in later_list() if n["seq"]==later_notice["seq"]),None)
            until(lambda: snoozed_later() is not None,"inbox-later-1h")
            snoozed=snoozed_later()
            assert snoozed["snooze_until"] is not None,snoozed
            assert abs(snoozed["snooze_until"]-(before_one_hour+3600))<=15,snoozed
            assert not snoozed["seen"] and not snoozed["waiting"],snoozed
            assert all(n["seq"]!=later_notice["seq"] for n in call("inbox"))
            rows=snooze_rows(later_notice["seq"])
            assert len(rows)==1 and rows[0][2]==snoozed["snooze_until"],rows
            later_wait_rows(2,"inbox-later-snoozed")
            later_wait_header(lambda a,w:a==0 and w>0,"inbox-later-snoozed-badges")
            bounds=later_bounds()
            assert bounds[-1][1]-bounds[-1][0]+1==66,bounds
            screenshot("inbox-later-snoozed")
            # Later detail, then reschedule to 1 天 and cancel the snooze.
            later_click_row(lambda n:n["seq"]==later_notice["seq"])
            time.sleep(.5)
            assert later_cancel_button()
            screenshot("inbox-later-detail")
            before_reschedule=call("status")["now"]
            click(*later_preset(2))
            def rescheduled_later():
                item=snoozed_later()
                return item and abs(item["snooze_until"]-(before_reschedule+86400))<=20
            until(rescheduled_later,"inbox-later-reschedule")
            rescheduled=snoozed_later()
            rows=snooze_rows(later_notice["seq"])
            assert len(rows)==1 and rows[0][2]==rescheduled["snooze_until"],rows
            assert all(n["seq"]!=later_notice["seq"] for n in call("inbox"))
            time.sleep(.5)
            screenshot("inbox-later-rescheduled")
            click(*later_cancel_button())
            until(lambda: all(n["seq"]!=later_notice["seq"] for n in later_list()),
                  "inbox-later-cancel")
            until(lambda: any(n["seq"]==later_notice["seq"]
                and n.get("snooze_until") is None and not n["seen"] for n in call("inbox")),
                  "inbox-later-cancel-inbox")
            assert snooze_rows(later_notice["seq"])==[]
            later_wait_rows(2,"inbox-later-cancelled")
            later_wait_header(lambda a,w:a>0 and w==0,"inbox-later-cancelled-badges")
            bounds=later_bounds()
            assert all(b[1]-b[0]+1==66 for b in bounds),bounds
            screenshot("inbox-later-cancelled")
            # Undo read and Later undo are independent.
            later_click_row(lambda n:n["seq"]==later_notice["seq"])
            time.sleep(.5)
            click(*later_read_button())
            until(lambda: next(n for n in call("inbox")
                if n["seq"]==later_notice["seq"])["seen"],"inbox-later-mark-read")
            later_wait_header(lambda a,w:a==0 and w==0,"inbox-later-read-badges")
            undo_buttons=later_wait_undo(2,"inbox-later-undo-read")
            assert undo_buttons[0][1]<undo_buttons[1][1],undo_buttons
            screenshot("inbox-later-read-done")
            later_click_row(lambda n:n["seq"]==waiting_notice["seq"])
            time.sleep(.5)
            click(*later_preset(0))
            until(lambda: any(n["seq"]==waiting_notice["seq"] for n in later_list()),
                  "inbox-later-waiting-1h")
            waiting_snoozed=next(n for n in later_list()
                if n["seq"]==waiting_notice["seq"])
            assert waiting_snoozed["waiting"] and waiting_snoozed["seen"],waiting_snoozed
            assert all(n["seq"]!=waiting_notice["seq"] for n in call("inbox"))
            assert len(snooze_rows(waiting_notice["seq"]))==1
            assert next(n for n in call("inbox")
                if n["seq"]==later_notice["seq"])["seen"]
            undo_buttons=later_wait_undo(2,"inbox-later-both-undo")
            screenshot("inbox-later-independent-undo")
            click(*undo_buttons[0])
            until(lambda: not next(n for n in call("inbox")
                if n["seq"]==later_notice["seq"])["seen"],"inbox-later-undo-read")
            assert any(n["seq"]==waiting_notice["seq"] for n in later_list())
            assert len(snooze_rows(waiting_notice["seq"]))==1
            undo_buttons=later_wait_undo(1,"inbox-later-only-later-undo")
            screenshot("inbox-later-read-undone-later-kept")
            click(*undo_buttons[0])
            until(lambda: all(n["seq"]!=waiting_notice["seq"] for n in later_list()),
                  "inbox-later-undo-later")
            until(lambda: any(n["seq"]==waiting_notice["seq"] and n["waiting"]
                for n in call("inbox")),"inbox-later-undo-later-inbox")
            assert not next(n for n in call("inbox")
                if n["seq"]==later_notice["seq"])["seen"]
            assert next(n for n in call("inbox")
                if n["seq"]==waiting_notice["seq"])["seen"]
            assert snooze_rows(waiting_notice["seq"])==[]
            later_wait_rows(2,"inbox-later-undo-restored")
            screenshot("inbox-later-later-undone")
            # Waiting notice under Later keeps its waiting hint and target.
            later_click_row(lambda n:n["seq"]==waiting_notice["seq"])
            time.sleep(.5)
            screenshot("inbox-later-waiting-active")
            click(*later_preset(0))
            until(lambda: any(n["seq"]==waiting_notice["seq"] for n in later_list()),
                  "inbox-later-waiting-snooze")
            waiting_snoozed=next(n for n in later_list()
                if n["seq"]==waiting_notice["seq"])
            assert waiting_snoozed["waiting"] and waiting_snoozed["seen"],waiting_snoozed
            assert all(n["seq"]!=waiting_notice["seq"] for n in call("inbox"))
            assert len(snooze_rows(waiting_notice["seq"]))==1
            later_wait_rows(2,"inbox-later-waiting-rows")
            screenshot("inbox-later-waiting-list")
            later_click_row(lambda n:n["seq"]==waiting_notice["seq"])
            time.sleep(.5)
            assert later_cancel_button()
            warning_pixels=exact_pixels((670,180,1195,420),C_WARNING)
            assert warning_pixels>30,("missing waiting hint",warning_pixels)
            screenshot("inbox-later-waiting-detail")
            # Expiry: use test-only SQL on until, then wait for the existing
            # Events empty-result heartbeat to refresh the real UI snapshot.
            expired_seq=waiting_notice["seq"]
            import sqlite3
            db=sqlite3.connect(root/"state.sqlite",timeout=5)
            try:
                updated=db.execute(
                    "UPDATE notice_snoozes SET until=unixepoch()-1 WHERE seq=?",
                    (expired_seq,))
                db.commit()
            finally:
                db.close()
            assert updated.rowcount==1,updated.rowcount
            heartbeat_start=time.time()
            for _ in range(120):
                if snooze_rows(expired_seq)==[]:
                    break
                time.sleep(.25)
            else:
                screenshot("failed-inbox-later-expiry-heartbeat")
                raise AssertionError(("expiry heartbeat did not restore notice",
                    snooze_rows(expired_seq)))
            assert time.time()-heartbeat_start<=35
            time.sleep(1.0)
            assert later_list()==[]
            restored=next(n for n in call("inbox") if n["seq"]==expired_seq)
            assert restored.get("snooze_until") is None and restored["waiting"] \
                and restored["seen"],restored
            later_wait_rows(2,"inbox-later-expired")
            # Expiry restores the notice to the active list and must clear the
            # stale Later undo banner.
            assert later_wait_undo(0,"inbox-later-expired-no-undo")==[]
            screenshot("inbox-later-expired")
            later_click_row(lambda n:n["seq"]==expired_seq)
            time.sleep(.5)
            assert later_wait_undo(0,"inbox-later-expired-detail-no-undo")==[]
            screenshot("inbox-later-expired-detail")
            status_after=call("status")
            assert status_after.get("later") is True and status_after["now"]>=status["now"],status_after
            print("PASS: persistent Later 1h/reschedule/cancel, independent undo read, waiting hints, server state and expiry heartbeat recovery",flush=True)
        if "--overview-actions" in sys.argv and "--interactive" not in sys.argv:
            def task_state(session,task_id):
                return next(t["state"] for t in call("history",session=session) if t["id"]==task_id)
            def dark_pixels(box):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<200)
            def overview_rows():
                return [row[1] for row in band_centers((330,120,760,260))]
            def wait_overview_rows(count,title):
                if count==0:
                    until(lambda:not overview_rows(),title)
                    return []
                return find_until(lambda:(lambda rows:rows if len(rows)==count else None)(overview_rows()),title)
            def find_dialog_color(color):
                box=(690,360,870,600)
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                pixels=region.load()
                xs=[]; ys=[]
                for y in range(region.height):
                    for x in range(region.width):
                        disabled_match=(color==(163,174,238) and pixels[x,y][2]>200
                            and pixels[x,y][2]-pixels[x,y][0]>40
                            and pixels[x,y][2]-pixels[x,y][1]>25 and pixels[x,y][0]>100)
                        if pixels[x,y]==color or disabled_match:
                            xs.append(x); ys.append(y)
                if not xs:
                    return None
                return (box[0]+(min(xs)+max(xs))//2,box[1]+(min(ys)+max(ys))//2)
            def wait_dialog_button(color,title):
                for _ in range(60):
                    point=find_dialog_color(color)
                    if point:
                        return point
                    time.sleep(.1)
                screenshot("failed-"+title)
                raise AssertionError(title)
            click(52,92)
            running_y,idle_y=wait_overview_rows(2,"overview-cards")
            screenshot("overview-actions-running-idle")
            assert call("board")[0]["session"]["id"]==running_sid
            # A running row must not be archived; the confirmation is visibly disabled.
            click(1151,running_y)
            disabled=wait_dialog_button((163,174,238),"archive-busy-disabled")
            screenshot("overview-archive-busy")
            click(*disabled)
            time.sleep(.35)
            assert find_dialog_color((163,174,238)) is not None,"busy archive dialog closed"
            assert not next(s for s in call("sessions") if s["id"]==idle_sid)["archived"]
            assert task_state(running_sid,running_task)=="running"
            key("Escape")
            until(lambda: find_dialog_color((163,174,238)) is None,"archive-busy-close")
            # Stop confirmation: cancel first leaves every task untouched.
            click(1100,running_y)
            stop=wait_dialog_button(C_DANGER,"stop-dialog")
            screenshot("overview-stop-confirm")
            key("Escape")
            until(lambda: find_dialog_color(C_DANGER) is None,"stop-dialog-close")
            assert task_state(running_sid,running_task)=="running"
            assert task_state(running_sid,queued_task)=="queued"
            assert task_state(idle_sid,idle_task)=="completed"
            screenshot("overview-stop-cancel")
            # Confirming stop cancels only the snapshotted running task.
            click(1100,running_y)
            stop=wait_dialog_button(C_DANGER,"stop-dialog-confirm")
            click(*stop)
            until(lambda: task_state(running_sid,running_task)=="cancelled","stop-current-task")
            assert task_state(running_sid,queued_task) in ("queued","running")
            assert task_state(idle_sid,idle_task)=="completed"
            screenshot("overview-stop-other-task")
            call("cancel",id=queued_task)
            until(lambda: task_state(running_sid,queued_task)=="cancelled","cleanup-queued-task")
            time.sleep(.5)
            screenshot("overview-stopped")
            # Idle row archives after confirmation and leaves the overview.
            click(1151,idle_y)
            archive=wait_dialog_button(C_ACCENT,"archive-dialog")
            screenshot("overview-archive-confirm")
            click(*archive)
            until(lambda: next(s for s in call("sessions") if s["id"]==idle_sid)["archived"],"archive-idle")
            wait_overview_rows(1,"overview-archive-removed")
            screenshot("overview-archived")
            assert next(c for c in call("board") if c["session"]["id"]==idle_sid)["session"]["archived"]
            # Existing archive page restores the session.
            click(1020,22)
            until(lambda: dark_pixels((300,120,760,220))>0,"archive-page")
            screenshot("overview-archive-page")
            # The row ends with the trash confirm button, so restore is the
            # second trailing icon rather than the row's right edge.
            click(1081,156)
            until(lambda: not next(s for s in call("sessions") if s["id"]==idle_sid)["archived"],"restore-idle")
            screenshot("overview-restored-archive")
            click(52,92)
            wait_overview_rows(2,"overview-restored-card")
            screenshot("overview-restored")
            assert task_state(idle_sid,idle_task)=="completed"
            assert task_state(running_sid,running_task)=="cancelled"
            print("PASS: overview stop confirmation, busy archive guard, idle archive and archive-page restore",flush=True)
            if "--batch-archive" in sys.argv:
                click(940,22)
                archive=wait_dialog_button(C_ACCENT,"batch-archive-dialog")
                screenshot("overview-batch-archive-confirm")
                click(*archive)
                until(lambda: all(next(s for s in call("sessions") if s["id"]==sid)["archived"]
                      for sid in (idle_sid,running_sid)),"batch-archive-sessions")
                wait_overview_rows(0,"overview-batch-archive-removed")
                screenshot("overview-batch-archived")
                print("PASS: batch archive submits every idle session in the current filter",flush=True)
        if "--first-memory" in sys.argv and "--interactive" not in sys.argv:
            # Home defaults to the first configured Agent; switch to the text
            # adapter that records the exact stdin delivered to the process.
            click(970,371)
            time.sleep(.3)
            screenshot("first-memory-agent-menu")
            click(647,327)
            time.sleep(.4)
            assert call("sessions")==[]
            click(445,371)
            click(530,326)
            time.sleep(.45)
            screenshot("first-memory-library")
            search_y=text_field_center(960,174,260)
            click(960,search_y)
            type_text("fm-alpha")
            click(1148,search_y)
            def filtered_memory_list():
                region=ImageGrab.grab(bbox=(900,430,1080,530),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(1)
                return colors is not None and colors[0][1]==(255,255,255)
            until(filtered_memory_list,"first-memory-search")
            screenshot("first-memory-search")
            cite_memory()
            time.sleep(.35)
            screenshot("first-memory-selected")
            click(1148,757)
            time.sleep(.4)
            screenshot("first-memory-draft")
            assert call("sessions")==[]
            prompt="first-memory-task"
            click(600,360)
            type_text(prompt)
            key("Return",True)
            def first_memory_done():
                sessions=call("sessions")
                if len(sessions)!=1:
                    return False
                items=call("history",session=sessions[0]["id"])
                return len(items)==1 and items[0]["state"]=="completed"
            until(first_memory_done,"first-memory-complete")
            sessions=call("sessions")
            assert len(sessions)==1
            session=sessions[0]
            task,=call("history",session=session["id"])
            assert session["title"]==prompt and session["agent"]=="local"
            assert task["prompt"]==prompt
            assert task["memories"]==[dict(id=note["id"],revision=note["revision"])]
            cli=(root/"cli-input").read_text()
            assert note["title"] in cli and note["text"] in cli
            assert "fm-beta" not in cli and cli.endswith(prompt)
            screenshot("first-memory-sent")
            print("PASS: new-session draft memory search, selection and first task context",flush=True)
        if "--stash" in sys.argv and "--interactive" not in sys.argv:
            def prefs_text():
                path=root/"prefs.toml"
                return path.read_text() if path.exists() else ""
            def verify_prefs_clean():
                text=prefs_text()
                for secret in ("stash-first-task","stash-second-draft",
                               stash_note["title"],stash_note["text"]):
                    assert secret not in text, secret
            def editor_dark_pixels():
                region=ImageGrab.grab(bbox=(430,285,900,340),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<100)
            def chip_dark_pixels():
                region=ImageGrab.grab(bbox=(430,290,610,330),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<120)
            # Home defaults to the other configured Agent; switch to the text
            # adapter that records the exact stdin delivered to the process.
            click(970,371)
            time.sleep(.3)
            click(647,327)
            time.sleep(.4)
            assert call("sessions")==[]
            if "--draft-shortcut" in sys.argv:
                click(600,300)
                type_text("stash-first-task")
                until(lambda: editor_dark_pixels()>0,"draft-shortcut-visible")
                screenshot("draft-shortcut-badge")
                click(52,92)
                time.sleep(.3)
                click(60,60)
                until(lambda: editor_dark_pixels()>0,"draft-shortcut-direct-return")
                screenshot("draft-shortcut-return")
                click(700,240)
                key("s",shift=True,alt=True)
                until(lambda: editor_dark_pixels()==0,"draft-shortcut-stashed")
                screenshot("draft-shortcut-stashed")
                assert call("sessions")==[]
                click(920,406)
                screenshot("draft-shortcut-menu")
                click(630,315)
                until(lambda: editor_dark_pixels()>0,"draft-shortcut-restored")
                screenshot("draft-shortcut-restored")
                verify_prefs_clean()
                print("PASS: new-session draft badge, direct return, Alt+Shift+S stash and restore",flush=True)
                return
            # Capture the empty new-session stash box as the isolation baseline.
            click(923,371)
            screenshot("stash-empty-new-session")
            empty_stash_menu=ImageGrab.grab(bbox=(600,240,950,430),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            key("Escape")
            # Reference one synthetic Host memory so chips and first-task
            # context can be checked across stash, swap and restore.
            click(445,371)
            click(530,326)
            cite_memory()
            time.sleep(.35)
            screenshot("stash-memory-selected")
            click(1148,757)
            time.sleep(.4)
            screenshot("stash-memory-chip")
            first="stash-first-task"
            second="stash-second-draft"
            click(600,360)
            type_text(first)
            until(lambda: editor_dark_pixels()>0,"stash-draft-visible")
            screenshot("stash-draft-with-memory")
            click(920,429)
            screenshot("stash-menu-with-memory")
            click(690,354)
            until(lambda: editor_dark_pixels()==0,"stash-editor-cleared")
            screenshot("stash-first-saved")
            click(1200,62)
            assert call("sessions")==[]
            verify_prefs_clean()

            def stash_row_button():
                def probe():
                    buttons=outline_buttons((620,60,690,height-80),min_w=30,max_w=60)
                    if not buttons:
                        return None
                    rect=buttons[0]
                    return ((rect[0]+rect[2])//2,(rect[1]+rect[3])//2)
                return find_until(probe,"stash-row-action")
            def open_stash(empty=False):
                y=371 if empty else primary_center(1056,250,height-20,(232,241,252))
                click(923,y)
            # Restore with an empty editor before exercising the swap path.
            open_stash(empty=True)
            restore=stash_row_button()
            screenshot("stash-restore-ready")
            click(*restore)
            click(1200,62)
            assert chip_dark_pixels()>0
            screenshot("stash-restored")
            # Stash it again, then swap a second draft with the saved first one.
            open_stash()
            click(750,355)
            click(1200,62)
            click(600,330)
            type_text(second)
            open_stash()
            swap=stash_row_button()
            screenshot("stash-swap-ready")
            click(*swap)
            click(1200,62)
            assert chip_dark_pixels()>0
            screenshot("stash-swapped")
            # Clear and undo the second entry without disturbing the first draft.
            open_stash()
            row=stash_row_button()
            click(750,row[1]+65)
            click(1200,62)
            screenshot("stash-cleared")
            open_stash()
            undo_y=primary_center(1056,250,height-20,(232,241,252))
            click(750,undo_y-75)
            click(1200,62)
            open_stash()
            stash_row_button()
            screenshot("stash-undo-restored")
            key("Escape")
            assert chip_dark_pixels()>0
            click(600,360)
            key("Return",True)
            def first_stash_done():
                sessions=call("sessions")
                if len(sessions)!=1:
                    return False
                items=call("history",session=sessions[0]["id"])
                return len(items)==1 and items[0]["state"]=="completed"
            until(first_stash_done,"stash-first-submit")
            sessions=call("sessions")
            assert len(sessions)==1
            session=sessions[0]
            task,=call("history",session=session["id"])
            assert session["title"]==first and session["agent"]=="local"
            assert task["prompt"]==first
            assert task["memories"]==[dict(id=stash_note["id"],revision=stash_note["revision"])]
            assert not task.get("files")
            cli=(root/"cli-input").read_text()
            assert stash_note["title"] in cli and stash_note["text"] in cli
            assert cli.endswith(first)
            verify_prefs_clean()
            screenshot("stash-first-sent")
            # A fresh new session must not see the real session's stash.
            key("n",True)
            time.sleep(.45)
            click(600,330)
            time.sleep(.6)
            assert len(call("sessions"))==1
            click(1200,62)
            click(923,371)
            screenshot("stash-new-session-isolated")
            isolated_stash_menu=ImageGrab.grab(bbox=(600,240,950,430),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            assert ImageChops.difference(empty_stash_menu,isolated_stash_menu).getbbox() is None
            key("Escape")
            click(*find_until(first_session,"first-session"))
            time.sleep(.6)
            screenshot("stash-session-view")
            click(923,731)
            screenshot("stash-session-stash")
            click(*stash_row_button())
            click(600,660)
            screenshot("stash-second-restored")
            key("Return",True)
            def second_stash_done():
                items=call("history",session=session["id"])
                return len(items)==2 and items[1]["state"]=="completed"
            until(second_stash_done,"stash-second-submit")
            items=call("history",session=session["id"])
            assert [item["prompt"] for item in items]==[first,second]
            assert items[0]["memories"]==[dict(id=stash_note["id"],revision=stash_note["revision"])]
            assert not items[1].get("memories")
            cli=(root/"cli-input").read_text()
            assert stash_note["title"] not in cli and stash_note["text"] not in cli
            assert cli.endswith(second)
            verify_prefs_clean()
            screenshot("stash-second-sent")
            print("PASS: new-session prompt stash, swap, clear/undo, memory context, session isolation and restore",flush=True)
        if "--context" in sys.argv and "--interactive" not in sys.argv:
            note=call("memory",session=sid,action=dict(op="save",scope="project",title="项目检查",text="按工具链、版本控制的顺序检查。"))
            # Mention a real project file through the workspace file list.
            click(444,731)
            click(530,580)
            time.sleep(.7)
            screenshot("context-project-files")
            click(1164,188)  # 引用 Cargo.toml
            time.sleep(.5)
            click(1189,73)  # close the workspace inspector
            screenshot("context-file-attached")
            # The same menu opens the real memory library; cite the project note.
            click(444,731)
            click(530,566)
            screenshot("memory-select")
            cite_memory()
            click(1153,758)
            click(667,666)
            type_text("review")
            screenshot("context-draft")
            key("Return",True)
            for _ in range(100):
                history=call("history", session=sid)
                if len(history)>1 and history[1]["state"]=="completed":
                    break
                time.sleep(.08)
            assert len(history)==2 and history[1]["state"]=="completed"
            turn=history[1]
            assert turn["prompt"]=="review" and turn["files"][0]["name"]=="Cargo.toml"
            assert turn["memories"]==[dict(id=note["id"],revision=note["revision"])]
            cli=(root/"cli-input").read_text()
            assert note["text"] in cli and "[workspace]" in cli and cli.endswith("review")
            screenshot("context-sent")
            open_tool("dark",workspace=True)
            click(width-170,22)
            screenshot("dual-dark")
        if "--tools" in sys.argv and "--interactive" not in sys.argv:
            click(52,179)
            click(405,66)
            screenshot("mcp-services")
            click(1158,primary_center(1175,185,290))
            submit_y=primary_center(1118,461,650)
            click(507,submit_y-37)
            type_text("review")
            screenshot("mcp-tools")
            click(1150,submit_y)
            for _ in range(60):
                requests=call("approvals",session=sid)
                if requests:
                    break
                time.sleep(.1)
            assert len(requests)==1 and requests[0]["state"]=="pending" and remote.calls==[]
            prompt=json.loads(requests[0]["details"])
            assert prompt["server"]=="review" and prompt["arguments"]=={"text":"review"}
            assert prompt["mirrored_headers"]==["mcp-param-text"]
            time.sleep(.4)
            screenshot("mcp-approval")
            click(1172,primary_center(1141,230,364))
            for _ in range(60):
                result=call("approvals",session=sid)[0]
                if result["state"]=="completed":
                    break
                time.sleep(.1)
            assert result["state"]=="completed" and remote.calls==[("/modern","review")]
            assert call("extension",action={"op":"result","approval":result["id"]})["structuredContent"]=={"text":"review"}
            time.sleep(.45)
            click(52,179)
            click(405,66)
            screenshot("mcp-ready")
            # Font metrics shift the call history below the tool form.
            read_button=find_until(lambda:outline_buttons((1080,580,1210,700)),"mcp-read-result")
            left,top,right,bottom=read_button[0]
            click((left+right)//2,(top+bottom)//2)
            screenshot("mcp-reading")
            primary_center(845,560,695)
            screenshot("mcp-result")
        if "--studio" in sys.argv and "--interactive" not in sys.argv:
            open_tool("workflows")
            screenshot("designer")
            # The template contains Agent -> approval -> artifact, which is the
            # workflow whose backend lifecycle this scenario verifies.
            click(933,116)
            click(1160,114)
            screenshot("workflow-created")
            click(1140,273)
            for _ in range(100):
                runs=call("workflow",action=dict(op="runs",session=sid))
                if runs and runs[0]["state"]=="approval":
                    break
                time.sleep(.05)
            assert len(runs)==1 and runs[0]["state"]=="approval"
            screenshot("flow-run")
            if sshd:
                from ssh_transport import interrupt
                interrupt(app)
                time.sleep(4)
                runs=call("workflow",action=dict(op="runs",session=sid))
                assert len(runs)==1 and runs[0]["state"]=="approval"
            click(1164,172)
            screenshot("flow-review")
            click(1170,278)
            for _ in range(100):
                docs=call("artifact",action=dict(op="list",session=sid))
                if docs:
                    break
                time.sleep(.05)
            assert len(docs)==1 and docs[0]["version"]==1
            click(61,124)
            click(1164,274)
            screenshot("artifact")
        if "--interactive" in sys.argv:
            for line in sys.stdin:
                parts=line.strip().split()
                if not parts or parts[0]=="end":
                    break
                if parts[0]=="click":
                    click(*map(int,parts[1:]))
                elif parts[0]=="drag":
                    drag(*map(int,parts[1:]))
                elif parts[0]=="key":
                    key(parts[1],"ctrl" in parts,"shift" in parts)
                elif parts[0]=="list":
                    print([(s["title"],s.get("project"),s["agent"]) for s in call("sessions")],flush=True)
                elif parts[0]=="resize":
                    width,height=map(int,parts[1:3])
                    lib.XResizeWindow(display,window,width,height)
                    lib.XFlush(display)
                elif parts[0]=="enter-url":
                    type_text(preview_url)
                    key("Return")
                elif parts[0]=="enter-base":
                    type_text(preview_url)
                elif parts[0]=="providers":
                    print(call("status")["agents"],remote.queries,remote.calls,flush=True)
                elif parts[0]=="paths":
                    print(remote.paths,flush=True)
                elif parts[0]=="enter-path":
                    type_text(str(root/"integrated"))
                elif parts[0]=="type":
                    type_text(" ".join(parts[1:]))
                elif parts[0]=="send":
                    key("Return",True)
                elif parts[0]=="question":
                    print(question(),flush=True)
                elif parts[0]=="comment":
                    print(comment(),flush=True)
                elif parts[0]=="report":
                    report()
                elif parts[0]=="context":
                    call("memory",session=sid,action=dict(op="save",scope="project",title="项目检查",text="按工具链、版本控制的顺序检查。"))
                elif parts[0]=="verify":
                    history=call("history",session=sid)
                    print([(item["prompt"],item["state"],len(item.get("files",[])),len(item.get("memories",[]))) for item in history])
                elif parts[0]=="review":
                    source=(project/"README.md").read_text()
                    call("workspace",session=sid,action=dict(op="write",path="README.md",expected=source,content=source.replace("# Aster","# Aster Desktop",1)))
                elif parts[0]=="region":
                    time.sleep(.25)
                    ImageGrab.grab(bbox=tuple(map(int,parts[2:6])),xdisplay=os.environ["DISPLAY"]).save(SHOTS/(parts[1]+".png"))
                elif parts[0]=="shot":
                    screenshot(parts[1])
                elif parts[0]=="delay":
                    time.sleep(float(parts[1]))
                print("ok",flush=True)
    finally:
        if remote:
            remote.shutdown()
            remote.server_close()
        for child in (app,sshd,server):
            if child is not None:
                child.terminate()
                child.wait(timeout=5)

if __name__=="__main__":
    with tempfile.TemporaryDirectory(dir=ROOT/"target" if "--ssh" in sys.argv else None) as folder:
        run(Path(folder))

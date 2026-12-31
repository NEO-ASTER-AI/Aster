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
            assert pi_info["label"]=="Pi（RPC）",pi_info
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
            call("register_project",id="isolated",title="授权测试",agents=["kernel"],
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
                pixels = ImageGrab.grab(bbox=(x, low, x+1, high),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                edges = [y for y in range(high-low) if rgb_close(pixels.getpixel((0,y)),C_BORDER,3)]
                centers = [(a+b)//2 for a,b in zip(edges,edges[1:]) if 20<=b-a<=44]
                if len(centers)==1:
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
        if managed and "--interactive" not in sys.argv:
            assert not call("status")["agents"] and remote.queries==0
            screenshot("providers-welcome")
            click(675,primary_center(638,378,558))
            click(440,309)
            type_text("LocalModel")
            click(445,370)
            key("a",True)
            type_text(preview_url)
            click(560,429)
            type_text("first-fixture-key")
            click(810,429)
            until(lambda:remote.queries==1,"read-model-list")
            time.sleep(.35)
            click(622,470)
            screenshot("provider-list")
            click(446,563)
            click(803,primary_center(845,561,672))
            until(lambda:call("status")["agents"]==["LocalModel"],"provider-config")
            assert remote.calls==[] and call("status")["agent_details"][0]["model"]=="local-alt"
            time.sleep(.6)
            screenshot("provider-ready")
            click(508,392)
            type_text("first prompt")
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
            click(150,794)
            time.sleep(.6)
            screenshot("provider-agents")
            click(501,347)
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
            click(289,22)
            time.sleep(.5)
            click(508,666)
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
            click(52,187)
            click(741,65)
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
            y=primary_center(460,y+38,y+134)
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
            click(52,187)
            click(741,65)
            click(1173,226)
            assert installed.is_file()
            click(410,primary_center(373,155,347,C_DANGER))
            until(lambda:not installed.exists(),"plugin-remove")
            print("PASS: review, install and run local WASM plugin, append draft, manual send, uninstall",flush=True)
        if "--access" in sys.argv and "--interactive" not in sys.argv:
            def grant():
                return call("project_access",project="isolated")["access"]
            assert not any(grant().values())
            click(510,731)
            click(555,646)
            screenshot("project-authorization")
            click(392,420)
            click(795,primary_center(844,529,616))
            until(lambda:grant()["read_files"],"grant-read")
            assert sum(grant().values())==1
            assert call("workspace",session=sid,action={"op":"read","path":"marker.md"})=="project-local"
            click(510,731)
            screenshot("project-allowed")
            click(555,646)
            click(392,396)
            click(795,primary_center(844,499,596))
            until(lambda:not grant()["read_files"],"revoke-read")
            assert "isolated" in call("status")["configured_projects"]
            assert not call("status")["project_access"]["isolated"]["files"]
            print("PASS: native project grant, read and revocation",flush=True)
        if "--files" in sys.argv and "--interactive" not in sys.argv:
            path=project/"history-check.md"
            for side,direction in [(0,"undo"),(1,"redo")]:
                click(970,22)
                click(612,360)
                screenshot("file-history-"+direction)
                click(1154,210)
                def pending():
                    return [a for a in call("approvals",session=sid) if a["state"]=="pending"]
                until(pending,"request-"+direction)
                requests=pending()
                assert len(requests)==1 and json.loads(requests[0]["details"])["direction"]==direction
                assert path.exists() == (side==0)
                assert call("list_file_changes",session=sid)[0]["side"]!=side
                button=primary_center(1141,232,412)
                screenshot("file-approval-"+direction)
                click(1172,button)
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
            click(865,259)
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
            until(image_received,"browser-attachment")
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
                        if 150 <= x2-x1 <= 350 and abs(s1-s2) <= 3 and abs(e1-e2) <= 3:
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
                    if points:
                        xs = [p[0] for p in points]
                        rows = {}
                        for x,y in points:
                            rows.setdefault(y,[]).append(x)
                        lines = sorted(y for y,items in rows.items() if len(items) >= 500)
                        if len(lines) >= 2 and max(xs)-min(xs) > 600:
                            inner_bottom = lines[-2] if len(lines) >= 3 else lines[-1]
                            return (min(xs),lines[0],max(xs),lines[-1],inner_bottom)
                    time.sleep(.1)
                raise AssertionError("missing composer")
            def model_trigger_center():
                left,top,right,bottom,inner_bottom = composer_box()
                frame = capture()
                points = [(x,y) for y in range(inner_bottom-45,inner_bottom-8)
                          for x in range(left+10,right-44)
                          if rgb_close(frame.getpixel((x,y)),C_ACCENT,12)]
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
            def rewind_center():
                for _ in range(30):
                    frame = capture()
                    points = [(x,y) for y in range(50,250) for x in range(280,1225)
                              if rgb_close(frame.getpixel((x,y)),C_MUTED,2)]
                    if points:
                        xs = [p[0] for p in points]; ys = [p[1] for p in points]
                        left,right = min(xs),max(xs)
                        top,bottom = min(ys),max(ys)
                        if right-left > 200 and bottom-top > 30:
                            clusters = dark_clusters((left,top+8,right,top+40),
                                                     threshold=150,gap=2)
                            if len(clusters) >= 4:
                                return clusters[-2][0],clusters[-2][1]
                    time.sleep(.1)
                raise AssertionError("missing rewind button")
            def redo_center():
                left,top,right,bottom,inner_bottom = composer_box()
                clusters = dark_clusters((left+10,top+4,right-10,top+42),
                                         threshold=180,gap=6)
                if not clusters:
                    raise AssertionError("missing redo button")
                return clusters[-1][0],clusters[-1][1]
            click(*model_trigger_center())
            model_menu = wait_popover()
            screenshot("models")
            bands = text_bands(model_menu)
            if len(bands) < 4:
                raise AssertionError("missing Fixture Large item")
            click((model_menu[0]+model_menu[2])//2,
                  (bands[3][0]+bands[3][1])//2)
            wait_popover_closed()
            click(*effort_trigger_center())
            effort_menu = wait_popover()
            screenshot("model-efforts")
            bands = text_bands(effort_menu)
            if not bands:
                raise AssertionError("missing high effort item")
            click((effort_menu[0]+effort_menu[2])//2,
                  (bands[-1][0]+bands[-1][1])//2)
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
            click(*rewind_center())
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
            click(997,72)
            click(1143,108)
            click(920,187)
            type_text("Shelf Notes")
            click(940,250)
            type_text("Shelf draft v1")
            click(1160,139)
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
            click(931,72)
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
                return sum(count for count,color in colors if color[0]>180 and color[1]<120 and color[2]<120)
            def popover_height():
                # Measure the visible popover by its paired vertical border runs.
                frame=ImageGrab.grab(bbox=(0,0,width,height),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                border=C_BORDER
                columns={}
                for x in range(280,1235):
                    best=0; start=None; prev=None; best_start=None
                    for y in range(20,800):
                        if rgb_close(frame.getpixel((x,y)),border,3):
                            if prev is None or y!=prev+1:
                                start=y
                            if y-start+1>best:
                                best=y-start+1; best_start=start
                            prev=y
                        else:
                            prev=None
                    if best>=100:
                        columns[x]=(best_start,best_start+best-1)
                for x1 in sorted(columns):
                    for x2 in range(x1+280,x1+301):
                        if x2 in columns:
                            top=max(columns[x1][0],columns[x2][0])
                            bottom=min(columns[x1][1],columns[x2][1])
                            if bottom-top>=100:
                                return bottom-top
                return None
            main_editor=(285,640,765,700)
            side_editor=(785,690,1205,750)
            banner=(280,48,1200,76)
            # Open the side panel without a child so its draft shares the
            # new-side slot used by the /side command.
            click(1208,22)
            click(970,72)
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
            click(895,176)
            until(lambda: (popover_height() or 0)>190,"side-model-menu")
            screenshot("side-command-model-menu")
            side_menu_height=popover_height()
            assert side_menu_height and side_menu_height>190,side_menu_height
            click(745,311)
            time.sleep(.35)
            click(800,176)
            time.sleep(.35)
            click(835,128)
            time.sleep(.35)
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
            until(lambda: (popover_height() or 0)>side_menu_height+40,"main-model-menu")
            screenshot("side-command-main-menu")
            main_menu_height=popover_height()
            assert main_menu_height and main_menu_height>side_menu_height+40,(main_menu_height,side_menu_height)
            click(500,300)
            until(lambda: popover_height() is None,"main-model-menu-close")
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
                            if abs(r-72)<=18 and abs(g-93)<=18 and abs(b-222)<=18:
                                points.append((x,y))
                    if len(points)>=20:
                        cx=sum(p[0] for p in points)//len(points)
                        cy=sum(p[1] for p in points)//len(points)
                        return (box[0]+cx,box[1]+cy)
                    time.sleep(.1)
                raise AssertionError("missing switch-back accent button")
            main_ids_before=[(task["id"],task["prompt"]) for task in main_history()]
            side_editor=(785,690,1205,750)
            click(1208,22)
            click(970,72)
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
            click(900,150)
            time.sleep(.35)
            # Close the popup, then use the select's keyboard stepping to pick
            # the next option ("sidepnew") instead of a brittle list-row click.
            key("Escape")
            time.sleep(.15)
            key("Down")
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
            click(600,400)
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
            click(235,426)
            screenshot("project-dialog")
            type_text("scoped conversation")
            key("Return")
            def scoped_session():
                return next((item for item in call("sessions")
                             if item["title"]=="scoped conversation"),None)
            until(scoped_session,"project-session")
            session=scoped_session()
            assert session["project"]=="review" and session["agent"]=="local"
            marker=call("workspace",session=session["id"],action={"op":"read","path":"project-marker.txt"})
            assert marker=="Review checkout"
            click(1092,22)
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
            click(1092,22)
            def push_button():
                region=ImageGrab.grab(bbox=(785,748,900,781),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<240)>250
            until(push_button,"git-push-button")
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.35)
            ready_row=ImageGrab.grab(bbox=(785,748,900,781),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            ready_top=ImageGrab.grab(bbox=(784,88,1000,160),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            screenshot("git-push-ready")
            click(820,764)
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
            button=primary_center(1141,232,412)
            pending_row=ImageGrab.grab(bbox=(785,748,900,781),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            assert ImageChops.difference(ready_row,pending_row).getbbox()
            screenshot("git-push-pending")
            click(1172,button)
            def completed():
                return any(a["id"]==review["id"] and a["state"]=="completed"
                           for a in call("approvals",session=session))
            until(completed,"git-push-approval")
            refs=bare_refs()
            assert refs.returncode==0 and refs.stdout.strip()==f"{head} refs/heads/{branch}"
            assert subprocess.check_output(["git","rev-parse","HEAD"],
                cwd=project).decode().strip()==head
            def refreshed():
                panel=ImageGrab.grab(bbox=(1000,200,1230,330),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=panel.getcolors(panel.width*panel.height) or []
                if any(rgb_close(color,C_ACCENT,12) for _,color in colors):
                    return False
                row=ImageGrab.grab(bbox=(785,748,900,781),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                return not ImageChops.difference(ready_row,row).getbbox()
            until(refreshed,"git-push-refresh")
            top=ImageGrab.grab(bbox=(784,88,1000,160),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            assert ImageChops.difference(ready_top,top).getbbox()
            screenshot("git-push-completed")
            print("PASS: Git push approval, bare remote update and desktop refresh",flush=True)
        if "--terminal" in sys.argv and "--interactive" not in sys.argv:
            def viewport():
                return call("workspace",session=sid,action=dict(op="observe_terminal",id=terminal_id))
            until(lambda:any("ready-to-reattach" in line for line in viewport()["lines"]),
                  "terminal-fixture-screen")
            click(1121,22)
            click(918,107)
            def terminal_has_text():
                region=ImageGrab.grab(bbox=(780,144,1120,200),xdisplay=os.environ["DISPLAY"]).convert("RGB")
                return region.getpixel((0,0))==(16,24,39) and any(
                    100<=red<=200 and green>=170 and blue>=165
                    for _,(red,green,blue) in region.getcolors(maxcolors=region.width*region.height)
                )
            until(terminal_has_text,"terminal-reattach")
            screenshot("terminal-reattached")
            click(852,643)
            click(820,706)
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
            def plan_row():
                # Anchor on the first two full segments instead of CJK baselines.
                frame=ImageGrab.grab(bbox=(0,0,width,height),xdisplay=os.environ["DISPLAY"]).convert("RGB")
                for y in range(245,430):
                    if rgb_close(frame.getpixel((430,y)),C_SUCCESS,12) and rgb_close(frame.getpixel((618,y)),C_ACCENT,12):
                        return y
                raise AssertionError("missing completed and current plan segments")
            def sheet_open():
                frame=ImageGrab.grab(bbox=(790,70,1210,220),xdisplay=os.environ["DISPLAY"]).convert("RGB")
                return any(rgb_close(color,C_SUCCESS,12) and count>200 for count,color in frame.getcolors(100000))
            screenshot("progress-active")
            click(1094,plan_row()-23)
            until(sheet_open,"plan-sheet")
            screenshot("progress-sheet")
            click(1197,41)
            until(lambda: not sheet_open(),"close-plan")
            click(231,790)
            screenshot("progress-dark")
            click(1109,86)
            click(521,320)
            click(1096,754)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","finish-plan")
            progress=call("history",session=sid)[0]["progress"]
            assert len(progress["plan"])==4 and len(progress["tools"])==3
            assert all(row["state"]=="completed" for row in progress["plan"]+progress["tools"])
            screenshot("progress-completed")
            print("PASS: CPUI progress segments, detail sheet, close and agent completion")
        if "--questions" in sys.argv and "--interactive" not in sys.argv:
            click(1109,86)
            click(1096,754)
            assert call("history",session=sid)[0]["questions"][0]["state"]=="pending"
            click(521,320)
            click(496,text_field_center(856,390,530))
            type_text("keep summary")
            click(1095,91)
            click(1109,86)
            screenshot("question-form")
            click(231,790)
            screenshot("question-dark")
            click(1096,754)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","answer")
            task,=call("history",session=sid)
            assert task["output"]=="answer verified" and task["questions"][0]["state"]=="accepted"
            assert call("board")[0]["questions"]==0
            screenshot("question-receipt")
            print("PASS: CPUI validates, retains and submits a typed ACP answer")
        if "--steer" in sys.argv and "--interactive" not in sys.argv:
            click(551,665)
            type_text("include tests")
            screenshot("steering-active")
            click(1100,620)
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
            click(150,794)
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            edge=next(y for y in range(265,420) if shot.getpixel((574,y))!=(255,255,255))
            buttons=edge-26
            click(446,buttons)
            until(lambda: not state()["enabled"],"agent-drain")
            sid2=call("create",agent="acp",title="代理调度检查")["id"]
            for _ in range(2):
                call("submit",session=sid2,id=str(uuid.uuid4()),prompt="检查项目")
            assert state()["queued"]==2 and not state()["active"]
            click(501,buttons)
            click(670,398)
            click(450,475)
            click(828,primary_center(810,348,452))
            until(lambda: state()["concurrency"]==1,"agent-limit")
            click(446,buttons)
            until(lambda: state()["approvals"]==1,"agent-resume")
            assert state()["queued"]==1
            screenshot("agent-fleet")
            click(501,buttons)
            screenshot("agent-control")
            click(462,565)
            screenshot("agent-stop")
            assert state()["revision"]==3 and state()["approvals"]==1
            click(815,primary_center(848,440,627,C_DANGER))
            until(lambda: not state()["enabled"] and not state()["active"],"agent-stop")
            assert [v["state"] for v in call("history",session=sid2)]==["cancelled","queued"]
            click(501,buttons)
            click(733,565)
            click(815,primary_center(848,440,627,C_DANGER))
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
            def accent_pixels(box,color=C_ACCENT):
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,value in colors if rgb_close(value,color,10))
            def dismiss_notice():
                click(1199,62)
                time.sleep(.25)
            click(150,794)
            until(lambda: accent_pixels((970,75,1090,110))>500,"harness-page")
            screenshot("harness-light-1240x820")
            # Pi catalog card exposes the install method dialogue and policy.
            click(434,763)
            until(lambda: accent_pixels((780,570,870,620))>500,"harness-install-dialog")
            screenshot("harness-install-dialog")
            click(826,598)
            until(lambda: accent_pixels((780,570,870,620))==0,"harness-install-close")
            # Search narrows the catalog and shows the filtered empty state.
            click(860,92)
            type_text("claude")
            time.sleep(.45)
            screenshot("harness-search")
            click(860,92)
            key("a",True)
            type_text("no-such-harness")
            until(lambda: accent_pixels((720,270,870,305))>500,"harness-empty")
            screenshot("harness-empty")
            click(677,286)
            until(lambda: accent_pixels((720,270,870,305))==0,"harness-clear-search")
            # Rescan adds a newly present harness and removes it again.
            claude=bin_dir/"claude"
            claude.write_text("""#!/bin/sh
if [ "$1" = "--version" ]; then printf '2.0.0\n'; exit 0; fi
exit 1
""")
            claude.chmod(0o755)
            click(1160,92)
            until(lambda: harness_status()[1]["claude-cli"]["installed"],"harness-rescan-add")
            status,harnesses=harness_status()
            claude_info=harnesses["claude-cli"]
            assert claude_info["version"]=="2.0.0",claude_info
            assert claude_info["path"]==str(claude.resolve()),claude_info
            assert "claude-cli" in status["agents"],status["agents"]
            claude_agent=next(item for item in status["agent_details"] if item["name"]=="claude-cli")
            assert claude_agent["discovered"] and claude_agent["protocol"]=="claude",claude_agent
            assert claude_agent["provider"]=="Anthropic",claude_agent
            time.sleep(.5)
            screenshot("harness-rescan-added")
            dismiss_notice()
            claude.unlink()
            click(1160,92)
            until(lambda: not harness_status()[1]["claude-cli"]["installed"],"harness-rescan-remove")
            status,harnesses=harness_status()
            assert harnesses["claude-cli"]["version"]=="" and harnesses["claude-cli"]["path"]=="",harnesses["claude-cli"]
            assert "claude-cli" not in status["agents"],status["agents"]
            time.sleep(.5)
            screenshot("harness-rescan-removed")
            dismiss_notice()
            # Removing Pi clears the discovered agent and its catalog state.
            pi_source=pi.read_text()
            pi.unlink()
            click(1160,92)
            until(lambda: not harness_status()[1]["pi"]["installed"],"harness-rescan-remove-pi")
            status,harnesses=harness_status()
            assert status["agents"]==[],status["agents"]
            assert harnesses["pi"]["version"]=="" and harnesses["pi"]["path"]=="",harnesses["pi"]
            time.sleep(.5)
            screenshot("harness-empty-agents")
            dismiss_notice()
            pi.write_text(pi_source)
            pi.chmod(0o755)
            click(1160,92)
            until(lambda: harness_status()[1]["pi"]["installed"],"harness-rescan-add-pi")
            status,harnesses=harness_status()
            assert status["agents"]==["pi"],status["agents"]
            assert harnesses["pi"]["version"]=="1.12.0",harnesses["pi"]
            assert harnesses["pi"]["path"]==str(pi.resolve()),harnesses["pi"]
            time.sleep(.5)
            dismiss_notice()
            time.sleep(.3)
            # Dark 560x700 synthetic compact capture.
            click(230,794)
            lib.XResizeWindow(display,window,560,700)
            lib.XFlush(display)
            width,height=560,700
            time.sleep(.7)
            screenshot("harness-dark-560x700")
            print("PASS: Harness installed/missing catalog, Pi basic text and JSON/RPC notice, search/empty, install dialog and rescan add/remove",flush=True)
        if "--board" in sys.argv and "--interactive" not in sys.argv:
            run_id=question()
            until(lambda: call("inbox")[0]["kind"]=="WorkflowQuestion","workflow-question")
            click(52,92)
            if "--direct-answer" in sys.argv:
                click(520,302)  # Waiting tab
                click(346,460)  # Load the pending workflow question
                time.sleep(.6)
                click(432,554)
                type_text("core")
                screenshot("overview-answer-ready")
                click(1140,610)
                def completed_in_place():
                    run=call("workflow",action=dict(op="inspect",run=run_id))["run"]
                    return run["state"]=="completed" and run["output"]=="core"
                until(completed_in_place,"overview-workflow-answer")
                until(lambda: not any(c["questions"] for c in call("board")),"overview-cleared")
                screenshot("overview-answered")
                print("PASS: overview workflow answer and cleared waiting count")
                return
            # Use the card bottom edge, as typography varies by distribution.
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            edge=next(y for y in range(476,554) if shot.getpixel((770,y))!=(255,255,255))
            click(788,edge-29)
            until(lambda: call("board")[0]["pinned"],"pin")
            assert call("board")[0]["session"]["agent"]=="kernel"
            screenshot("session-board")
            click(230,22)
            # The narrow list column keeps the row read toggle before the
            # right-hand detail pane. The undo bar shifts the list down by
            # one row of height; select the waiting notice after that shift.
            click(612,330)
            until(lambda: call("inbox")[1]["seen"],"single-notice")
            assert not call("inbox")[0]["seen"] and not call("inbox")[2]["seen"]
            screenshot("notification-center")
            click(420,299)
            click(755,primary_center(755,240,430))
            until(lambda: call("inbox")[0]["seen"],"open-question")
            screenshot("question-notice")
            click(535,245)
            type_text("core")
            screenshot("board-answer-ready")
            click(346,primary_center(303,245,389))
            def answered():
                details=call("workflow",action=dict(op="inspect",run=run_id))
                return details["run"]["state"]=="completed" and details["run"]["output"]=="core"
            until(answered,"workflow-answer")
            artifact=comment()
            click(230,22)
            until(lambda: call("inbox")[0].get("reference")==artifact,"notice-reference")
            assert call("inbox")[0]["version"]==1
            click(420,299)
            click(755,primary_center(755,240,430))
            until(lambda: call("inbox")[0]["seen"],"open-comment")
            screenshot("archive-comment")
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            panel_top=next(y for y in range(243,290)
                           if rgb_close(shot.getpixel((1104,y-1)),C_BORDER,3) and
                           all(shot.getpixel((1104,y+i))==(255,255,255) for i in range(24)) and
                           any(shot.getpixel((1104,y+i))!=(255,255,255) for i in range(24,64)))
            click(1165,panel_top+52)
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
                frame=inbox_grab()
                bounds=[]; start=None
                for y in range(140,height-20):
                    if not rgb_close(frame.getpixel((420,y)),C_DESK,2):
                        if start is None:
                            start=y
                    elif start is not None:
                        if 56<=y-start<=74:
                            bounds.append((start,y-1))
                        start=None
                return bounds
            def inbox_order():
                notices=call("inbox")
                return ([n for n in notices if n["waiting"]]
                    +[n for n in notices if not n["waiting"] and not n["seen"]]
                    +[n for n in notices if not n["waiting"] and n["seen"]])
            def inbox_selected_row():
                frame=inbox_grab()
                for index,(top,bottom) in enumerate(inbox_bounds()):
                    for y in (top,bottom):
                        if sum(1 for x in range(295,630)
                               if rgb_close(frame.getpixel((x,y)),C_ACCENT,12))>200:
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
            def inbox_outline_buttons(x0=660,x1=1210,y0=105,y1=None):
                frame=inbox_grab()
                y1=height-20 if y1 is None else min(y1,height)
                runs=[]
                for y in range(y0,y1):
                    start=None
                    for x in range(x0,min(x1,width)):
                        r,g,b=frame.getpixel((x,y))
                        edge=214<=r<=222 and 214<=g<=222 and 216<=b<=224 and abs(r-g)<=1 and 0<=b-r<=3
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
            def inbox_option_cards(top):
                frame=inbox_grab()
                edges=[y for y in range(top+300,min(top+620,height))
                       if sum(1 for x in range(690,1170)
                              if rgb_close(frame.getpixel((x,y)),C_BORDER,3))>350]
                return [(a+b)//2 for a,b in zip(edges,edges[1:]) if 42<=b-a<=70]
            def inbox_input_center(top):
                frame=inbox_grab()
                edges=[y for y in range(top+430,min(top+740,height))
                       if sum(1 for x in range(690,1170)
                              if rgb_close(frame.getpixel((x,y)),C_BORDER,3))>350]
                centers=[(a+b)//2 for a,b in zip(edges,edges[1:]) if 28<=b-a<=38]
                assert centers,"missing inbox text input"
                return centers[0]
            def inbox_textarea_center(top):
                frame=inbox_grab()
                edges=[y for y in range(top+300,min(top+500,height))
                       if sum(1 for x in range(690,1170)
                              if rgb_close(frame.getpixel((x,y)),C_BORDER,3))>350]
                centers=[(a+b)//2 for a,b in zip(edges,edges[1:]) if 42<=b-a<=65]
                assert centers,"missing inbox textarea"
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
            click(286,22)
            until(lambda: inbox_dark((345,height-190,900,height-100))>0,"main-draft-kept")
            screenshot("inbox-selection-kept-main")
            click(230,22)
            inbox_wait_rows(7)
            _,agent_index,agent_order=inbox_click(lambda n:n["kind"]=="AgentQuestion")
            assert inbox_selected_row()==agent_index
            top=inbox_top()
            click(*inbox_outline_buttons(y0=top+70)[-1])
            for _ in range(50):
                if inbox_input(top):
                    break
                time.sleep(.1)
            assert inbox_input(top),"agent question form did not load"
            click(900,inbox_option_cards(top)[1])
            click(850,inbox_input_center(top))
            type_text("token=abcd")
            time.sleep(.25)
            screenshot("inbox-agent-failure-ready")
            y=primary_center(1104,top+560,height-10)
            click(1104,y)
            time.sleep(.7)
            history=call("history",session=question_sid)
            assert history[0]["state"]=="running" and history[0]["questions"][0]["state"]=="pending",history
            assert next(n for n in call("inbox")
                        if n["session"]==question_sid and n["kind"]=="AgentQuestion")["waiting"]
            # The Server rejects credential-like input. The failure prompt must
            # survive the automatic reload so it can be read and retried, and
            # the form keeps its structured draft.
            until(lambda: inbox_danger((680,top+250,1100,top+330))>50,
                  "inbox-write-error-visible")
            time.sleep(.4)
            assert inbox_danger((680,top+250,1100,top+330))>50,\
                "write error prompt was cleared by the automatic reload"
            screenshot("inbox-agent-write-rejected")
            click(850,inbox_input_center(top))
            key("a",True)
            key("BackSpace")
            type_text("keep summary")
            time.sleep(.25)
            assert inbox_danger((680,top+250,1100,top+330))>50,\
                "write error prompt disappeared while retrying"
            screenshot("inbox-agent-answer-ready")
            y=primary_center(1104,top+560,height-10)
            click(1104,y)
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
            click(1147,143)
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
            for _ in range(50):
                if inbox_textarea(top):
                    break
                time.sleep(.1)
            assert inbox_textarea(top),"workflow question form did not load"
            click(850,inbox_textarea_center(top))
            type_text("core")
            time.sleep(.25)
            screenshot("inbox-workflow-ready")
            y=primary_center(1104,top+360,height-10)
            click(1104,y)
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
            inbox_selected_seq(approval_notice["seq"])
            screenshot("inbox-workflow-answered-next")
            top=inbox_top()
            approve_y=primary_center(1115,top+380,height-10)
            screenshot("inbox-approval-ready")
            order_before=inbox_order()
            approval_index=next(i for i,n in enumerate(order_before)
                                if n["seq"]==approval_notice["seq"])
            expected_next=(order_before[approval_index+1] if approval_index+1<len(order_before)
                           else order_before[approval_index-1])["seq"]
            click(1140,approve_y)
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
            click(1147,143)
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
            click(1147,143)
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
            assert not stale_notices[0]["seen"] and not stale_notices[1]["seen"],stale_notices
            assert [n["seq"] for n in inbox_order() if n["waiting"]]==[stale_notices[0]["seq"]]
            time.sleep(.6)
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
            y=primary_center(1104,top+360,height-10)
            click(1104,y)
            time.sleep(.8)
            stale=call("workflow",action=dict(op="inspect",run=stale_run["id"]))
            assert stale["run"]["state"]=="question" and stale["run"]["paused"],stale
            assert stale["run"]["node"]=="next" and stale["run"]["question"]=="第二问？",stale
            assert all(step["state"]!="answered" for step in stale["steps"]
                       if step["node"]=="next"),stale
            assert inbox_primary((1090,top+380,1180,height-20))==0,"paused workflow still shows submit"
            screenshot("inbox-stale-target-paused")
            width,height=640,700
            lib.XResizeWindow(display,window,width,height)
            lib.XFlush(display)
            time.sleep(.7)
            narrow_list=inbox_bounds()
            assert len(narrow_list)>=3,narrow_list
            screenshot("inbox-narrow-list")
            narrow_row=narrow_list[min(1,len(narrow_list)-1)]
            click(420,(narrow_row[0]+narrow_row[1])//2)
            time.sleep(.5)
            assert inbox_bounds()==[],inbox_bounds()
            screenshot("inbox-narrow-detail")
            click(69,133)
            time.sleep(.5)
            assert len(inbox_bounds())>=len(narrow_list),(len(inbox_bounds()),len(narrow_list))
            screenshot("inbox-narrow-back")
            print("PASS: two-column inbox groups, structured question, workflow answer, read next/undo, approval, failure and stale target, narrow navigation",flush=True)
        if "--inbox-later" in sys.argv and "--interactive" not in sys.argv:
            def later_grab():
                return ImageGrab.grab(bbox=(0,0,width,height),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
            def later_bounds():
                frame=later_grab()
                bounds=[]; start=None
                for y in range(140,height-20):
                    if not rgb_close(frame.getpixel((420,y)),C_DESK,2):
                        if start is None:
                            start=y
                    elif start is not None:
                        if 56<=y-start<=74:
                            bounds.append((start,y-1))
                        start=None
                return bounds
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
                        expected=70 if order[index].get("snooze_until") else 66
                        if bounds[index][1]-bounds[index][0]+1==expected:
                            click(420,(bounds[index][0]+bounds[index][1])//2)
                            return order[index],index
                    time.sleep(.1)
                screenshot("failed-inbox-later-row")
                raise AssertionError(("inbox later row",later_order(),later_bounds()))
            def later_outline_buttons(x0=660,x1=1210,y0=105,y1=None):
                frame=later_grab()
                y1=height-20 if y1 is None else min(y1,height)
                runs=[]
                for y in range(y0,y1):
                    start=None
                    for x in range(x0,min(x1,width)):
                        r,g,b=frame.getpixel((x,y))
                        edge=214<=r<=222 and 214<=g<=222 and 216<=b<=224 \
                            and abs(r-g)<=1 and 0<=b-r<=3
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
                return (exact_pixels((275,55,650,110),C_ACCENT),
                        exact_pixels((275,55,650,110),C_WARNING))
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
            assert bounds[-1][1]-bounds[-1][0]+1==70,bounds
            screenshot("inbox-later-snoozed")
            # Later detail, then reschedule to 1 天 and cancel the snooze.
            later_click_row(lambda n:n["seq"]==later_notice["seq"])
            time.sleep(.5)
            assert later_cancel_button()
            screenshot("inbox-later-detail")
            before_reschedule=call("status")["now"]
            click(*later_preset(1))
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
            def find_dialog_color(color):
                box=(690,360,870,600)
                region=ImageGrab.grab(bbox=box,xdisplay=os.environ["DISPLAY"]).convert("RGB")
                pixels=region.load()
                xs=[]; ys=[]
                for y in range(region.height):
                    for x in range(region.width):
                        if pixels[x,y]==color:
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
            until(lambda: dark_pixels((300,480,400,515))>0 and dark_pixels((765,480,815,515))>0,"overview-cards")
            screenshot("overview-actions-running-idle")
            assert call("board")[0]["session"]["id"]==running_sid
            # A running card must not be archived; the confirmation is visibly disabled.
            click(378,497)
            disabled=wait_dialog_button((163,174,238),"archive-busy-disabled")
            screenshot("overview-archive-busy")
            click(*disabled)
            time.sleep(.35)
            assert find_dialog_color((163,174,238)) is not None,"busy archive dialog closed"
            assert not next(s for s in call("sessions") if s["id"]==idle_sid)["archived"]
            assert task_state(running_sid,running_task)=="running"
            click(disabled[0]-78,disabled[1])
            until(lambda: find_dialog_color((163,174,238)) is None,"archive-busy-close")
            # Stop confirmation: cancel first leaves every task untouched.
            click(347,497)
            stop=wait_dialog_button(C_DANGER,"stop-dialog")
            screenshot("overview-stop-confirm")
            click(stop[0]-78,stop[1])
            until(lambda: find_dialog_color(C_DANGER) is None,"stop-dialog-close")
            assert task_state(running_sid,running_task)=="running"
            assert task_state(running_sid,queued_task)=="queued"
            assert task_state(idle_sid,idle_task)=="completed"
            screenshot("overview-stop-cancel")
            # Confirming stop cancels only the snapshotted running task.
            click(347,497)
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
            # Idle card archives after confirmation and leaves the overview.
            click(802,497)
            archive=wait_dialog_button(C_ACCENT,"archive-dialog")
            screenshot("overview-archive-confirm")
            click(*archive)
            until(lambda: next(s for s in call("sessions") if s["id"]==idle_sid)["archived"],"archive-idle")
            until(lambda: dark_pixels((765,480,815,515))==0,"overview-archive-removed")
            screenshot("overview-archived")
            assert next(c for c in call("board") if c["session"]["id"]==idle_sid)["session"]["archived"]
            # Existing archive page restores the session.
            click(1176,264)
            until(lambda: dark_pixels((1140,130,1205,160))>0,"archive-page")
            screenshot("overview-archive-page")
            click(1159,141)
            until(lambda: not next(s for s in call("sessions") if s["id"]==idle_sid)["archived"],"restore-idle")
            until(lambda: dark_pixels((1140,130,1205,160))==0,"archive-page-restored")
            screenshot("overview-restored-archive")
            click(52,92)
            until(lambda: dark_pixels((765,480,815,515))>0,"overview-restored-card")
            screenshot("overview-restored")
            assert task_state(idle_sid,idle_task)=="completed"
            assert task_state(running_sid,running_task)=="cancelled"
            print("PASS: overview stop confirmation, busy archive guard, idle archive and archive-page restore",flush=True)
            if "--batch-archive" in sys.argv:
                click(1080,264)
                archive=wait_dialog_button(C_ACCENT,"batch-archive-dialog")
                screenshot("overview-batch-archive-confirm")
                click(*archive)
                until(lambda: all(next(s for s in call("sessions") if s["id"]==sid)["archived"]
                      for sid in (idle_sid,running_sid)),"batch-archive-sessions")
                until(lambda: dark_pixels((300,480,1100,515))==0,"overview-batch-archive-removed")
                screenshot("overview-batch-archived")
                print("PASS: batch archive submits every idle session in the current filter",flush=True)
        if "--first-memory" in sys.argv and "--interactive" not in sys.argv:
            # Home defaults to the first configured Agent; switch to the text
            # adapter that records the exact stdin delivered to the process.
            click(1057,457)
            time.sleep(.3)
            screenshot("first-memory-agent-menu")
            click(883,351)
            time.sleep(.4)
            assert call("sessions")==[]
            click(393,457)
            time.sleep(.45)
            screenshot("first-memory-library")
            click(960,197)
            type_text("fm-alpha")
            click(1148,197)
            def filtered_memory_list():
                region=ImageGrab.grab(bbox=(900,430,1080,530),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(1)
                return colors is not None and colors[0][1]==(255,255,255)
            until(filtered_memory_list,"first-memory-search")
            screenshot("first-memory-search")
            click(1146,352)
            time.sleep(.35)
            screenshot("first-memory-selected")
            click(1148,757)
            time.sleep(.4)
            screenshot("first-memory-draft")
            assert call("sessions")==[]
            prompt="first-memory-task"
            click(600,415)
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
                region=ImageGrab.grab(bbox=(345,356,900,416),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<100)
            def chip_dark_pixels():
                region=ImageGrab.grab(bbox=(350,340,530,372),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<120)
            # Home defaults to the other configured Agent; switch to the text
            # adapter that records the exact stdin delivered to the process.
            click(1057,457)
            time.sleep(.3)
            click(883,351)
            time.sleep(.4)
            assert call("sessions")==[]
            if "--draft-shortcut" in sys.argv:
                click(600,415)
                type_text("stash-first-task")
                until(lambda: editor_dark_pixels()>0,"draft-shortcut-visible")
                screenshot("draft-shortcut-badge")
                click(52,92)
                time.sleep(.3)
                click(60,60)
                until(lambda: editor_dark_pixels()>0,"draft-shortcut-direct-return")
                screenshot("draft-shortcut-return")
                key("s",shift=True,alt=True)
                until(lambda: editor_dark_pixels()==0,"draft-shortcut-stashed")
                screenshot("draft-shortcut-stashed")
                click(1200,62)
                assert call("sessions")==[]
                click(440,457)
                screenshot("draft-shortcut-menu")
                click(460,344)
                until(lambda: editor_dark_pixels()>0,"draft-shortcut-restored")
                screenshot("draft-shortcut-restored")
                verify_prefs_clean()
                print("PASS: new-session draft badge, direct return, Alt+Shift+S stash and restore",flush=True)
                return
            # Capture the empty new-session stash box as the isolation baseline.
            click(440,457)
            screenshot("stash-empty-new-session")
            empty_stash_menu=ImageGrab.grab(bbox=(405,256,735,441),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            click(800,400)
            # Reference one synthetic Host memory so chips and first-task
            # context can be checked across stash, swap and restore.
            click(393,457)
            def stash_memory_loaded():
                region=ImageGrab.grab(bbox=(1120,338,1170,366),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
                colors=region.getcolors(region.width*region.height) or []
                return sum(count for count,color in colors if max(color)<180)>20
            until(stash_memory_loaded,"stash-memory-library")
            click(1146,352)
            time.sleep(.35)
            screenshot("stash-memory-selected")
            click(1148,757)
            time.sleep(.4)
            screenshot("stash-memory-chip")
            first="stash-first-task"
            second="stash-second-draft"
            click(600,415)
            type_text(first)
            until(lambda: editor_dark_pixels()>0,"stash-draft-visible")
            screenshot("stash-draft-with-memory")
            click(440,486)
            screenshot("stash-menu-with-memory")
            click(500,417)
            until(lambda: editor_dark_pixels()==0,"stash-editor-cleared")
            screenshot("stash-first-saved")
            click(1200,62)
            assert call("sessions")==[]
            verify_prefs_clean()
            click(600,415)
            type_text(second)
            click(440,457)
            screenshot("stash-swap-ready")
            click(460,344)
            screenshot("stash-swapped")
            # Close the popover explicitly so clear/undo do not depend on
            # whether a swap leaves the menu open.
            click(800,400)
            click(1200,62)
            assert chip_dark_pixels()>0
            click(440,486)
            click(490,443)
            screenshot("stash-cleared")
            click(1200,62)
            click(440,486)
            click(500,414)
            time.sleep(.4)
            click(800,400)
            click(1200,62)
            click(440,486)
            screenshot("stash-restored")
            click(800,400)
            click(1200,62)
            assert chip_dark_pixels()>0
            click(600,415)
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
            click(665,509)
            time.sleep(.6)
            assert len(call("sessions"))==1
            click(1200,62)
            click(440,457)
            screenshot("stash-new-session-isolated")
            isolated_stash_menu=ImageGrab.grab(bbox=(405,256,735,441),
                xdisplay=os.environ["DISPLAY"]).convert("RGB")
            assert ImageChops.difference(empty_stash_menu,isolated_stash_menu).getbbox() is None
            click(800,400)
            click(100,358)
            time.sleep(.6)
            screenshot("stash-session-view")
            click(440,731)
            screenshot("stash-session-stash")
            click(460,618)
            click(800,400)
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
            click(1063,22)
            click(1163,185)
            click(393,731)
            screenshot("memory-select")
            click(1145,297)
            click(1153,754)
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
            click(230,788)
            click(1150,22)
            screenshot("dual-dark")
        if "--tools" in sys.argv and "--interactive" not in sys.argv:
            click(52,187)
            click(682,66)
            click(1158,primary_center(1118,185,290))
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
            click(52,187)
            click(682,66)
            screenshot("mcp-ready")
            click(1150,645)
            screenshot("mcp-reading")
            primary_center(845,560,695)
            screenshot("mcp-result")
        if "--studio" in sys.argv and "--interactive" not in sys.argv:
            click(1028,22)
            click(1074,118)
            screenshot("designer")
            click(1158,118)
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

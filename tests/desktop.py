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
BIN = ROOT / "target" / os.getenv("PROFILE", "debug")
SHOTS = ROOT / "target" / "screens"
SHOTS.mkdir(exist_ok=True)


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
    if "--questions" in sys.argv or "--progress" in sys.argv:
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
    server=None
    app=None
    if managed:
        import threading
        from http.server import BaseHTTPRequestHandler,ThreadingHTTPServer
        for key in ("ASTER_URL","ASTER_TOKEN"):
            env.pop(key,None)
        env.update(ASTER_DATA_DIR=str(root/"host"),HOME=str(root))
        directory=root/"host"
        directory.mkdir(mode=0o700)
        (directory/"host.token").write_text(token)
        (directory/"host.token").chmod(0o600)
        (directory/"host.toml").write_text(f'listen="127.0.0.1:{port}"\ndatabase="{root}/host.sqlite"\nparallel=2\n')
        class LocalService(BaseHTTPRequestHandler):
            def log_message(self,*args): pass
            def do_GET(self):
                assert self.path=="/v1/models"
                self.server.queries+=1
                data=json.dumps({"data":[{"id":"local-one"},{"id":"local-alt"}]}).encode()
                self.send_response(200)
                self.send_header("Content-Type","application/json")
                self.end_headers()
                self.wfile.write(data)
            def do_POST(self):
                assert self.path=="/v1/chat/completions"
                data=json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                self.server.calls.append(data)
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
        threading.Thread(target=remote.serve_forever,daemon=True).start()
        preview_url=f"http://127.0.0.1:{remote.server_port}/v1"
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
        if not managed and not os.getenv("ASTER_EMPTY_TEST"):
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
        if "--models" in sys.argv:
            sid=call("create",agent="options",title="模型与额度")["id"]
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
        def primary_center(x, low, high, color=(72,93,222)):
            """Find a full-height accent edge in this isolated light-theme window.
            Font metrics differ across Linux distributions even at the same DPI.
            """
            from itertools import groupby
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.35)
            for _ in range(50):
                strip=ImageGrab.grab(bbox=(x,low,x+1,high),xdisplay=os.environ["DISPLAY"])
                pos=low
                pixels=strip.convert("RGB").load()
                for rgb,run in groupby(pixels[0,i] for i in range(high-low)):
                    size=len(list(run))
                    if rgb==color and 21<=size<=36:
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
                edges = [y for y in range(high-low) if pixels.getpixel((0,y))==(228,228,231)]
                centers = [(a+b)//2 for a,b in zip(edges,edges[1:]) if 28<=b-a<=38]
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
        def key(name,command=False,shift=False):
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
            if shift: send("Shift_L",1)
            send(name,1)
            send(name,0)
            if shift: send("Shift_L",0)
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
            click(508,666)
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
            screenshot("provider-connected")
            print("PASS: bundled host first-run model setup, explicit model list selection and streamed chat",flush=True)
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
            click(410,primary_center(373,155,347,(220,38,38)))
            until(lambda:not installed.exists(),"plugin-remove")
            print("PASS: review, install and run local WASM plugin, append draft, manual send, uninstall",flush=True)
        if "--access" in sys.argv and "--interactive" not in sys.argv:
            def grant():
                return call("project_access",project="isolated")["access"]
            assert not any(grant().values())
            click(448,731)
            click(555,646)
            screenshot("project-authorization")
            click(392,420)
            click(795,primary_center(844,529,616))
            until(lambda:grant()["read_files"],"grant-read")
            assert sum(grant().values())==1
            assert call("workspace",session=sid,action={"op":"read","path":"marker.md"})=="project-local"
            click(448,731)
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
            click(1072,730)
            time.sleep(.4)
            screenshot("models")
            click(922,512)
            click(531,730)
            screenshot("model-efforts")
            click(548,684)
            click(508,660)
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
            click(1086,90)
            until(lambda: not call("history",session=sid),"rewind")
            assert call("rewound",session=sid)["redo"]["id"]==task["id"]
            screenshot("rewound-composer")
            click(1109,628)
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
        if "--workbench" in sys.argv and "--interactive" not in sys.argv:
            key("n", True)
            time.sleep(.45)
            click(427,328)
            click(425,349)
            type_text(str(root/"integrated"))
            click(429,410)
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
                    if frame.getpixel((430,y))==(8,122,102) and frame.getpixel((618,y))==(72,93,222):
                        return y
                raise AssertionError("missing completed and current plan segments")
            def sheet_open():
                frame=ImageGrab.grab(bbox=(790,70,1210,220),xdisplay=os.environ["DISPLAY"]).convert("RGB")
                return any(color==(8,122,102) and count>200 for count,color in frame.getcolors(100000))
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
            edge=next(y for y in range(265,360) if shot.getpixel((574,y))!=(255,255,255))
            buttons=edge-26
            click(492,buttons)
            until(lambda: not state()["enabled"],"agent-drain")
            sid2=call("create",agent="acp",title="代理调度检查")["id"]
            for _ in range(2):
                call("submit",session=sid2,id=str(uuid.uuid4()),prompt="检查项目")
            assert state()["queued"]==2 and not state()["active"]
            click(559,buttons)
            click(670,398)
            click(450,475)
            click(828,primary_center(810,348,452))
            until(lambda: state()["concurrency"]==1,"agent-limit")
            click(492,buttons)
            until(lambda: state()["approvals"]==1,"agent-resume")
            assert state()["queued"]==1
            screenshot("agent-fleet")
            click(559,buttons)
            screenshot("agent-control")
            click(462,565)
            screenshot("agent-stop")
            assert state()["revision"]==3 and state()["approvals"]==1
            click(815,primary_center(848,440,627,(220,38,38)))
            until(lambda: not state()["enabled"] and not state()["active"],"agent-stop")
            assert [v["state"] for v in call("history",session=sid2)]==["cancelled","queued"]
            click(559,buttons)
            click(733,565)
            click(815,primary_center(848,440,627,(220,38,38)))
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
        if "--board" in sys.argv and "--interactive" not in sys.argv:
            run_id=question()
            until(lambda: call("inbox")[0]["kind"]=="WorkflowQuestion","workflow-question")
            click(52,92)
            # Use the card bottom edge, as typography varies by distribution.
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            edge=next(y for y in range(476,554) if shot.getpixel((770,y))!=(255,255,255))
            click(788,edge-29)
            until(lambda: call("board")[0]["pinned"],"pin")
            assert call("board")[0]["session"]["agent"]=="kernel"
            screenshot("session-board")
            click(230,22)
            click(1146,274)
            until(lambda: call("inbox")[1]["seen"],"single-notice")
            assert not call("inbox")[0]["seen"] and not call("inbox")[2]["seen"]
            screenshot("notification-center")
            click(1182,201)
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
            click(1182,201)
            until(lambda: call("inbox")[0]["seen"],"open-comment")
            screenshot("archive-comment")
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            panel_top=next(y for y in range(243,290)
                           if shot.getpixel((1104,y-1))==(228,228,231) and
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

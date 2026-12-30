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
    server=subprocess.Popen([BIN/"aster-server","server.toml"],cwd=root,env=env)
    app=None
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
        if not os.getenv("ASTER_EMPTY_TEST"):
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
                edges = [y for y in range(high-low) if pixels.getpixel((0,y))==(225,230,239)]
                centers = [(a+b)//2 for a,b in zip(edges,edges[1:]) if 30<=b-a<=38]
                if len(centers)==1:
                    return low+centers[0]
                time.sleep(.1)
            raise AssertionError(("missing input",x,low,high))
        def click(x,y):
            xt.XTestFakeMotionEvent(display,0,x,y,0)
            lib.XFlush(display)
            time.sleep(.10)
            for down in (1,0):
                xt.XTestFakeButtonEvent(display,1,down,0)
                lib.XFlush(display)
                time.sleep(.07)
            xt.XTestFakeMotionEvent(display,0,2,2,0)
            lib.XFlush(display)
            time.sleep(.35)
        def key(name,command=False):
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
            send(name,1)
            send(name,0)
            if command: send("Control_L",0)
        def type_text(value):
            for char in value:
                key("space" if char==" " else char)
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
        if "--projects" in sys.argv and "--interactive" not in sys.argv:
            click(130,149)
            click(83,225)
            screenshot("project-overview")
            click(117,197)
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
            click(460,95)
            def git_viewport():
                return ImageGrab.grab(bbox=(292,172,710,268),
                    xdisplay=os.environ["DISPLAY"]).convert("RGB")
            until(lambda:git_viewport().getpixel((0,5))==(255,255,255),"git-initial-view")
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
            click(524,94)
            click(430,138)
            def terminal_has_text():
                region=ImageGrab.grab(bbox=(300,181,457,222),xdisplay=os.environ["DISPLAY"]).convert("RGB")
                return region.getpixel((0,0))==(16,24,39) and any(
                    100<=red<=200 and green>=170 and blue>=165
                    for _,(red,green,blue) in region.getcolors(maxcolors=region.width*region.height)
                )
            until(terminal_has_text,"terminal-reattach")
            screenshot("terminal-reattached")
            click(350,744)
            click(340,604)
            def fitted():
                screen=viewport()
                return screen["rows"]>18 and screen["cols"]>58
            until(fitted,"terminal-auto-size")
            wide=viewport()
            width,height=900,650
            lib.XResizeWindow(display,window,width,height)
            lib.XFlush(display)
            until(lambda:viewport()["rows"]<wide["rows"] and viewport()["cols"]<wide["cols"],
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
            click(1116,plan_row()-23)
            until(sheet_open,"plan-sheet")
            screenshot("progress-sheet")
            click(1197,41)
            until(lambda: not sheet_open(),"close-plan")
            click(231,790)
            screenshot("progress-dark")
            click(1135,107)
            click(521,339)
            click(1120,771)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","finish-plan")
            progress=call("history",session=sid)[0]["progress"]
            assert len(progress["plan"])==4 and len(progress["tools"])==3
            assert all(row["state"]=="completed" for row in progress["plan"]+progress["tools"])
            screenshot("progress-completed")
            print("PASS: CPUI progress segments, detail sheet, close and agent completion")
        if "--questions" in sys.argv and "--interactive" not in sys.argv:
            click(1135,107)
            click(1120,771)
            assert call("history",session=sid)[0]["questions"][0]["state"]=="pending"
            click(521,339)
            click(496,text_field_center(856,390,530))
            type_text("keep summary")
            click(1151,108)
            click(1135,107)
            screenshot("question-form")
            click(231,790)
            screenshot("question-dark")
            click(1120,771)
            until(lambda: call("history",session=sid)[0]["state"]=="completed","answer")
            task,=call("history",session=sid)
            assert task["output"]=="answer verified" and task["questions"][0]["state"]=="accepted"
            assert call("board")[0]["questions"]==0
            screenshot("question-receipt")
            print("PASS: CPUI validates, retains and submits a typed ACP answer")
        if "--steer" in sys.argv and "--interactive" not in sys.argv:
            click(551,718)
            type_text("include tests")
            screenshot("steering-active")
            click(1126,677)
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
            click(72,268)
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            edge=next(y for y in range(334,412) if shot.getpixel((580,y))!=(255,255,255))
            buttons=edge-35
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
            click(63,196)
            # Use the card bottom edge, as typography varies by distribution.
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            edge=next(y for y in range(500,600) if shot.getpixel((770,y))!=(255,255,255))
            click(788,edge-29)
            until(lambda: call("board")[0]["pinned"],"pin")
            assert call("board")[0]["session"]["agent"]=="kernel"
            screenshot("session-board")
            click(55,231)
            click(1149,292)
            until(lambda: call("inbox")[1]["seen"],"single-notice")
            assert not call("inbox")[0]["seen"] and not call("inbox")[2]["seen"]
            screenshot("notification-center")
            click(1188,220)
            until(lambda: call("inbox")[0]["seen"],"open-question")
            screenshot("question-notice")
            click(535,271)
            type_text("core")
            click(346,primary_center(317,245,389))
            def answered():
                details=call("workflow",action=dict(op="inspect",run=run_id))
                return details["run"]["state"]=="completed" and details["run"]["output"]=="core"
            until(answered,"workflow-answer")
            artifact=comment()
            click(52,233)
            until(lambda: call("inbox")[0].get("reference")==artifact,"notice-reference")
            assert call("inbox")[0]["version"]==1
            click(1188,220)
            until(lambda: call("inbox")[0]["seen"],"open-comment")
            screenshot("archive-comment")
            shot=ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            panel_top=next(y for y in range(264,330)
                           if shot.getpixel((1104,y))==(255,255,255) and
                           all(shot.getpixel((1104,y+i))==(255,255,255) for i in range(1,86)))
            click(1168,panel_top+59)
            def resolved():
                doc=call("artifact",action=dict(op="read",id=artifact,version=1))
                return doc["comments"][0]["resolved"]
            until(resolved,"resolve-old-comment")
            report()
            click(54,302)
            screenshot("usage-fixture")
            click(227,788)
            click(65,196)
            click(387,337)
            lib.XResizeWindow(display,window,560,760)
            lib.XFlush(display)
            width,height=560,760
            screenshot("compact-pins")
            print("PASS: CPUI pin, isolated notice, workflow answer, historical annotation and usage")
        if "--context" in sys.argv:
            note=call("memory",session=sid,action=dict(op="save",scope="project",title="项目检查",text="按工具链、版本控制的顺序检查。"))
            click(403,93)
            click(1167,230)
            click(414,774)
            screenshot("memory-select")
            click(1142,319)
            click(1153,754)
            click(667,723)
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
            click(1169,31)
            screenshot("dual-dark")
        if "--tools" in sys.argv and "--interactive" not in sys.argv:
            click(63,340)
            click(664,87)
            click(1157,primary_center(1190,216,303))
            submit_y=primary_center(1190,500,700)
            click(507,submit_y-45)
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
            click(1172,primary_center(1198,230,364))
            for _ in range(60):
                result=call("approvals",session=sid)[0]
                if result["state"]=="completed":
                    break
                time.sleep(.1)
            assert result["state"]=="completed" and remote.calls==[("/modern","review")]
            assert call("extension",action={"op":"result","approval":result["id"]})["structuredContent"]=={"text":"review"}
            time.sleep(.45)
            click(63,340)
            click(1150,primary_center(1190,500,700)+120)
            primary_center(845,560,695)
            screenshot("mcp-result")
        if "--studio" in sys.argv:
            click(63,340)
            click(1080,145)
            screenshot("designer")
            click(1170,140)
            click(1140,320)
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
            click(1165,199)
            screenshot("flow-review")
            click(1170,303)
            for _ in range(100):
                docs=call("artifact",action=dict(op="list",session=sid))
                if docs:
                    break
                time.sleep(.05)
            assert len(docs)==1 and docs[0]["version"]==1
            click(60,341)
            click(474,87)
            click(1164,267)
            screenshot("artifact")
        if "--interactive" in sys.argv:
            for line in sys.stdin:
                parts=line.strip().split()
                if not parts or parts[0]=="end":
                    break
                if parts[0]=="click":
                    click(int(parts[1]),int(parts[2]))
                elif parts[0]=="resize":
                    width,height=map(int,parts[1:3])
                    lib.XResizeWindow(display,window,width,height)
                    lib.XFlush(display)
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

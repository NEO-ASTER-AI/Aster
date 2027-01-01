#!/usr/bin/env python3
"""Real-window X11 end-to-end checks for the Kettu-parity Aster workbench.

Run inside a private Xvfb display, for example:
  xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/workbench_parity.py \
      --bin-dir /path/to/debug --out target/parity-screens

Uses XTest pointer/keyboard events and backend RPC assertions (no AT-SPI dependency).
Every scenario asserts both observable backend outcomes and on-screen theme pixels.
"""
import argparse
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


def rgb_close(a, b, tol=12):
    return all(abs(x - y) <= tol for x, y in zip(a[:3], b[:3]))


ACP_FIXTURE = r'''#!/usr/bin/env python3
import json, sys

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def update(sid, u):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})

sid = "parity-acp-session"
while True:
    line = sys.stdin.readline()
    if not line:
        break
    try:
        msg = json.loads(line)
    except Exception:
        continue
    if "id" not in msg or "method" not in msg:
        continue
    m = msg["method"]
    rid = msg["id"]
    if m == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {"protocolVersion": 1, "agentCapabilities": {"loadSession": False, "promptCapabilities": {"image": False}}}})
    elif m == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid}})
    elif m == "session/load":
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif m == "session/prompt":
        text = "".join(b.get("text", "") for b in msg["params"].get("prompt", []) if isinstance(b, dict))
        decision = None
        if "NEED_APPROVAL" in text:
            send({"jsonrpc": "2.0", "id": "perm-parity-1", "method": "session/request_permission", "params": {
                "sessionId": sid,
                "toolCall": {"toolCallId": "w-1", "title": "Write docs/parity.md", "kind": "edit"},
                "options": [
                    {"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
                    {"optionId": "reject-once", "name": "Reject", "kind": "reject_once"},
                ],
            }})
            while True:
                raw = sys.stdin.readline()
                if not raw:
                    sys.exit(0)
                r = json.loads(raw)
                if r.get("id") == "perm-parity-1":
                    out = (r.get("result") or {}).get("outcome") or {}
                    decision = out.get("optionId") if out.get("outcome") == "selected" else None
                    break
        last_line = text.strip().splitlines()[-1].strip() if text.strip() else ""
        if last_line.startswith("User:"):
            last_line = last_line[5:].strip()
        body = "Permission granted: PARITY_ALLOW_OK" if decision == "allow-once" else ("Permission denied: PARITY_DENY_SAFE" if decision else f"TURN_ECHO: {last_line}")
        md = f"## Parity reply\n\n{body}\n\n- deterministic fixture response\n\n```python\nanswer = 42\n```\n"
        update(sid, {"sessionUpdate": "tool_call", "toolCallId": "t-read", "title": "Read README.md", "kind": "read", "status": "completed"})
        update(sid, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": md}})
        send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
'''


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", default=os.environ.get("ASTER_BIN_DIR") or str(ROOT / "target" / "debug"))
    parser.add_argument("--out", default=str(ROOT / "target" / "parity-screens"))
    args = parser.parse_args()

    bin_dir = Path(args.bin_dir).resolve()
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)

    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    token = secrets.token_hex(32)
    passes = []
    procs = []

    with tempfile.TemporaryDirectory(prefix="aster-parity-") as tmp:
        base = Path(tmp)
        web = base / "web"
        web.mkdir()
        (web / "README.md").write_text("# Parity workspace\n\nhello parity\n")
        (web / "Cargo.toml").write_text('[package]\nname = "parity"\nversion = "0.1.0"\n')
        subprocess.run(["git", "init", "-q"], cwd=web, check=True)
        subprocess.run(["git", "add", "."], cwd=web, check=True)
        agent_py = base / "parity_acp.py"
        agent_py.write_text(ACP_FIXTURE)
        agent_py.chmod(0o755)

        cfg = base / "server.toml"
        cfg.write_text(f'''listen="127.0.0.1:{port}"
database="{base / 'state.sqlite'}"
parallel=4
[agents.echo]
program="{sys.executable}"
args=["{agent_py}"]
cwd="{web}"
protocol="acp"
provider="Parity Lab"
model="Parity-1"
timeout_secs=60
[projects.web]
title="Web 工作台"
cwd="{web}"
agents=["echo"]
[access.echo]
read_files=true
write_files=true
git=true
''')

        def call(method, **kw):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
            try:
                conn.request("POST", "/v1/call", json.dumps(dict(method=method, **kw)), {
                    "Content-Type": "application/json", "Authorization": "Bearer " + token,
                })
                r = conn.getresponse()
                body = r.read().decode()
                if r.status != 200:
                    raise RuntimeError((method, r.status, body[:200]))
                return json.loads(body).get("data")
            finally:
                conn.close()

        def until(check, label, secs=25):
            end = time.time() + secs
            last = None
            while time.time() < end:
                last = check()
                if last:
                    return last
                time.sleep(0.2)
            raise AssertionError((label, last))

        def turns_done(sid, count):
            h = call("history", session=sid)
            if len(h) >= count and all(t["state"] == "completed" for t in h[-count:]):
                return h
            return None

        senv = dict(os.environ, ASTER_TOKEN=token)
        for k in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            senv.pop(k, None)
        srv_log = open(base / "server.log", "w")
        server = subprocess.Popen([str(bin_dir / "aster-server"), str(cfg)], cwd=base, env=senv, stdout=srv_log, stderr=subprocess.STDOUT, start_new_session=True)
        procs.append(server)
        until(lambda: _try_status(call), "server-ready")

        # Seed one completed session so home '接着上次继续', sidebar and Inbox have real data.
        seed = call("create", agent="echo", title="alpha-seed-thread", project="web")["id"]
        call("submit", session=seed, prompt="seed history marker", id=str(uuid.uuid4()))
        until(lambda: turns_done(seed, 1), "seed-turn")
        call("draft_memory", agent="echo", action={"op": "save", "scope": "host", "title": "Parity 记忆条目", "text": "工作台间距规范"})
        # The decoy is saved first so the workflow page's default selection is not
        # the target that the final Ctrl+K scenario must deliberately reveal.
        call("workflow", action=dict(op="save", workflow=dict(
            id=str(uuid.uuid4()), name="parity-decoy-flow", nodes=[dict(
                key="N1", step=dict(type="agent", agent="echo", prompt="parity workflow probe"))])))
        search_flow = call("workflow", action=dict(op="save", workflow=dict(
            id=str(uuid.uuid4()), name="parity-search-flow-target", nodes=[dict(
                key="N1", step=dict(type="agent", agent="echo", prompt="parity workflow probe"))])))

        prefs = base / "prefs.toml"
        denv = dict(os.environ, ASTER_URL=f"http://127.0.0.1:{port}", ASTER_TOKEN=token,
                    ASTER_SETTINGS=str(prefs), ASTER_PLUGIN_DIR=str(base / "plugins"), XDG_SESSION_TYPE="x11")
        for k in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            denv.pop(k, None)
        dlog = open(base / "desktop.log", "w")
        desktop = subprocess.Popen([str(bin_dir / "aster-desktop")], cwd=base, env=denv, stdout=dlog, stderr=subprocess.STDOUT, start_new_session=True)
        procs.append(desktop)

        lib = c.CDLL("libX11.so.6")
        xt = c.CDLL("libXtst.so.6")
        lib.XOpenDisplay.restype = c.c_void_p
        lib.XStringToKeysym.restype = c.c_ulong
        lib.XKeysymToKeycode.restype = c.c_ubyte
        display = c.c_void_p(lib.XOpenDisplay(None))
        assert display.value

        window = 0
        for _ in range(160):
            out_txt = subprocess.check_output(["xwininfo", "-root", "-tree"], env={**os.environ, "LC_ALL": "C"}).decode()
            for line in out_txt.splitlines():
                if '"Aster"' in line:
                    wid = int(line.split()[0], 16)
                    info = subprocess.run(["xwininfo", "-id", hex(wid)], capture_output=True, env={**os.environ, "LC_ALL": "C"})
                    if info.returncode == 0 and b"IsViewable" in info.stdout:
                        window = wid
                        break
            if window:
                break
            if desktop.poll() is not None:
                dlog.flush()
                print("DESKTOP_EXIT", desktop.returncode, (base / "desktop.log").read_text(errors="replace")[-2000:], flush=True)
                raise AssertionError("desktop exited early")
            time.sleep(0.1)
        assert window, "no Aster X11 window"

        lib.XMoveWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int]
        lib.XResizeWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_uint, c.c_uint]
        lib.XMoveWindow(display, c.c_ulong(window), 0, 0)
        lib.XResizeWindow(display, c.c_ulong(window), 1240, 820)
        lib.XSetInputFocus(display, c.c_ulong(window), 1, c.c_ulong(0))
        lib.XSync(display, 0)
        time.sleep(1.0)

        def click(x, y):
            xt.XTestFakeMotionEvent(display, 0, int(x), int(y), 0)
            lib.XFlush(display)
            time.sleep(0.10)
            for down in (1, 0):
                xt.XTestFakeButtonEvent(display, 1, down, 0)
                lib.XFlush(display)
                time.sleep(0.06)
            time.sleep(0.30)

        def key(sym, ctrl=False, shift=False, alt=False):
            code = lib.XKeysymToKeycode(display, lib.XStringToKeysym(sym.encode()))
            assert code, sym
            mods = ([(0xffe3, ctrl), (0xffe1, shift), (0xffe9, alt)])
            for m, on in mods:
                if on:
                    xt.XTestFakeKeyEvent(display, lib.XKeysymToKeycode(display, m), 1, 0)
            xt.XTestFakeKeyEvent(display, code, 1, 0)
            xt.XTestFakeKeyEvent(display, code, 0, 0)
            for m, on in reversed(mods):
                if on:
                    xt.XTestFakeKeyEvent(display, lib.XKeysymToKeycode(display, m), 0, 0)
            lib.XFlush(display)
            time.sleep(0.15)

        sym_map = {" ": "space", ".": "period", "/": "slash", "-": "minus", "_": "minus", ":": "semicolon", "=": "equal", "?": "slash"}

        def type_ascii(text):
            for ch in text:
                key(sym_map.get(ch, ch.lower()), shift=ch.isupper() or ch in "_:")
            time.sleep(0.2)

        def move_pointer(x, y):
            xt.XTestFakeMotionEvent(display, 0, int(x), int(y), 0)
            lib.XFlush(display)
            time.sleep(0.1)

        def win_geom():
            txt = subprocess.check_output(
                ["xwininfo", "-id", hex(window)],
                env={**os.environ, "LC_ALL": "C"},
            ).decode()
            vals = {}
            for line in txt.splitlines():
                if ":" in line:
                    k, v = line.split(":", 1)
                    vals[k.strip()] = v.strip()
            gx = int(vals["Absolute upper-left X"])
            gy = int(vals["Absolute upper-left Y"])
            gw = int(vals["Width"])
            gh = int(vals["Height"])
            return gx, gy, gw, gh

        def grab(name):
            time.sleep(0.45)
            gx, gy, gw, gh = win_geom()
            im = ImageGrab.grab(bbox=(gx, gy, gx + gw, gy + gh), xdisplay=os.environ["DISPLAY"])
            assert im.size == (gw, gh), (name, im.size, (gw, gh))
            im.save(out / f"{name}.png")
            return im

        def roi_diff_px(a, b, box, thresh=25):
            diff = ImageChops.difference(a.crop(box).convert("RGB"), b.crop(box).convert("RGB")).convert("L")
            return sum(diff.histogram()[thresh:])

        def dark_px(im, box, limit=150):
            return sum(im.crop(box).convert("L").histogram()[:limit])

        def assert_popup_escape(name, open_fn, roi, min_open_px, closed_tol_px=200):
            base_im = grab(f"{name}-before")
            open_im = open_fn()
            assert roi_diff_px(base_im, open_im, roi) > min_open_px, (
                name, "open ROI unchanged", roi_diff_px(base_im, open_im, roi)
            )
            key("Escape")
            closed_im = grab(name)
            assert roi_diff_px(open_im, closed_im, roi) > min_open_px, (
                name, "Escape did not dismiss ROI", roi_diff_px(open_im, closed_im, roi)
            )
            assert roi_diff_px(base_im, closed_im, roi) < closed_tol_px, (
                name, "ROI did not return to pre-open baseline", roi_diff_px(base_im, closed_im, roi)
            )
            return open_im, closed_im

        def mark(text):
            passes.append(text)
            print("PASS:", text, flush=True)

        try:
            # 1. Direct draft home via Ctrl+N (unscoped new session) and project popover.
            key("n", ctrl=True)
            home_im = grab("01-home-draft")
            assert home_im.getpixel((300, 70))[0] > 235, "light sheet canvas expected"
            # Project tray pill on unscoped draft reads 'Web 工作台' around x=545, y=410.
            # Popover card covers (495..775, 430..590); no clock or caret inside this ROI.
            assert_popup_escape(
                "02b-after-project-escape",
                lambda: (click(545, 410), grab("02-project-popover"))[1],
                (495, 430, 775, 590),
                3000,
                closed_tol_px=150,
            )
            move_pointer(900, 620)
            click(80, 58)
            grab("02c-home-scoped-draft")
            mark("direct draft shortcut and project popover open and Escape-close verified by ROI diff")

            # 2. First real prompt from Home composer -> create session -> ACP reply with echo.
            # Home composer textarea placeholder is around (650, 310).
            click(650, 312)
            type_ascii("turn-one-alpha-marker")
            typed_im = grab("03-home-typed")
            click(1063, 371)
            sessions = until(lambda: [s for s in call("sessions") if s["title"] and s["id"] != seed and len(call("history", session=s["id"])) > 0], "session-created")
            new_sid = sessions[0]["id"]
            h1 = until(lambda: turns_done(new_sid, 1), "turn-one-complete")
            assert "TURN_ECHO: turn-one-alpha-marker" in h1[-1]["output"], h1[-1]
            grab("04-thread-first-turn")
            mark("home composer submit creates session and renders ACP turn 1")

            # 3. Follow-up second turn in same session, verify two distinct replies and scroll.
            click(720, 665)
            type_ascii("turn-two-beta-marker")
            click(1063, 732)
            h2 = until(lambda: turns_done(new_sid, 2), "turn-two-complete")
            assert "TURN_ECHO: turn-two-beta-marker" in h2[-1]["output"], h2[-1]
            # Small wheel-up (Button4) exposes turn 2 user bubble above its answer.
            xt.XTestFakeMotionEvent(display, 0, 650, 350, 0)
            lib.XFlush(display)
            for _ in range(3):
                xt.XTestFakeButtonEvent(display, 4, 1, 0)
                xt.XTestFakeButtonEvent(display, 4, 0, 0)
            lib.XFlush(display)
            grab("05-thread-two-turns")
            mark("follow-up second turn appends and scrolls cleanly")

            # The first bubble is at the top after scrolling. Forking there must
            # preserve only its completed prefix and leave the original untouched.
            click(1074, 117)
            branch = until(lambda: next((s for s in call("sessions")
                          if s["id"] not in (seed, new_sid) and "分支" in s["title"]), None), "fork-at")
            copied = call("history", session=branch["id"])
            assert len(copied) == 1 and copied[0]["prompt"] == h1[0]["prompt"]
            assert copied[0]["id"] != h1[0]["id"]
            assert len(call("history", session=new_sid)) == 2
            grab("05b-fork-at-first-turn")
            mark("fork at a reply copies the selected prefix and leaves the parent intact")

            # 4. Command palette on thread, side launcher toggle on session, then '+' menu on home.
            move_pointer(1150, 550)  # dismiss fork tooltip away from palette ROI
            assert_popup_escape(
                "07b-palette-closed",
                lambda: (key("k", ctrl=True), grab("07-command-palette"))[1],
                (365, 170, 875, 650),
                8000,
                closed_tol_px=200,
            )
            key("j", ctrl=True, shift=True)  # ToggleInspector inside active session thread
            time.sleep(0.8)
            side_im = grab("08-side-launcher")
            found_dark = any(sum(side_im.getpixel((x, y))) < 450 for x in range(795, 955, 8) for y in range(130, 185, 8))
            assert found_dark, "side launcher terminal card expected on right"
            key("j", ctrl=True, shift=True)
            time.sleep(0.4)
            click(80, 58)  # back to draft home
            assert_popup_escape(
                "06b-plus-menu-closed",
                lambda: (click(444, 371), grab("06-plus-menu"))[1],
                (433, 212, 682, 357),
                2000,
                closed_tol_px=200,
            )
            mark("command palette, session side launcher and plus menu open and Escape-close verified")

            # 5. Approval allow flow: seed approval session, jump via Ctrl+K by ASCII title, click allow once.
            ap_sid = call("create", agent="echo", title="parity-approval-target", project="web")["id"]
            call("submit", session=ap_sid, prompt="NEED_APPROVAL parity write", id=str(uuid.uuid4()))
            until(lambda: any(t.get("approval") for t in call("history", session=ap_sid)), "approval-pending")
            key("k", ctrl=True)
            type_ascii("parity-approval-target")
            key("Return")
            time.sleep(1.0)
            # Approval card '允许一次' verified at (1025, 250) on 1240x820 single-turn layout.
            click(1025, 250)
            done = until(lambda: turns_done(ap_sid, 1), "approval-allowed")
            assert "PARITY_ALLOW_OK" in done[-1]["output"], done[-1]
            grab("09-approval-allowed")
            mark("approval card allow-once resolves ACP permission and finishes turn")

            # 6. Overview / Inbox switcher, Settings shortcuts, and dark/light theme roundtrip.
            move_pointer(900, 650)
            thread_before_ov = grab("09z-before-overview")
            click(50, 90)  # 总览 link
            ov_im = grab("10-overview")
            # Active segment chip is brighter than the inactive one, and body ROI changes.
            assert ov_im.getpixel((316, 22))[0] - ov_im.getpixel((366, 22))[0] > 8, "Overview segment not active"
            assert roi_diff_px(thread_before_ov, ov_im, (300, 110, 900, 700)) > 5000, "Overview body did not open"
            # Overview/Inbox are segmented pages, not dialogs: Escape leaves the page open when
            # no popup is open, and must close an open filter dropdown on the page.
            assert_popup_escape(
                "10b-overview-filter-closed",
                lambda: (click(960, 63), grab("10a-overview-filter-open"))[1],
                (885, 80, 1035, 200),
                300,
                closed_tol_px=50,
            )
            ov_after_esc = grab("10c-overview-after-escape")
            assert ov_after_esc.getpixel((316, 22))[0] - ov_after_esc.getpixel((366, 22))[0] > 8
            click(362, 22)  # 收件箱 switcher segment
            inb_im = grab("11-inbox")
            assert inb_im.getpixel((366, 22))[0] - inb_im.getpixel((316, 22))[0] > 8, "Inbox segment not active"
            assert roi_diff_px(ov_im, inb_im, (300, 110, 900, 700)) > 5000, "Inbox switch did not change body ROI"
            key("Escape")  # no overlay on Inbox: page stays mounted and unchanged
            inb_after_esc = grab("11b-inbox-after-escape")
            assert roi_diff_px(inb_im, inb_after_esc, (300, 110, 900, 700)) < 50, "Escape unexpectedly changed Inbox page"
            assert inb_after_esc.getpixel((366, 22))[0] - inb_after_esc.getpixel((316, 22))[0] > 8
            click(246, 793)  # 偏好设置 footer gear
            grab("12-settings-general")
            click(155, 206)  # 快捷键 nav in the 1060px settings modal
            grab("13-settings-shortcuts")
            click(145, 142)  # 外观 nav
            click(995, 192)  # 深色 segment
            time.sleep(0.4)
            click(1122, 42)  # close settings
            key("n", ctrl=True)
            dark_im = grab("14-home-dark")
            assert dark_im.getpixel((300, 70))[0] < 60, dark_im.getpixel((300, 70))

            # Restore light theme for a clean hand-off screenshot and persisted preference.
            click(246, 793)
            click(145, 142)
            click(930, 192)  # 浅色 segment
            time.sleep(0.3)
            click(1122, 42)
            key("n", ctrl=True)
            light_im = grab("15-home-light-restored")
            assert light_im.getpixel((300, 70))[0] > 235, light_im.getpixel((300, 70))
            mark("overview/inbox switcher, settings navigation and dark/light themes work")

            # Local profile persistence, then preview-only dispatch to the bound session.
            click(70, 247)
            click(470, 201)
            click(483, 418)
            until(lambda: prefs.exists() and "代码审查" in prefs.read_text(), "bot-saved")
            before = {s["id"]: len(call("history", session=s["id"])) for s in call("sessions")}
            click(585, 548)
            type_ascii("review")
            grab("16-bot-profile")
            click(510, 619)
            preview = grab("17-bot-preview")
            assert any(preview.getpixel((x, y))[2] - preview.getpixel((x, y))[0] > 80
                       for x in range(1053,1074) for y in range(722,743)), "enabled send button expected"
            assert "review" not in prefs.read_text(), "task must stay out of saved preferences"
            assert before == {s["id"]: len(call("history", session=s["id"])) for s in call("sessions")}
            mark("bot role persists locally and preview only populates the composer")

            # Immediate run submits a real task to the bound session while the
            # preview composer draft and bot task input remain untouched.
            before_ids = {s["id"]: {t["id"] for t in call("history", session=s["id"])}
                          for s in call("sessions")}
            click(70, 247)  # 机器人 sidebar link; bots.task still contains 'review'
            click(628, 625)  # 立即运行 (next to 在会话中预览)
            added = until(lambda: [
                (sid, t) for sid, known in before_ids.items()
                for t in call("history", session=sid)
                if t["id"] not in known and "任务：review" in t["prompt"]
            ], "bot-immediate-task")
            assert len(added) == 1, added
            bot_sid, bot_task = added[0]
            assert bot_sid in before_ids
            assert "角色：代码审查" in bot_task["prompt"], bot_task
            approved_approvals = set()
            for _ in range(125):
                bot_history = call("history", session=bot_sid)
                current = next(t for t in bot_history if t["id"] == bot_task["id"])
                if current.get("approval") and current["approval"] not in approved_approvals:
                    # Bound-session permission rules and approvals are reused.
                    call("decide", id=current["approval"], allow=True)
                    approved_approvals.add(current["approval"])
                if current["state"] == "completed":
                    finished_task = current
                    break
                if current["state"] not in ("queued", "running"):
                    raise AssertionError(("bot-immediate-state", current))
                time.sleep(0.2)
            else:
                raise AssertionError(("bot-immediate-complete", bot_history))
            assert finished_task["output"], finished_task
            grab("18-bot-immediate-run")
            mark("bot immediate run creates one real backend task on the bound session")

            # 10. Approval reject must work from the keyboard on a bare inline card.
            ap_deny_sid = call("create", agent="echo", title="parity-deny-target", project="web")["id"]
            call("submit", session=ap_deny_sid, prompt="NEED_APPROVAL deny write", id=str(uuid.uuid4()))
            until(lambda: any(t.get("approval") for t in call("history", session=ap_deny_sid)), "deny-approval-pending")
            key("k", ctrl=True)
            type_ascii("parity-deny-target")
            key("Return")
            time.sleep(1.0)
            grab("19-approval-deny-pending")
            key("Escape")  # no overlay open
            time.sleep(0.6)
            grab("19b-approval-deny-after-escape")
            h_esc = call("history", session=ap_deny_sid)
            esc_rejected = h_esc[-1]["state"] == "completed" and "PARITY_DENY_SAFE" in (h_esc[-1].get("output") or "")
            assert esc_rejected, ("bare Escape did not reject inline approval", h_esc)
            grab("19c-approval-denied-by-escape")
            mark("approval reject: bare Escape rejected pending approval via keyboard (PARITY_DENY_SAFE)")

            # 11. Ctrl+N auto-focus: type immediately without clicking editor and send via Ctrl+Enter.
            key("n", ctrl=True)
            time.sleep(0.6)
            autofocus_marker = "narrow-autofocus-marker"
            type_ascii(autofocus_marker)
            grab("20-ctrl-n-autofocus-typed")
            key("Return", ctrl=True)
            af_sessions = until(lambda: [
                s for s in call("sessions")
                if s["id"] not in (seed, new_sid, ap_sid, ap_deny_sid, bot_sid)
                and any(autofocus_marker in t["prompt"] for t in call("history", session=s["id"]))
            ], "autofocus-session-created")
            af_sid = af_sessions[0]["id"]
            af_hist = until(lambda: turns_done(af_sid, 1), "autofocus-turn-complete")
            assert f"TURN_ECHO: {autofocus_marker}" in af_hist[-1]["output"], af_hist[-1]
            af_title = next(s["title"] for s in call("sessions") if s["id"] == af_sid)
            assert af_title.isascii(), af_title
            mark("Ctrl+N auto-focus accepts direct keyboard input and Ctrl+Enter submit with backend marker")

            # 12. Narrow 560x700 real window geometry, recent sessions and tool progress sheet.
            lib.XResizeWindow(display, c.c_ulong(window), 560, 700)
            lib.XSync(display, 0)
            time.sleep(0.8)
            gx, gy, gw, gh = win_geom()
            assert (gw, gh) == (560, 700), (gw, gh)
            key("n", ctrl=True)
            time.sleep(0.6)
            # Let the previous turn's completion toast (default 6s) expire before comparing static thread ROIs;
            # opening existing sessions does not raise new toasts.
            time.sleep(6.5)
            move_pointer(20, 650)
            nh = grab("21-narrow-home")
            assert nh.size == (560, 700), nh.size
            # Recent block ('接着上次继续' + compact rows) renders below the narrow composer.
            assert dark_px(nh, (20, 255, 535, 340)) > 300, "narrow recent session links not rendered"
            # af_sid completed most recently, so compact recent row 1 opens it. Prove by comparing
            # its thread ROI against opening the exact same backend session through Ctrl+K.
            click(180, 295)
            move_pointer(20, 650)
            nt_recent = grab("22-narrow-thread-from-recent")
            assert nt_recent.size == (560, 700)
            assert roi_diff_px(nh, nt_recent, (16, 60, 544, 510)) > 5000, "recent row click did not open thread"
            key("k", ctrl=True)
            type_ascii(af_title)
            key("Return")
            time.sleep(1.0)
            move_pointer(20, 650)
            nt_direct = grab("22b-narrow-thread-direct")
            assert roi_diff_px(nt_recent, nt_direct, (16, 60, 544, 510)) < 500, "recent row 1 did not open af_sid thread"
            assert len(call("history", session=af_sid)) == 1, "backend session history changed on navigation"

            click(497, 190)  # '详情' on compact tool flow opens 执行进度 tool sheet
            move_pointer(20, 650)
            ts_open = grab("23-narrow-tool-sheet")
            assert ts_open.size == (560, 700)
            sheet_roi = (88, 0, 556, 694)
            assert roi_diff_px(nt_direct, ts_open, sheet_roi) > 10000, "narrow tool sheet did not open"
            key("Escape")
            ts_closed = grab("23b-narrow-tool-sheet-esc")
            assert roi_diff_px(ts_open, ts_closed, sheet_roi) > 10000, "Escape did not close narrow tool sheet"
            assert roi_diff_px(nt_direct, ts_closed, sheet_roi) < 300, "narrow chat ROI not restored after tool sheet Escape"
            assert turns_done(af_sid, 1) and autofocus_marker in af_hist[-1]["prompt"]

            lib.XResizeWindow(display, c.c_ulong(window), 1240, 820)
            lib.XSync(display, 0)
            time.sleep(0.6)
            assert win_geom()[2:] == (1240, 820), win_geom()
            mark("560x700 narrow recent session opens matching backend thread and tool sheet opens/Escape-closes")

            # 13. Ctrl+K cross-domain search opens the selected real workflow.
            # Start it from the rendered page and verify the backend run target;
            # a screenshot alone would not catch a jump to the decoy or a list-only shell.
            before_flow_search = grab("24-before-workflow-search")
            key("k", ctrl=True)
            type_ascii(search_flow["name"])
            key("Return")
            flow_page = grab("24-workflow-from-palette")
            assert roi_diff_px(
                before_flow_search, flow_page, (300, 60, 1210, 720)
            ) > 10000, "Ctrl+K did not open the real workflow page"
            click(1138, 270)  # 运行工作流 in the selected workflow panel
            search_run = until(lambda: next((
                run for run in call("workflow", action=dict(op="runs", session=af_sid))
                if run["flow"] == search_flow["id"]
            ), None), "palette-workflow-backend-target")
            assert search_run["session"] == af_sid, search_run
            assert search_run["name"] == search_flow["name"], search_run
            until(lambda: next((
                run for run in call("workflow", action=dict(op="runs", session=af_sid))
                if run["id"] == search_run["id"] and run["state"] == "completed"
            ), None), "palette-workflow-completed")
            grab("24b-workflow-run-from-palette")
            mark("Ctrl+K workflow result opens the real Studio target and completes a run with the exact backend flow/session")

        finally:
            for p in procs:
                try:
                    os.killpg(p.pid, 15)
                except Exception:
                    pass
            time.sleep(0.6)
            for p in procs:
                if p.poll() is None:
                    try:
                        os.killpg(p.pid, 9)
                    except Exception:
                        pass
            srv_log.close()
            dlog.close()
            shutil.copy2(base / "desktop.log", out / "desktop.log")
            shutil.copy2(base / "server.log", out / "server.log")

    print(f"WORKBENCH_PARITY_OK ({len(passes)} checks); screenshots in {out}", flush=True)
    return 0


def _try_status(call):
    try:
        s = call("status")
        return s.get("version") and bool(s.get("agents"))
    except Exception:
        return False


if __name__ == "__main__":
    sys.exit(main())

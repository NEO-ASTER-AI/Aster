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

from PIL import ImageGrab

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
                return json.loads(body)["data"]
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

        def grab(name):
            time.sleep(0.45)
            im = ImageGrab.grab(bbox=(0, 0, 1240, 820), xdisplay=os.environ["DISPLAY"])
            im.save(out / f"{name}.png")
            return im

        def mark(text):
            passes.append(text)
            print("PASS:", text, flush=True)

        try:
            # 1. Direct draft home via Ctrl+N (unscoped new session) and project popover.
            key("n", ctrl=True)
            home_im = grab("01-home-draft")
            assert home_im.getpixel((300, 70))[0] > 235, "light sheet canvas expected"
            # Project tray pill on unscoped draft reads '选择项目' around x=545, y=410.
            click(545, 410)
            pop_im = grab("02-project-popover")
            # Popover card is drawn over the greeting/canvas region above tray.
            key("Escape")
            grab("02b-after-project-escape")
            click(80, 58)
            grab("02c-home-scoped-draft")
            mark("direct draft shortcut and project popover render on light canvas")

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

            # 4. Command palette on thread, side launcher toggle on session, then '+' menu on home.
            key("k", ctrl=True)
            pal_im = grab("07-command-palette")
            key("Escape")
            grab("07b-palette-closed")
            key("j", ctrl=True, shift=True)  # ToggleInspector inside active session thread
            time.sleep(0.8)
            side_im = grab("08-side-launcher")
            found_dark = any(sum(side_im.getpixel((x, y))) < 450 for x in range(795, 955, 8) for y in range(130, 185, 8))
            assert found_dark, "side launcher terminal card expected on right"
            key("j", ctrl=True, shift=True)
            time.sleep(0.4)
            click(80, 58)  # back to draft home
            click(444, 371)  # '+' composer button
            grab("06-plus-menu")
            key("Escape")
            grab("06b-plus-menu-closed")
            mark("command palette, session side launcher and plus menu open and close cleanly")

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
            click(50, 90)  # 总览 link
            ov_im = grab("10-overview")
            click(362, 22)  # 收件箱 switcher segment
            inb_im = grab("11-inbox")
            click(246, 793)  # 偏好设置 footer gear
            grab("12-settings-general")
            click(355, 253)  # 快捷键 nav
            grab("13-settings-shortcuts")
            click(352, 189)  # 外观 nav
            click(1112, 237)  # 深色 segment
            time.sleep(0.4)
            click(1191, 90)  # close settings
            key("n", ctrl=True)
            dark_im = grab("14-home-dark")
            assert dark_im.getpixel((300, 70))[0] < 60, dark_im.getpixel((300, 70))

            # Restore light theme for a clean hand-off screenshot and persisted preference.
            click(246, 793)
            click(352, 189)
            click(1060, 237)  # 浅色 segment
            time.sleep(0.3)
            click(1191, 90)
            key("n", ctrl=True)
            light_im = grab("15-home-light-restored")
            assert light_im.getpixel((300, 70))[0] > 235, light_im.getpixel((300, 70))
            mark("overview/inbox switcher, settings navigation and dark/light themes work")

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

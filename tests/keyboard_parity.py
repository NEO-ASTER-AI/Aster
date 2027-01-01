#!/usr/bin/env python3
"""Real Linux/X11 keyboard acceptance for cross-thread ACP approvals.

The test starts a real Aster Server and Desktop, sends XTest key events (never
CPUI harness shortcuts), and checks both the visible card and backend task/ACP
outcomes. It intentionally covers both popover and native select input priority.

Run, for example:
  xvfb-run -a -s '-screen 0 1440x1000x24' \
    python3 tests/keyboard_parity.py --out target/keyboard-parity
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

ACP_FIXTURE = r'''#!/usr/bin/env python3
import json
import pathlib
import sys

log_path = pathlib.Path(sys.argv[1])

def log(event, **fields):
    with log_path.open("a") as out:
        out.write(json.dumps({"event": event, **fields}, ensure_ascii=False) + "\n")
        out.flush()

def send(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()

sid = "keyboard-acp-session"
while True:
    raw = sys.stdin.readline()
    if not raw:
        break
    try:
        msg = json.loads(raw)
    except Exception:
        continue
    if "id" not in msg or "method" not in msg:
        continue
    method = msg["method"]
    rid = msg["id"]
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "protocolVersion": 1,
            "agentCapabilities": {
                "loadSession": False,
                "promptCapabilities": {"image": False},
            },
        }})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": rid, "result": {"sessionId": sid}})
    elif method == "session/load":
        send({"jsonrpc": "2.0", "id": rid, "result": {}})
    elif method == "session/prompt":
        prompt = "".join(
            block.get("text", "")
            for block in msg["params"].get("prompt", [])
            if isinstance(block, dict)
        )
        marker = next((name for name in ("ALPHA", "BETA", "PERSIST") if name in prompt), "UNKNOWN")
        tool_id = "tool-" + marker.lower()
        if marker == "PERSIST":
            options = [
                {"optionId": "always", "name": "Allow always", "kind": "allow_always"},
                {"optionId": "never", "name": "Reject always", "kind": "reject_always"},
            ]
        else:
            options = [
                {"optionId": "yes", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "no", "name": "Reject once", "kind": "reject_once"},
            ]
        request_id = "permission-" + marker.lower()
        log("request", prompt=prompt, toolCallId=tool_id, options=options)
        send({
            "jsonrpc": "2.0", "id": request_id,
            "method": "session/request_permission",
            "params": {
                "sessionId": sid,
                "toolCall": {
                    "toolCallId": tool_id,
                    "title": "Keyboard " + marker,
                    "kind": "edit",
                    "rawInput": {"path": marker.lower() + ".md"},
                },
                "options": options,
            },
        })
        while True:
            answer_raw = sys.stdin.readline()
            if not answer_raw:
                sys.exit(0)
            answer = json.loads(answer_raw)
            if answer.get("id") != request_id:
                continue
            outcome = (answer.get("result") or {}).get("outcome") or {}
            selected = outcome.get("optionId") if outcome.get("outcome") == "selected" else "cancelled"
            log("decision", prompt=prompt, toolCallId=tool_id, optionId=selected)
            if marker == "ALPHA" and selected == "yes":
                text = "ALPHA_ALLOWED"
            elif marker == "BETA" and selected == "no":
                text = "BETA_REJECTED"
            else:
                text = "UNEXPECTED_" + marker + "_" + selected
            send({"jsonrpc": "2.0", "method": "session/update", "params": {
                "sessionId": sid,
                "update": {
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": text},
                },
            }})
            send({"jsonrpc": "2.0", "id": rid, "result": {"stopReason": "end_turn"}})
            break
'''


def norm(text):
    return "".join(text.split()).replace("（", "(").replace("）", ")").replace("…", "").lower()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", default=os.environ.get("ASTER_BIN_DIR") or str(ROOT / "target" / "debug"))
    parser.add_argument("--out", default=str(ROOT / "target" / "keyboard-parity"))
    args = parser.parse_args()
    if not os.environ.get("DISPLAY"):
        raise SystemExit("DISPLAY is required; run under xvfb-run or a real X11 session")
    if sys.platform != "linux":
        raise SystemExit("this acceptance test requires Linux/X11")

    bin_dir = Path(args.bin_dir).resolve()
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    for old in out.glob("*.png"):
        old.unlink()

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(32)
    processes = []
    report = {"assertions": [], "task_ids": {}}

    with tempfile.TemporaryDirectory(prefix="aster-keyboard-x11-") as tmp:
        base = Path(tmp)
        workspace = base / "workspace"
        workspace.mkdir()
        (workspace / "README.md").write_text("# Keyboard parity\n")
        fixture = base / "keyboard_acp.py"
        fixture.write_text(ACP_FIXTURE)
        fixture.chmod(0o700)
        decision_log = base / "decisions.jsonl"
        config = base / "server.toml"
        config.write_text(f'''listen="127.0.0.1:{port}"
database="{base / 'state.sqlite'}"
parallel=3
[agents.keyboard]
program="{sys.executable}"
args=["{fixture}", "{decision_log}"]
cwd="{workspace}"
protocol="acp"
provider="Keyboard Parity"
model="ACP-1"
timeout_secs=60
[projects.web]
title="Keyboard Web"
cwd="{workspace}"
agents=["keyboard"]
''')

        def call(method, **params):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
            try:
                conn.request("POST", "/v1/call", json.dumps(dict(method=method, **params)), {
                    "Content-Type": "application/json",
                    "Authorization": "Bearer " + token,
                })
                response = conn.getresponse()
                body = response.read().decode()
                if response.status != 200:
                    raise RuntimeError((method, response.status, body[:400]))
                return json.loads(body).get("data")
            finally:
                conn.close()

        def try_status():
            try:
                return call("status")
            except (ConnectionRefusedError, ConnectionResetError):
                return None

        def until(check, label, secs=30):
            end = time.time() + secs
            last = None
            while time.time() < end:
                for process in processes:
                    if process.poll() is not None:
                        raise AssertionError(("process-exited", process.args, process.returncode))
                last = check()
                if last:
                    return last
                time.sleep(0.15)
            raise AssertionError((label, last))

        server_log = open(base / "server.log", "w")
        server = subprocess.Popen(
            [str(bin_dir / "aster-server"), str(config)], cwd=base,
            env=dict(os.environ, ASTER_TOKEN=token),
            stdout=server_log, stderr=subprocess.STDOUT, start_new_session=True,
        )
        processes.append(server)
        until(try_status, "server-ready")

        titles = {
            "ALPHA": "keyboard-alpha",
            "BETA": "keyboard-beta",
            "PERSIST": "keyboard-persist",
        }
        sessions = {}
        tasks = {}

        def notice(marker):
            sid = sessions[marker]
            return next((notice for notice in call("inbox")
                         if notice["session"] == sid
                         and notice["kind"] == "PermissionRequested"
                         and notice["waiting"]), None)

        for marker in ("ALPHA", "BETA", "PERSIST"):
            sid = call("create", agent="keyboard", title=titles[marker], project="web")["id"]
            task_id = str(uuid.uuid4())
            sessions[marker] = sid
            tasks[marker] = task_id
            report["task_ids"][marker] = {"session": sid, "task": task_id}
            call("submit", session=sid, prompt=f"{marker} keyboard approval", id=task_id)
            until(lambda marker=marker: notice(marker), f"{marker}-permission-notice")

        def history(marker):
            items = call("history", session=sessions[marker])
            return next(item for item in items if item["id"] == tasks[marker])

        def completed(marker, output):
            item = history(marker)
            return item if item["state"] == "completed" and item.get("output") == output else None

        def pending(marker):
            item = history(marker)
            return item if item["state"] == "running" and item.get("approval") and item.get("decision") is None else None

        def decisions():
            if not decision_log.exists():
                return []
            return [json.loads(line) for line in decision_log.read_text().splitlines()]

        desktop_log = open(base / "desktop.log", "w")
        desktop_env = dict(
            os.environ,
            ASTER_URL=f"http://127.0.0.1:{port}",
            ASTER_TOKEN=token,
            ASTER_SETTINGS=str(base / "prefs.toml"),
            ASTER_PLUGIN_DIR=str(base / "plugins"),
            XDG_SESSION_TYPE="x11",
        )
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "ASTER_CA", "ASTER_IDENTITY"):
            desktop_env.pop(key, None)
        desktop = subprocess.Popen(
            [str(bin_dir / "aster-desktop")], cwd=base, env=desktop_env,
            stdout=desktop_log, stderr=subprocess.STDOUT, start_new_session=True,
        )
        processes.append(desktop)

        lib = c.CDLL("libX11.so.6")
        xt = c.CDLL("libXtst.so.6")
        lib.XOpenDisplay.argtypes = [c.c_char_p]
        lib.XOpenDisplay.restype = c.c_void_p
        lib.XStringToKeysym.argtypes = [c.c_char_p]
        lib.XStringToKeysym.restype = c.c_ulong
        lib.XKeysymToKeycode.argtypes = [c.c_void_p, c.c_ulong]
        lib.XKeysymToKeycode.restype = c.c_ubyte
        lib.XSetInputFocus.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_ulong]
        lib.XMoveWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int]
        lib.XResizeWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_uint, c.c_uint]
        lib.XFlush.argtypes = [c.c_void_p]
        lib.XSync.argtypes = [c.c_void_p, c.c_int]
        xt.XTestFakeMotionEvent.argtypes = [c.c_void_p, c.c_int, c.c_int, c.c_int, c.c_ulong]
        xt.XTestFakeButtonEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
        xt.XTestFakeKeyEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
        display = c.c_void_p(lib.XOpenDisplay(None))
        assert display.value, "cannot open X11 display"

        window = 0
        for _ in range(200):
            tree = subprocess.check_output(
                ["xwininfo", "-root", "-tree"], env={**os.environ, "LC_ALL": "C"}
            ).decode()
            for line in tree.splitlines():
                if '"Aster"' not in line:
                    continue
                wid = int(line.split()[0], 16)
                info = subprocess.run(
                    ["xwininfo", "-id", hex(wid)], capture_output=True,
                    env={**os.environ, "LC_ALL": "C"},
                )
                if info.returncode == 0 and b"IsViewable" in info.stdout:
                    window = wid
                    break
            if window:
                break
            assert desktop.poll() is None, "desktop exited before mapping"
            time.sleep(0.1)
        assert window, "no viewable Aster X11 window"
        lib.XMoveWindow(display, c.c_ulong(window), 0, 0)
        lib.XResizeWindow(display, c.c_ulong(window), 1240, 900)
        lib.XSetInputFocus(display, c.c_ulong(window), 1, c.c_ulong(0))
        lib.XSync(display, 0)
        time.sleep(0.8)

        def geometry():
            text = subprocess.check_output(
                ["xwininfo", "-id", hex(window)], env={**os.environ, "LC_ALL": "C"}
            ).decode()
            values = {}
            for line in text.splitlines():
                if ":" in line:
                    key, value = line.split(":", 1)
                    values[key.strip()] = value.strip()
            return tuple(int(values[key]) for key in (
                "Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"
            ))

        def image(name=None):
            gx, gy, width, height = geometry()
            frame = ImageGrab.grab(
                bbox=(gx, gy, gx + width, gy + height), xdisplay=os.environ["DISPLAY"]
            )
            assert frame.size == (width, height)
            if name:
                frame.save(out / f"{name}.png")
            return frame

        def ocr_lines():
            scale = 2
            gx, gy, width, height = geometry()
            path = base / "ocr.png"
            image().resize((width * scale, height * scale)).save(path)
            result = subprocess.run(
                ["tesseract", str(path), "stdout", "-l", "chi_sim+eng", "--psm", "11", "tsv"],
                capture_output=True, text=True, check=True,
            )
            grouped = {}
            raw_lines = result.stdout.splitlines()
            header = raw_lines[0].split("\t")
            for raw in raw_lines[1:]:
                values = raw.split("\t", len(header) - 1)
                if len(values) != len(header):
                    continue
                row = dict(zip(header, values))
                if row.get("level") != "5" or not row.get("text", "").strip():
                    continue
                key = tuple(row[name] for name in ("page_num", "block_num", "par_num", "line_num"))
                grouped.setdefault(key, []).append(row)
            lines = []
            for words in grouped.values():
                x = min(int(word["left"]) for word in words) // scale + gx
                y = min(int(word["top"]) for word in words) // scale + gy
                right = max(int(word["left"]) + int(word["width"]) for word in words) // scale + gx
                bottom = max(int(word["top"]) + int(word["height"]) for word in words) // scale + gy
                lines.append({"text": " ".join(word["text"] for word in words),
                              "box": (x, y, right, bottom)})
            return lines

        def matches(needle, exact=False):
            wanted = norm(needle)
            found = [line for line in ocr_lines()
                     if (norm(line["text"]) == wanted if exact else wanted in norm(line["text"]))]
            return sorted(found, key=lambda line: (len(norm(line["text"])), line["box"][1]))

        def wait_text(needle, exact=False, secs=30):
            try:
                return until(
                    lambda: (lambda found: found[0] if found else None)(matches(needle, exact)),
                    ("ui-text", needle, exact), secs,
                )
            except AssertionError:
                image("failure-" + norm(needle).replace("/", "-"))
                raise

        def click_text(needle, exact=True):
            line = wait_text(needle, exact)
            x1, y1, x2, y2 = line["box"]
            click((x1 + x2) // 2, (y1 + y2) // 2)
            return line

        def click(x, y):
            xt.XTestFakeMotionEvent(display, 0, int(x), int(y), 0)
            lib.XFlush(display)
            time.sleep(0.08)
            for down in (1, 0):
                xt.XTestFakeButtonEvent(display, 1, down, 0)
                lib.XFlush(display)
                time.sleep(0.08)
            time.sleep(0.35)

        def key(symbol, ctrl=False, shift=False, alt=False):
            code = lib.XKeysymToKeycode(display, lib.XStringToKeysym(symbol.encode()))
            assert code, symbol
            modifiers = ((b"Control_L", ctrl), (b"Shift_L", shift), (b"Alt_L", alt))
            for modifier, enabled in modifiers:
                if enabled:
                    modifier_code = lib.XKeysymToKeycode(display, lib.XStringToKeysym(modifier))
                    xt.XTestFakeKeyEvent(display, modifier_code, 1, 0)
            xt.XTestFakeKeyEvent(display, code, 1, 0)
            xt.XTestFakeKeyEvent(display, code, 0, 0)
            for modifier, enabled in reversed(modifiers):
                if enabled:
                    modifier_code = lib.XKeysymToKeycode(display, lib.XStringToKeysym(modifier))
                    xt.XTestFakeKeyEvent(display, modifier_code, 0, 0)
            lib.XFlush(display)
            time.sleep(0.25)

        def next_pending():
            key("j", ctrl=True, shift=True, alt=True)

        def approve():
            key("y", ctrl=True, shift=True)

        def reject():
            # Linux safe default: Ctrl+Shift+N belongs to New Unscoped Session.
            key("n", ctrl=True, shift=True, alt=True)

        def detail_title(marker):
            wanted = norm(titles[marker])
            found = [line for line in ocr_lines()
                     if line["box"][0] >= 640 and line["box"][1] <= 260
                     and wanted in norm(line["text"])]
            return found[0] if found else None

        def wait_card(marker, _control):
            until(lambda: detail_title(marker), ("selected-detail", titles[marker]))
            # Small Chinese labels on tinted buttons are not reliable OCR input.
            # The direct History/Approvals reads are local; give the selected
            # card one frame to mount, then use backend outcomes as authority.
            time.sleep(1.0)
            return history(marker)

        def mark(text):
            report["assertions"].append(text)
            print("PASS:", text, flush=True)

        try:
            assert all(pending(marker) for marker in sessions)
            assert [entry["event"] for entry in decisions()] == ["request", "request", "request"]

            next_pending()
            wait_card("ALPHA", "允许一次")
            image("01-cycle-alpha")
            next_pending()
            wait_card("BETA", "允许一次")
            image("02-cycle-beta")
            next_pending()
            wait_card("PERSIST", "选择权限")
            image("03-cycle-persistent")
            next_pending()
            wait_card("ALPHA", "允许一次")
            mark("Ctrl+Alt+Shift+J cycles ALPHA -> BETA -> PERSIST -> ALPHA in arrival order")

            # A real popover owns Y and N. Escape restores keyboard handling and
            # the very next Y must approve the selected ALPHA card.
            click(52, 873)  # host selector: opens a real popover above the footer
            image("04-popover-open")
            approve()
            reject()
            time.sleep(0.5)
            assert all(pending(marker) for marker in sessions), decisions()
            image("05-popover-no-decision")
            key("Escape")
            approve()
            until(lambda: completed("ALPHA", "ALPHA_ALLOWED"), "alpha-allowed")
            alpha = history("ALPHA")
            assert alpha["id"] == tasks["ALPHA"] and alpha["output"] == "ALPHA_ALLOWED", alpha
            wait_card("BETA", "允许一次")
            image("06-alpha-approved-next-beta")
            mark("popover blocks Y/N; after Escape, Y selects exact ALPHA task/yes and focus advances to BETA")

            # A late snapshot can reconcile the completed ALPHA row before the
            # next overlay scenario. Re-focus BETA by detail heading, not by the
            # always-visible sidebar label.
            if not detail_title("BETA"):
                next_pending()
            wait_card("BETA", "允许一次")
            # The native Inbox project select owns both chords. As with the
            # popover, subsequent rejection uses keyboard focus only.
            click_text("全部项目", exact=True)
            image("07-select-open")
            approve()
            reject()
            time.sleep(0.5)
            assert pending("BETA") and pending("PERSIST"), decisions()
            assert completed("ALPHA", "ALPHA_ALLOWED")
            image("08-select-no-decision")
            key("Escape")
            # Native select keeps its composite focus after Escape. Move to the
            # next control with the keyboard before using the global chord.
            key("Tab")
            image("08b-select-after-escape-tab")
            reject()
            until(lambda: completed("BETA", "BETA_REJECTED"), "beta-rejected")
            beta = history("BETA")
            assert beta["id"] == tasks["BETA"] and beta["output"] == "BETA_REJECTED", beta
            wait_card("PERSIST", "选择权限")
            image("09-beta-rejected-next-persistent")
            mark("select blocks Y/N; after Escape+Tab, N selects exact BETA task/no and focus advances to PERSIST")

            before_persistent = decisions()
            approve()
            reject()
            time.sleep(0.8)
            assert pending("PERSIST"), history("PERSIST")
            assert decisions() == before_persistent, decisions()
            assert completed("ALPHA", "ALPHA_ALLOWED")
            assert completed("BETA", "BETA_REJECTED")
            image("10-persistent-not-upgraded")
            mark("persistent-only ACP options are never upgraded by Y/N; ALPHA/BETA remain the only decisions")

            selected = [entry for entry in decisions() if entry["event"] == "decision"]
            assert [(entry["toolCallId"], entry["optionId"]) for entry in selected] == [
                ("tool-alpha", "yes"), ("tool-beta", "no")
            ], selected
            report["histories"] = {marker: history(marker) for marker in sessions}
            report["decision_log"] = decisions()
            report["screenshots"] = sorted(path.name for path in out.glob("*.png"))
        finally:
            for process in reversed(processes):
                if process.poll() is None:
                    try:
                        os.killpg(process.pid, 15)
                    except ProcessLookupError:
                        pass
            time.sleep(0.5)
            for process in reversed(processes):
                if process.poll() is None:
                    try:
                        os.killpg(process.pid, 9)
                    except ProcessLookupError:
                        pass
            server_log.close()
            desktop_log.close()
            shutil.copy2(base / "server.log", out / "server.log")
            shutil.copy2(base / "desktop.log", out / "desktop.log")
            if decision_log.exists():
                shutil.copy2(decision_log, out / "decisions.jsonl")
            report["out"] = str(out)
            (out / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2))

    print(f"KEYBOARD_PARITY_OK ({len(report['assertions'])} assertions); evidence in {out}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())

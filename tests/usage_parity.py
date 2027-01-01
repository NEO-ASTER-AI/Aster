#!/usr/bin/env python3
"""Real X11 verification for per-turn ACP usage and Composer context totals.

Run for example:
  xvfb-run -a -s '-screen 0 1450x940x24' python3 tests/usage_parity.py \
    --bin-dir target/debug --out target/usage-parity

The ACP peer is real subprocess JSON-RPC. All prices remain unknown: ACP's
result.usage adapter currently maps input/output/cachedReadTokens but no cost.
"""
import argparse
import ctypes as C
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

import gi
from PIL import ImageGrab

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib

ROOT = Path(__file__).resolve().parents[1]

ACP_FIXTURE = r'''#!/usr/bin/env python3
import json
import sys


def send(payload):
    sys.stdout.write(json.dumps(payload, ensure_ascii=False) + "\n")
    sys.stdout.flush()


sid = "usage-parity-acp"
for raw in sys.stdin:
    try:
        request = json.loads(raw)
    except Exception:
        continue
    if "id" not in request or "method" not in request:
        continue
    method = request["method"]
    rid = request["id"]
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
    elif method == "session/prompt":
        prompt = "".join(
            block.get("text", "")
            for block in request["params"].get("prompt", [])
            if isinstance(block, dict)
        )
        second = "usage-second-marker" in prompt
        marker = "SECOND_USAGE_REPLY" if second else "FIRST_USAGE_REPLY"
        usage = {
            "inputTokens": 32 if second else 20,
            "outputTokens": 10 if second else 6,
            "cachedReadTokens": 4 if second else 5,
        }
        send({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": sid,
            "update": {
                "sessionUpdate": "agent_message_chunk",
                "content": {"type": "text", "text": marker},
            },
        }})
        # No cost is invented by this ACP fixture. The UI must say 无价格, not $0.
        send({"jsonrpc": "2.0", "id": rid, "result": {
            "stopReason": "end_turn", "usage": usage,
        }})
'''


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--bin-dir",
        default=os.environ.get("ASTER_BIN_DIR") or str(ROOT / "target" / "debug"),
    )
    parser.add_argument("--out", default=str(ROOT / "target" / "usage-parity"))
    args = parser.parse_args()
    bin_dir = Path(args.bin_dir).resolve()
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    assert os.environ.get("DISPLAY"), "usage_parity.py requires a real X11 DISPLAY"
    assert (bin_dir / "aster-server").is_file()
    assert (bin_dir / "aster-desktop").is_file()

    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    token = secrets.token_hex(32)
    procs = []
    Atspi.init()
    lib = C.CDLL("libX11.so.6")
    xt = C.CDLL("libXtst.so.6")
    lib.XOpenDisplay.restype = C.c_void_p
    lib.XStringToKeysym.restype = C.c_ulong
    lib.XKeysymToKeycode.restype = C.c_ubyte
    display = C.c_void_p(lib.XOpenDisplay(None))
    assert display.value, "cannot open the real X11 display"
    lib.XMoveWindow.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_int]
    lib.XResizeWindow.argtypes = [C.c_void_p, C.c_ulong, C.c_uint, C.c_uint]

    with tempfile.TemporaryDirectory(prefix="aster-usage-parity-") as tmp:
        base = Path(tmp)
        work = base / "work"
        work.mkdir()
        peer = base / "usage_acp.py"
        peer.write_text(ACP_FIXTURE)
        peer.chmod(0o755)
        cfg = base / "server.toml"
        cfg.write_text(f'''listen="127.0.0.1:{port}"
database="{base / 'state.sqlite'}"
parallel=1

[agents.usage]
program="{sys.executable}"
args=["{peer}"]
cwd="{work}"
protocol="acp"
provider="ACP Fixture"
model="ACP-Usage-Model"
timeout_secs=60
resume=false

[access.usage]
read_files=true
write_files=true
''')

        def call(method, **fields):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
            try:
                conn.request(
                    "POST",
                    "/v1/call",
                    json.dumps(dict(method=method, **fields)),
                    {"Content-Type": "application/json", "Authorization": "Bearer " + token},
                )
                response = conn.getresponse()
                body = response.read().decode()
                if response.status != 200:
                    raise RuntimeError((method, response.status, body[:500]))
                return json.loads(body).get("data")
            finally:
                conn.close()

        def until(check, label, seconds=30):
            end = time.time() + seconds
            last = None
            while time.time() < end:
                last = check()
                if last:
                    return last
                time.sleep(0.15)
            raise AssertionError((label, last))

        def server_ready():
            try:
                status = call("status")
                return status.get("version") and "usage" in status.get("agents", [])
            except Exception:
                return False

        server_log = open(base / "server.log", "w")
        server_env = dict(os.environ, ASTER_TOKEN=token)
        server = subprocess.Popen(
            [str(bin_dir / "aster-server"), str(cfg)],
            cwd=base,
            env=server_env,
            stdout=server_log,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        procs.append(server)
        until(server_ready, "server-ready")

        sid = call("create", agent="usage", title="usage-parity")["id"]
        task_ids = []
        for marker in ("usage-first-marker", "usage-second-marker"):
            task_id = str(uuid.uuid4())
            task_ids.append(task_id)
            call("submit", session=sid, prompt=marker, id=task_id)
            until(
                lambda: next(
                    (
                        task
                        for task in call("history", session=sid)
                        if task["id"] == task_id and task["state"] == "completed"
                    ),
                    None,
                ),
                f"completed-{marker}",
            )

        def usage_events():
            events = call("events", session=sid, after=0, wait_ms=0)
            return [event for event in events if event["kind"] == "UsageUpdated"]

        until(lambda: len(usage_events()) == 2 and usage_events(), "two-usage-events")

        def backend_evidence():
            history = call("history", session=sid)
            assert [task["id"] for task in history] == task_ids, history
            events = usage_events()
            assert len(events) == 2, events
            by_task = {event["task"]: json.loads(event["text"]) for event in events}
            assert set(by_task) == set(task_ids), by_task
            expected = (
                (task_ids[0], 20, 6, 5, "FIRST_USAGE_REPLY"),
                (task_ids[1], 32, 10, 4, "SECOND_USAGE_REPLY"),
            )
            for task_id, input_tokens, output_tokens, cached, marker in expected:
                row = by_task[task_id]
                assert (row["input"], row["output"], row["cached"]) == (
                    input_tokens,
                    output_tokens,
                    cached,
                ), row
                assert row["cost_usd"] is None, row
                assert row["turns"] == 1 and row["model"] == "ACP-Usage-Model", row
                task = next(task for task in history if task["id"] == task_id)
                assert marker in task["output"], task
            rows = call("usage", session=sid, since=0)
            assert len(rows) == 1, rows
            aggregate = rows[0]
            assert (
                aggregate["turns"],
                aggregate["input"],
                aggregate["output"],
                aggregate["cached"],
            ) == (2, 52, 16, 9), aggregate
            assert aggregate["cost_usd"] is None, aggregate
            return {"history": history, "usage_events": events, "aggregate": aggregate}

        before = backend_evidence()
        (out / "backend-before.json").write_text(
            json.dumps(before, ensure_ascii=False, indent=2), encoding="utf-8"
        )

        desktop_log = None
        desktop_generation = 0
        denv = dict(
            os.environ,
            ASTER_URL=f"http://127.0.0.1:{port}",
            ASTER_TOKEN=token,
            ASTER_SETTINGS=str(base / "prefs.toml"),
            ASTER_PLUGIN_DIR=str(base / "plugins"),
            XDG_SESSION_TYPE="x11",
            ACCESSIBILITY_ENABLED="1",
        )
        for name in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "NO_AT_BRIDGE"):
            denv.pop(name, None)

        def start_desktop():
            nonlocal desktop_log, desktop_generation
            desktop_generation += 1
            desktop_log = open(base / f"desktop-{desktop_generation}.log", "w")
            process = subprocess.Popen(
                [str(bin_dir / "aster-desktop")],
                cwd=base,
                env=denv,
                stdout=desktop_log,
                stderr=subprocess.STDOUT,
                start_new_session=True,
            )
            procs.append(process)
            return process

        def stop_desktop(process):
            if process.poll() is None:
                os.killpg(process.pid, 15)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, 9)
                    process.wait(timeout=5)
            procs.remove(process)
            if desktop_log:
                desktop_log.flush()

        def window_for(process):
            environment = {**os.environ, "LC_ALL": "C"}
            for _ in range(200):
                tree = subprocess.check_output(
                    ["xwininfo", "-root", "-tree"], env=environment
                ).decode()
                for line in tree.splitlines():
                    if not any(name in line for name in ('"Aster"', '"Kettu"')):
                        continue
                    identifier = line.split()[0]
                    info = subprocess.run(
                        ["xwininfo", "-id", identifier],
                        capture_output=True,
                        env=environment,
                    )
                    if info.returncode == 0 and b"Map State: IsViewable" in info.stdout:
                        window = int(identifier, 16)
                        lib.XMoveWindow(display, C.c_ulong(window), 0, 0)
                        lib.XResizeWindow(display, C.c_ulong(window), 1450, 940)
                        lib.XSetInputFocus(display, C.c_ulong(window), 1, C.c_ulong(0))
                        lib.XSync(display, 0)
                        time.sleep(1.0)
                        return window
                assert process.poll() is None, "desktop exited before mapping its X11 window"
                time.sleep(0.1)
            raise AssertionError("no viewable Aster/Kettu X11 window")

        def click(x, y):
            xt.XTestFakeMotionEvent(display, 0, int(x), int(y), 0)
            lib.XFlush(display)
            time.sleep(0.08)
            for down in (1, 0):
                xt.XTestFakeButtonEvent(display, 1, down, 0)
                lib.XFlush(display)
                time.sleep(0.07)
            xt.XTestFakeMotionEvent(display, 0, 3, 3, 0)
            lib.XFlush(display)
            time.sleep(0.35)

        def escape():
            code = lib.XKeysymToKeycode(display, lib.XStringToKeysym(b"Escape"))
            for down in (1, 0):
                xt.XTestFakeKeyEvent(display, code, down, 0)
                lib.XFlush(display)
                time.sleep(0.06)
            time.sleep(0.35)

        def pump():
            while GLib.MainContext.default().iteration(False):
                pass

        def name(accessible):
            try:
                return accessible.get_name() or ""
            except Exception:
                return ""

        def descendants(accessible):
            result = []

            def visit(node, depth):
                if depth > 80 or len(result) >= 5000:
                    return
                result.append(node)
                try:
                    count = node.get_child_count()
                except Exception:
                    return
                for index in range(count):
                    try:
                        child = node.get_child_at_index(index)
                    except Exception:
                        continue
                    if child:
                        visit(child, depth + 1)

            visit(accessible, 0)
            return result

        def tree():
            pump()
            desktop = Atspi.get_desktop(0)
            result = []
            for index in range(desktop.get_child_count()):
                app = desktop.get_child_at_index(index)
                if app:
                    result.extend(descendants(app))
            return result

        def text_of(accessible):
            value = name(accessible)
            if value:
                return value
            try:
                text = accessible.get_text()
                if text:
                    return text.get_text(0, text.character_count) or ""
            except Exception:
                pass
            return ""

        def texts(nodes=None):
            return [value for value in (text_of(node) for node in (nodes or tree())) if value]

        def button(label, seconds=25):
            end = time.time() + seconds
            while time.time() < end:
                matches = [
                    node
                    for node in tree()
                    if name(node) == label and node.get_role() == Atspi.Role.PUSH_BUTTON
                ]
                if len(matches) == 1:
                    return matches[0]
                if len(matches) > 1:
                    raise AssertionError((f"duplicate accessible button {label}", len(matches)))
                time.sleep(0.15)
            (out / "a11y-missing-button.txt").write_text(
                "\n".join(texts()), encoding="utf-8"
            )
            raise AssertionError(f"accessible button not found: {label}")

        def activate(label):
            node = button(label)
            component = node.get_component()
            assert component, f"button has no X11 component: {label}"
            rect = component.get_extents(Atspi.CoordType.SCREEN)
            assert rect.width > 0 and rect.height > 0, (label, rect)
            click(rect.x + rect.width / 2, rect.y + rect.height / 2)

        def dialog(title, seconds=10):
            end = time.time() + seconds
            while time.time() < end:
                matches = [
                    node
                    for node in tree()
                    if name(node) == title and node.get_role() == Atspi.Role.DIALOG
                ]
                if len(matches) == 1:
                    return matches[0]
                time.sleep(0.15)
            raise AssertionError(f"dialog not found: {title}")

        def wait_text(value, seconds=15):
            return until(lambda: value in texts(), f"visible-text-{value}", seconds)

        def grab(label):
            time.sleep(0.35)
            image = ImageGrab.grab(bbox=(0, 0, 1450, 940), xdisplay=os.environ["DISPLAY"])
            assert image.getbbox() and len(image.getcolors(100000) or []) > 50
            image.save(out / f"{label}.png")
            (out / f"{label}.txt").write_text("\n".join(texts()), encoding="utf-8")

        def segment(lines, start, endings):
            start_index = lines.index(start)
            end_index = len(lines)
            for index in range(start_index + 1, len(lines)):
                if lines[index] in endings:
                    end_index = index
                    break
            return lines[start_index:end_index]

        def check_turn(label, total, input_tokens, output_tokens, cached, other_values, shot):
            activate(label)
            current = dialog("本轮用量")
            lines = texts(descendants(current))
            for expected in (
                str(total),
                str(input_tokens),
                str(output_tokens),
                str(cached),
                "ACP-Usage-Model",
                "缓存写入",
                "未知",
                "无价格",
            ):
                assert expected in lines, (label, expected, lines)
            assert "$0" not in lines, lines
            for unexpected in other_values:
                assert unexpected not in lines, (label, "session/other-turn fallback", unexpected, lines)
            grab(shot)
            escape()
            until(
                lambda: not any(
                    name(node) == "本轮用量" and node.get_role() == Atspi.Role.DIALOG
                    for node in tree()
                ),
                f"close-{shot}",
                10,
            )

        def check_context(shot):
            activate("上下文窗口未知")
            wait_text("最近回合 42 tokens")
            lines = texts()
            for expected in (
                "ACP Fixture/ACP-Usage-Model",
                "窗口上限",
                "已用",
                "剩余",
                "最近回合 42 tokens",
                "本会话（2 轮） 68 tokens",
            ):
                assert expected in lines, (expected, lines)
            latest = segment(
                lines,
                "最近回合 42 tokens",
                {"本会话（2 轮） 68 tokens"},
            )
            for expected in ("32", "10", "4", "缓存写入", "未知"):
                assert expected in latest, ("latest-turn", expected, latest)
            for aggregate in ("52", "16", "9", "68"):
                assert aggregate not in latest, ("aggregate leaked into latest", aggregate, latest)
            session = segment(lines, "本会话（2 轮） 68 tokens", {"查看完整用量"})
            for expected in ("52", "16", "9", "缓存写入", "未知"):
                assert expected in session, ("session-total", expected, session)
            for recent in ("32", "10", "4", "42"):
                assert recent not in session, ("latest leaked into aggregate", recent, session)
            window = segment(lines, "窗口上限", {"最近回合 42 tokens"})
            assert window.count("未知") >= 3, window
            assert "0" not in window, window
            grab(shot)
            escape()
            time.sleep(0.4)

        desktop = start_desktop()
        try:
            window_for(desktop)
            check_turn(
                "本轮用量：26 token",
                26,
                20,
                6,
                5,
                {"42", "32", "10", "52", "16", "68"},
                "01-turn-one-usage",
            )
            check_turn(
                "本轮用量：42 token",
                42,
                32,
                10,
                4,
                {"26", "20", "6", "52", "16", "68"},
                "02-turn-two-usage",
            )
            check_context("03-context-two-turns")

            # A real client restart must reload two task records, not add the
            # same UsageUpdated events to a second in-memory aggregate.
            stop_desktop(desktop)
            desktop = start_desktop()
            window_for(desktop)
            check_turn(
                "本轮用量：26 token",
                26,
                20,
                6,
                5,
                {"42", "32", "10", "52", "16", "68"},
                "04-reconnected-turn-one",
            )
            check_context("05-reconnected-context")
            after = backend_evidence()
            (out / "backend-after-reconnect.json").write_text(
                json.dumps(after, ensure_ascii=False, indent=2), encoding="utf-8"
            )
            assert after == before, "reconnect changed tasks, usage events or aggregate"
        finally:
            if desktop in procs:
                stop_desktop(desktop)
            for process in list(procs):
                try:
                    os.killpg(process.pid, 15)
                except ProcessLookupError:
                    pass
            time.sleep(0.4)
            for process in procs:
                if process.poll() is None:
                    try:
                        os.killpg(process.pid, 9)
                    except ProcessLookupError:
                        pass
            server_log.close()
            if desktop_log:
                desktop_log.close()
            for log in base.glob("*.log"):
                shutil.copy2(log, out / log.name)

    print(
        "USAGE_PARITY_OK: real ACP + X11; 26/42 per-turn, unpriced, "
        "latest 42 vs session 68, unknown window/cache-write, reconnect stable; "
        f"evidence in {out}",
        flush=True,
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())

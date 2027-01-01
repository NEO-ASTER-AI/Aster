#!/usr/bin/env python3
"""Real X11 project-settings parity checks with backend RPC evidence.

Run under a private display, for example:
  xvfb-run -a -s '-screen 0 1440x960x24' python3 tests/project_parity.py

The desktop connects through a loopback recording proxy. Only project-related
RPC payloads and responses are retained; authorization headers are never logged.
"""
import argparse
import atexit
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
import threading
import time
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from PIL import ImageGrab

ROOT = Path(__file__).resolve().parents[1]


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def rpc(port, token, method, **payload):
    body = json.dumps(dict(method=method, **payload)).encode()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        conn.request("POST", "/v1/call", body, {
            "Content-Type": "application/json",
            "Authorization": "Bearer " + token,
        })
        response = conn.getresponse()
        raw = response.read().decode()
        try:
            data = json.loads(raw)
        except json.JSONDecodeError:
            data = raw
        return response.status, data
    finally:
        conn.close()


def call(port, token, method, **payload):
    status, body = rpc(port, token, method, **payload)
    if status != 200:
        raise AssertionError((method, status, body))
    return body.get("data") if isinstance(body, dict) else body


def pair_token(port, admin_token, role, name):
    invitation = call(port, admin_token, "invite", role=role)
    body = json.dumps({
        "id": invitation["id"], "code": invitation["code"], "name": name,
    }).encode()
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
    try:
        conn.request("POST", "/v1/pair", body, {"Content-Type": "application/json"})
        response = conn.getresponse()
        reply = json.loads(response.read().decode())
        assert response.status == 200, (response.status, reply)
        credential = reply["data"]
    finally:
        conn.close()
    call(port, admin_token, "authorize_device",
         id=credential["id"], fingerprint=credential["fingerprint"])
    return credential["token"]


class Recorder:
    def __init__(self, server_port, output):
        self.server_port = server_port
        self.output = output
        self.lock = threading.Lock()
        self.sequence = 0
        recorder = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                metadata = {key.lower(): value for key, value in dict(getattr(self, "headers")).items()}
                transfer_encoding = metadata["transfer-encoding"] if "transfer-encoding" in metadata else ""
                if transfer_encoding.lower() == "chunked":
                    chunks = []
                    while True:
                        size_line = self.rfile.readline(128)
                        size = int(size_line.split(b";", 1)[0].strip(), 16)
                        if size == 0:
                            self.rfile.readline(128)
                            break
                        chunks.append(self.rfile.read(size))
                        assert self.rfile.read(2) == b"\r\n"
                    request_body = b"".join(chunks)
                else:
                    length = int(metadata["content-length"] if "content-length" in metadata else "0")
                    request_body = self.rfile.read(length)
                conn = http.client.HTTPConnection("127.0.0.1", recorder.server_port, timeout=35)
                try:
                    conn.request("POST", self.path, request_body, {
                        "Content-Type": metadata["content-type"] if "content-type" in metadata else "application/json",
                        "Authorization": metadata["authorization"] if "authorization" in metadata else "",
                        "Connection": "close",
                    })
                    response = conn.getresponse()
                    response_body = response.read()
                    status = response.status
                except http.client.RemoteDisconnected:
                    status = 502
                    response_body = b'{"error":"recording proxy upstream disconnected"}'
                finally:
                    conn.close()
                try:
                    request_json = json.loads(request_body)
                except Exception:
                    request_json = {"unparsed": request_body.decode(errors="replace")}
                method = request_json.get("method") if isinstance(request_json, dict) else None
                if method in {
                    "project_access", "set_project_access", "worktree_options",
                    "create_in_worktree", "update_project", "remove_project",
                }:
                    try:
                        response_json = json.loads(response_body)
                    except Exception:
                        response_json = response_body.decode(errors="replace")
                    with recorder.lock:
                        recorder.sequence += 1
                        entry = {
                            "sequence": recorder.sequence,
                            "method": method,
                            "request": request_json,
                            "status": status,
                            "response": response_json,
                        }
                        with recorder.output.open("a") as stream:
                            stream.write(json.dumps(entry, ensure_ascii=False) + "\n")
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(response_body)))
                self.end_headers()
                try:
                    self.wfile.write(response_body)
                except BrokenPipeError:
                    pass

            def log_message(self, *_args):
                pass

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_port
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_args):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=3)

    def entries(self, method=None):
        if not self.output.exists():
            return []
        rows = [json.loads(line) for line in self.output.read_text().splitlines() if line]
        return [row for row in rows if method is None or row["method"] == method]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", default=os.environ.get("ASTER_BIN_DIR") or str(ROOT / "target" / "debug"))
    parser.add_argument("--out", default=str(ROOT / "target" / "project-parity"))
    args = parser.parse_args()
    bin_dir = Path(args.bin_dir).resolve()
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    for pattern in ("*.png", "*.tsv", "*.json", "*.jsonl"):
        for stale in out.glob(pattern):
            stale.unlink()
    for log_name in ("desktop.log", "server.log"):
        (out / log_name).unlink(missing_ok=True)
    rpc_log = out / "backend-rpc.jsonl"
    rpc_log.write_text("")
    passes = []
    processes = []

    def cleanup_processes():
        for process in reversed(processes):
            try:
                os.killpg(process.pid, 15)
            except Exception:
                pass
        time.sleep(0.3)
        for process in processes:
            if process.poll() is None:
                try:
                    os.killpg(process.pid, 9)
                except Exception:
                    pass

    atexit.register(cleanup_processes)
    window = None
    display = None
    desktop = None
    desktop_log = None
    server_log = None
    evidence = {"checks": []}

    def mark(text):
        passes.append(text)
        evidence["checks"].append(text)
        print("PASS:", text, flush=True)

    with tempfile.TemporaryDirectory(prefix="aster-project-parity-") as temporary:
        base = Path(temporary)
        default = base / "default"
        alpha = base / "alpha"
        beta = base / "beta"
        checkouts = base / "checkouts"
        for directory in (default, alpha, beta, checkouts):
            directory.mkdir()
        (default / "marker.txt").write_text("default\n")
        (alpha / "marker.txt").write_text("alpha-main\n")
        (beta / "marker.txt").write_text("beta-main\n")
        subprocess.run(["git", "init", "-q"], cwd=alpha, check=True)
        subprocess.run(["git", "config", "user.name", "Project Parity"], cwd=alpha, check=True)
        subprocess.run(["git", "config", "user.email", "project@example.invalid"], cwd=alpha, check=True)
        subprocess.run(["git", "add", "marker.txt"], cwd=alpha, check=True)
        subprocess.run(["git", "commit", "-q", "-m", "alpha fixture"], cwd=alpha, check=True)
        review = checkouts / "alpha-review"
        subprocess.run([
            "git", "worktree", "add", "-q", "-b", "alpha-review", str(review), "HEAD",
        ], cwd=alpha, check=True)
        (review / "marker.txt").write_text("alpha-worktree\n")

        port = free_port()
        token = secrets.token_hex(32)
        config = base / "server.toml"
        config.write_text(f'''listen="127.0.0.1:{port}"
database="{base / 'state.sqlite'}"
parallel=2
allow_project_registration=true
managed_project_access=true
[agents.echo]
program="/bin/sh"
args=["-c", "cat >/dev/null; printf project-ok"]
cwd="{default}"
protocol="text"
timeout_secs=10
[access.echo]
read_files=true
write_files=true
git=true
git_write=true
shell="/bin/sh"
worktrees_dir="{checkouts}"
''')
        server_environment = dict(os.environ, ASTER_TOKEN=token)
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            server_environment.pop(key, None)
        server_log = (base / "server.log").open("w")
        server = subprocess.Popen(
            [str(bin_dir / "aster-server"), str(config)], cwd=base,
            env=server_environment, stdout=server_log, stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        processes.append(server)

        def until(check, label, seconds=25):
            deadline = time.time() + seconds
            last = None
            while time.time() < deadline:
                try:
                    last = check()
                    if last:
                        return last
                except Exception as error:
                    last = repr(error)
                time.sleep(0.15)
            raise AssertionError((label, last))

        until(lambda: rpc(port, token, "status")[0] == 200, "server-ready")
        for project_id, title, root in (
            ("alpha", "Alpha", alpha), ("beta", "Beta", beta),
        ):
            registered = call(port, token, "register_project", id=project_id,
                              title=title, root=str(root), agents=["echo"])
            assert registered["id"] == project_id
        fixture_options = call(port, token, "worktree_options", agent="echo", project="alpha")
        assert any(item["name"] == "alpha-review" for item in fixture_options["items"]), fixture_options
        evidence["fixtureWorktreeOptions"] = fixture_options
        evidence["initialStatus"] = call(port, token, "status")
        viewer_token = pair_token(port, token, "viewer", "project-parity-viewer")

        with Recorder(port, rpc_log) as recorder:
            preferences = base / "preferences.toml"
            desktop_environment = dict(
                os.environ,
                ASTER_URL=f"http://127.0.0.1:{recorder.port}",
                ASTER_TOKEN=token,
                ASTER_SETTINGS=str(preferences),
                ASTER_PLUGIN_DIR=str(base / "plugins"),
                XDG_SESSION_TYPE="x11",
            )
            for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
                desktop_environment.pop(key, None)
            desktop_log = (base / "desktop.log").open("w")
            desktop = subprocess.Popen(
                [str(bin_dir / "aster-desktop")], cwd=base, env=desktop_environment,
                stdout=desktop_log, stderr=subprocess.STDOUT, start_new_session=True,
            )
            processes.append(desktop)

            x11 = C.CDLL("libX11.so.6")
            xt = C.CDLL("libXtst.so.6")
            x11.XOpenDisplay.restype = C.c_void_p
            x11.XStringToKeysym.restype = C.c_ulong
            x11.XKeysymToKeycode.restype = C.c_ubyte
            x11.XKeysymToKeycode.argtypes = [C.c_void_p, C.c_ulong]
            display = C.c_void_p(x11.XOpenDisplay(None))
            assert display.value, "X11 display unavailable"
            window = 0
            for _ in range(200):
                tree = subprocess.check_output(
                    ["xwininfo", "-root", "-tree"], env={**os.environ, "LC_ALL": "C"},
                ).decode()
                largest = 0
                for line in tree.splitlines():
                    if '"Aster"' not in line and '"Kettu"' not in line:
                        continue
                    candidate = int(line.split()[0], 16)
                    info = subprocess.run(
                        ["xwininfo", "-id", hex(candidate)], capture_output=True,
                        env={**os.environ, "LC_ALL": "C"},
                    )
                    if info.returncode != 0 or b"IsViewable" not in info.stdout:
                        continue
                    dimensions = {}
                    for detail in info.stdout.decode().splitlines():
                        if ":" in detail:
                            key, value = detail.split(":", 1)
                            dimensions[key.strip()] = value.strip()
                    area = int(dimensions.get("Width", "0")) * int(dimensions.get("Height", "0"))
                    if area > largest:
                        largest = area
                        window = candidate
                if largest >= 400 * 300:
                    break
                window = 0
                if desktop.poll() is not None:
                    raise AssertionError(("desktop-exited", desktop.returncode))
                time.sleep(0.1)
            assert window, "no visible Aster/Kettu X11 window"
            x11.XMoveWindow.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_int]
            x11.XResizeWindow.argtypes = [C.c_void_p, C.c_ulong, C.c_uint, C.c_uint]
            x11.XSetInputFocus.argtypes = [C.c_void_p, C.c_ulong, C.c_int, C.c_ulong]
            x11.XSync.argtypes = [C.c_void_p, C.c_int]
            x11.XFlush.argtypes = [C.c_void_p]
            x11.XMoveWindow(display, C.c_ulong(window), 0, 0)
            x11.XResizeWindow(display, C.c_ulong(window), 1240, 820)
            x11.XSetInputFocus(display, C.c_ulong(window), 1, C.c_ulong(0))
            x11.XSync(display, 0)
            xt.XTestFakeMotionEvent.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ulong]
            xt.XTestFakeButtonEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
            xt.XTestFakeKeyEvent.argtypes = [C.c_void_p, C.c_uint, C.c_int, C.c_ulong]
            time.sleep(1.0)

            def geometry():
                text = subprocess.check_output(
                    ["xwininfo", "-id", hex(window)], env={**os.environ, "LC_ALL": "C"},
                ).decode()
                values = {}
                for line in text.splitlines():
                    if ":" in line:
                        key, value = line.split(":", 1)
                        values[key.strip()] = value.strip()
                return tuple(int(values[key]) for key in (
                    "Absolute upper-left X", "Absolute upper-left Y", "Width", "Height",
                ))

            def grab(name):
                time.sleep(0.35)
                gx, gy, width, height = geometry()
                image = ImageGrab.grab(
                    bbox=(gx, gy, gx + width, gy + height), xdisplay=os.environ["DISPLAY"],
                )
                assert image.size == (width, height), (name, image.size, width, height)
                image.save(out / f"{name}.png")
                return image

            def ocr(name="ocr-current"):
                image = grab(name)
                scaled = image.resize((image.width * 2, image.height * 2))
                path = out / f".{name}-2x.png"
                scaled.save(path)
                result = subprocess.run([
                    "tesseract", str(path), "stdout", "-l", "chi_sim+eng", "--psm", "11", "tsv",
                ], capture_output=True, text=True, check=True)
                path.unlink(missing_ok=True)
                (out / f"{name}.tsv").write_text(result.stdout)
                lines = {}
                for row in result.stdout.splitlines()[1:]:
                    columns = row.split("\t")
                    if len(columns) != 12 or not columns[11].strip():
                        continue
                    try:
                        confidence = float(columns[10])
                        left, top, width, height = map(int, columns[6:10])
                        block, paragraph, line = map(int, columns[2:5])
                    except ValueError:
                        continue
                    if confidence < 15:
                        continue
                    key = (block, paragraph, line)
                    item = lines.setdefault(key, {"words": [], "box": [left, top, left + width, top + height]})
                    item["words"].append(columns[11])
                    item["box"][0] = min(item["box"][0], left)
                    item["box"][1] = min(item["box"][1], top)
                    item["box"][2] = max(item["box"][2], left + width)
                    item["box"][3] = max(item["box"][3], top + height)
                result_lines = []
                for item in lines.values():
                    text = "".join(item["words"])
                    x1, y1, x2, y2 = [value // 2 for value in item["box"]]
                    result_lines.append({"text": text, "box": (x1, y1, x2, y2)})
                return result_lines

            def locate(text, region=None, ocr_name="ocr-current"):
                matches = []
                for item in ocr(ocr_name):
                    if text.replace(" ", "") not in item["text"].replace(" ", ""):
                        continue
                    x1, y1, x2, y2 = item["box"]
                    center = ((x1 + x2) // 2, (y1 + y2) // 2)
                    if region is None or (region[0] <= center[0] <= region[2] and region[1] <= center[1] <= region[3]):
                        matches.append((center, item))
                if not matches:
                    recognized = [item["text"] for item in ocr(ocr_name + "-failure")]
                    raise AssertionError(("text-not-found", text, region, recognized))
                return matches[0]

            def click(x, y, button=1):
                xt.XTestFakeMotionEvent(display, 0, int(x), int(y), 0)
                x11.XFlush(display)
                time.sleep(0.08)
                for down in (1, 0):
                    xt.XTestFakeButtonEvent(display, button, down, 0)
                    x11.XFlush(display)
                    time.sleep(0.07)
                time.sleep(0.35)

            def click_text(text, region=None, button=1, occurrence=0):
                matches = []
                for item in ocr():
                    if text.replace(" ", "") not in item["text"].replace(" ", ""):
                        continue
                    x1, y1, x2, y2 = item["box"]
                    center = ((x1 + x2) // 2, (y1 + y2) // 2)
                    if region is None or (region[0] <= center[0] <= region[2] and region[1] <= center[1] <= region[3]):
                        matches.append(center)
                if len(matches) <= occurrence:
                    recognized = [item["text"] for item in ocr("ocr-click-failure")]
                    raise AssertionError(("click-text-not-found", text, region, recognized))
                click(*matches[occurrence], button=button)

            def click_primary_blue(region, name="primary-button"):
                image = grab(name)
                points = []
                for y in range(region[1], region[3], 2):
                    for x in range(region[0], region[2], 2):
                        red, green, blue = image.getpixel((x, y))[:3]
                        if blue > 150 and blue - red > 90 and blue - green > 35:
                            points.append((x, y))
                assert len(points) > 40, (name, "primary blue button not found", len(points))
                # Group nearby blue pixels into clusters (hover text/focus accents elsewhere can be blue too)
                # and click the center of the largest solid button cluster, never a midpoint between two regions.
                remaining = set(points)
                clusters = []
                while remaining:
                    seed = next(iter(remaining))
                    stack = [seed]
                    remaining.discard(seed)
                    part = []
                    while stack:
                        px, py = stack.pop()
                        part.append((px, py))
                        for dx in (-8, 0, 8):
                            for dy in (-8, 0, 8):
                                q = (px + dx, py + dy)
                                if q in remaining:
                                    remaining.discard(q)
                                    stack.append(q)
                    clusters.append(part)
                best = max(clusters, key=len)
                xs = [point[0] for point in best]
                ys = [point[1] for point in best]
                click((min(xs) + max(xs)) // 2, (min(ys) + max(ys)) // 2)

            def key(symbol, ctrl=False):
                code = x11.XKeysymToKeycode(display, x11.XStringToKeysym(symbol.encode()))
                assert code, symbol
                if ctrl:
                    control = x11.XKeysymToKeycode(display, x11.XStringToKeysym(b"Control_L"))
                    xt.XTestFakeKeyEvent(display, control, 1, 0)
                xt.XTestFakeKeyEvent(display, code, 1, 0)
                xt.XTestFakeKeyEvent(display, code, 0, 0)
                if ctrl:
                    xt.XTestFakeKeyEvent(display, control, 0, 0)
                x11.XFlush(display)
                time.sleep(0.12)

            symbols = {"-": "minus", "_": "minus", "/": "slash", ".": "period", " ": "space"}

            def type_ascii(text):
                for character in text:
                    key(symbols.get(character, character.lower()))

            try:
                sidebar = (0, 80, 272, 760)
                settings_nav = (270, 60, 520, 790)
                settings_body = (400, 50, 1235, 795)

                click_text("Alpha", region=sidebar, button=3)
                grab("00-alpha-context")
                click_text("项目设置")
                grab("01-alpha-settings")
                mark("Alpha project context menu opens real settings sheet")

                label_bottom = locate("名称", region=settings_body)[1]["box"][3]
                click(760, label_bottom + 22)
                key("End")
                type_ascii("-renamed")
                grab("02-general-unsaved-draft")
                assert next(p for p in call(port, token, "status")["projects"] if p["id"] == "alpha")["title"] == "Alpha"
                mark("general name edit remains an unsubmitted draft")

                click_text("文件夹", region=settings_nav)
                grab("03-real-root-and-grants")
                access_rows = recorder.entries("project_access")
                assert access_rows and access_rows[-1]["request"]["project"] == "alpha", access_rows
                assert "read_files" in access_rows[-1]["response"]["data"]["access"], access_rows[-1]
                status = call(port, token, "status")
                assert status["project_locations"]["alpha"]["root"] == str(alpha)
                assert status["project_grants"]["alpha"]["read_files"] is True
                click_text("读取项目文件", region=settings_body)
                click_primary_blue((1000, 300, 1225, 700), "save-permission-button")
                until(lambda: recorder.entries("set_project_access"), "set-project-access-rpc")
                saved_access = recorder.entries("set_project_access")[-1]
                assert saved_access["request"]["project"] == "alpha", saved_access
                assert saved_access["request"]["access"]["read_files"] is True, saved_access
                assert saved_access["request"]["access"]["write_files"] is False, saved_access
                assert saved_access["status"] == 200, saved_access
                current_access = call(port, token, "project_access", project="alpha")
                assert current_access["access"]["read_files"] is True, current_access
                assert next(p for p in call(port, token, "status")["projects"] if p["id"] == "alpha")["title"] == "Alpha"
                evidence["permissionUpdate"] = saved_access
                grab("04-permissions-saved-draft-retained")
                mark("permission page edits real Alpha grant while general draft stays unsaved")

                click_text("工作树", region=settings_nav)
                until(lambda: recorder.entries("worktree_options"), "worktree-options-rpc")
                options_rpc = recorder.entries("worktree_options")[-1]
                assert options_rpc["request"]["agent"] == "echo", options_rpc
                assert options_rpc["request"]["project"] == "alpha", options_rpc
                assert options_rpc["status"] == 200, options_rpc
                assert any(item["name"] == "alpha-review"
                           for item in options_rpc["response"]["data"]["items"]), options_rpc
                evidence["worktreeOptionsRpc"] = options_rpc
                grab("05-real-worktree-options")
                mark("worktree page receives real project-scoped WorktreeOptions response")

                # The unselected 通用 label is intermittently omitted by OCR;
                # its fixed tab center in the 1240x820 settings sheet is stable.
                click(403, 385)
                grab("06-general-draft-after-permissions-and-worktrees")
                grab("save-general-button")
                click(542, 288)
                until(lambda: recorder.entries("update_project"), "update-project-rpc")
                update = recorder.entries("update_project")[-1]
                assert update["request"]["project"] == "alpha", update
                assert update["request"]["expected_root"] == str(alpha), update
                assert update["request"]["root"] == str(alpha), update
                assert update["request"]["title"] == "Alpha-renamed", update
                assert update["status"] == 200, update
                updated_status = call(port, token, "status")
                alpha_after = next(p for p in updated_status["projects"] if p["id"] == "alpha")
                beta_after = next(p for p in updated_status["projects"] if p["id"] == "beta")
                assert alpha_after["title"] == "Alpha-renamed", alpha_after
                assert beta_after["title"] == "Beta", beta_after
                assert updated_status["project_locations"]["beta"]["root"] == str(beta)
                evidence["renameUpdateRpc"] = update
                evidence["updatedStatus"] = updated_status
                grab("07-alpha-renamed-beta-unchanged")
                mark("UI rename sends exact alpha id/expected_root and leaves Beta isolated")

                key("Escape")
                click_text("Beta", region=sidebar, button=3)
                click_text("项目设置")
                grab("08-beta-settings-isolated")
                assert call(port, token, "status")["project_locations"]["beta"]["root"] == str(beta)
                key("Escape")
                mark("second project settings opens with its own unchanged root")

                denied_status, denied = rpc(
                    port, viewer_token, "update_project", project="beta",
                    title="Viewer-must-not-write", root=str(beta), expected_root=str(beta),
                )
                assert denied_status == 403, (denied_status, denied)
                beta_final = next(p for p in call(port, token, "status")["projects"] if p["id"] == "beta")
                assert beta_final["title"] == "Beta", beta_final
                evidence["viewerDenied"] = {
                    "status": denied_status, "response": denied, "betaAfter": beta_final,
                }
                mark("Viewer update_project is rejected with HTTP 403 and Beta remains unchanged")

                evidence["result"] = "PROJECT_PARITY_OK"
                (out / "evidence.json").write_text(json.dumps(evidence, ensure_ascii=False, indent=2))
                print(f"PROJECT_PARITY_OK ({len(passes)} checks); evidence in {out}", flush=True)
                return 0
            except Exception as error:
                evidence["result"] = "FAILED"
                evidence["error"] = repr(error)
                evidence["traceback"] = traceback.format_exc()
                try:
                    grab("99-failure")
                except Exception as screenshot_error:
                    evidence["screenshotError"] = repr(screenshot_error)
                (out / "failure.json").write_text(json.dumps(evidence, ensure_ascii=False, indent=2))
                raise
            finally:
                (out / "passes.json").write_text(json.dumps(passes, ensure_ascii=False, indent=2))
                cleanup_processes()
                if desktop_log:
                    desktop_log.close()
                if server_log:
                    server_log.close()
                shutil.copy2(base / "desktop.log", out / "desktop.log")
                shutil.copy2(base / "server.log", out / "server.log")


if __name__ == "__main__":
    sys.exit(main())

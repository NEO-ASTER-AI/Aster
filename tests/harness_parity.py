#!/usr/bin/env python3
"""Real-X11 managed Harness install/update acceptance with a local npm fixture.

No registry access is possible: the isolated Desktop PATH contains only the
fixture Node executable and its fake npm-cli.js. Backend status and on-disk
selection/release assertions are authoritative; OCR only drives/locates UI.

Run, for example:
  xvfb-run -a -s '-screen 0 1440x1000x24' \
    python3 tests/harness_parity.py --out target/harness-parity
"""
import argparse
import ctypes as c
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

from PIL import ImageGrab

ROOT = Path(__file__).resolve().parents[1]

NODE_FIXTURE = r'''#!/usr/bin/python3
import json, os, pathlib, sys, time
root = pathlib.Path(__file__).parent
args = sys.argv[1:]
mode = (root / "mode").read_text().strip()
def log(event, **fields):
    with (root / "calls.jsonl").open("a") as out:
        out.write(json.dumps({"event": event, "args": args, "mode": mode, **fields}) + "\n")
        out.flush()
assert os.environ["HOME"] == os.getcwd()
assert os.environ["PATH"] == str(root)
for name in ("ASTER_TOKEN", "NPM_TOKEN", "NODE_OPTIONS", "NPM_CONFIG_REGISTRY"):
    assert name not in os.environ, name
if args[-1] == "--version":
    log("verify_started")
    if mode == "paced":
        time.sleep(1.4)
    print(pathlib.Path(args[0]).read_text().strip())
    log("verify_finished")
    sys.exit(0)
assert args[0] == str(root / "node_modules/npm/bin/npm-cli.js")
for flag in ("--ignore-scripts", "--registry=https://registry.npmjs.org/", "--strict-ssl", "--no-audit", "--no-fund"):
    assert flag in args, flag
for flag in ("--userconfig", "--globalconfig"):
    assert pathlib.Path(args[args.index(flag) + 1]).read_text() == ""
if "view" in args:
    assert args[-2] == "@earendil-works/pi-coding-agent@latest", args
    log("view")
    print(json.dumps((root / "version").read_text().strip()))
    sys.exit(0)
assert args[-2] == "install", args
assert "--global=false" in args and "--no-save" in args
assert "--engine-strict" in args and "--include=optional" in args
name, version = args[-1].rsplit("@", 1)
assert name == "@earendil-works/pi-coding-agent" and version != "latest"
prefix = pathlib.Path(args[args.index("--prefix") + 1])
log("install_started", package=name, version=version, prefix=str(prefix))
target = prefix / "node_modules" / name
target.mkdir(parents=True)
if mode == "cancel":
    time.sleep(30)
elif mode == "paced":
    time.sleep(1.4)
(target / "package.json").write_text(json.dumps({
    "name": name, "version": version, "bin": {"pi": "entry.js"}
}))
(target / "entry.js").write_text(version)
log("install_finished", package=name, version=version)
'''


def norm(text):
    return "".join(text.split()).replace("（", "(").replace("）", ")").replace("…", "").lower()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin-dir", default=os.environ.get("ASTER_BIN_DIR") or str(ROOT / "target" / "debug"))
    parser.add_argument("--out", default=str(ROOT / "target" / "harness-parity"))
    args = parser.parse_args()
    if not os.environ.get("DISPLAY"):
        raise SystemExit("DISPLAY is required; run under xvfb-run or a real X11 session")
    bin_dir = Path(args.bin_dir).resolve()
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)
    for old in out.glob("*.png"):
        old.unlink()

    with tempfile.TemporaryDirectory(prefix="aster-harness-x11-") as tmp:
        base = Path(tmp)
        fixture = base / "fixture-bin"
        fixture.mkdir()
        node = fixture / "node"
        node.write_text(NODE_FIXTURE)
        node.chmod(0o700)
        npm = fixture / "node_modules/npm/bin/npm-cli.js"
        npm.parent.mkdir(parents=True)
        npm.write_text("// local fixture; never executed by a real Node.js\n")
        (fixture / "version").write_text("7.8.9")
        (fixture / "mode").write_text("paced")
        home = base / "home"
        home.mkdir()
        host = base / "host"
        host.mkdir(mode=0o700)
        prefs = base / "prefs.toml"
        env = dict(os.environ)
        for key in ("ASTER_URL", "ASTER_TOKEN", "ASTER_CA", "ASTER_IDENTITY", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(key, None)
        env.update(
            ASTER_DATA_DIR=str(host),
            ASTER_SETTINGS=str(prefs),
            ASTER_PLUGIN_DIR=str(base / "plugins"),
            HOME=str(home),
            PATH=str(fixture),
            XDG_SESSION_TYPE="x11",
            NPM_TOKEN="fixture-must-be-cleared",
            NODE_OPTIONS="fixture-must-be-cleared",
            NPM_CONFIG_REGISTRY="http://127.0.0.1:9/never-use",
        )
        desktop_log = open(base / "desktop.log", "w")
        desktop = subprocess.Popen(
            [str(bin_dir / "aster-desktop")], cwd=base, env=env,
            stdout=desktop_log, stderr=subprocess.STDOUT, start_new_session=True,
        )
        port = token = None

        def call(method, **params):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
            try:
                conn.request("POST", "/v1/call", json.dumps(dict(method=method, **params)), {
                    "Content-Type": "application/json", "Authorization": "Bearer " + token,
                })
                response = conn.getresponse()
                body = response.read().decode()
                if response.status != 200:
                    raise RuntimeError((method, response.status, body[:300]))
                return json.loads(body).get("data")
            finally:
                conn.close()

        def until(check, label, secs=30):
            end = time.time() + secs
            last = None
            while time.time() < end:
                if desktop.poll() is not None:
                    desktop_log.flush()
                    raise AssertionError(("desktop-exited", desktop.returncode, (base / "desktop.log").read_text(errors="replace")[-2500:]))
                try:
                    last = check()
                    if last:
                        return last
                except (ConnectionRefusedError, FileNotFoundError, ConnectionResetError):
                    pass
                time.sleep(0.2)
            raise AssertionError((label, last))

        lib = c.CDLL("libX11.so.6")
        xt = c.CDLL("libXtst.so.6")
        lib.XOpenDisplay.argtypes = [c.c_char_p]
        lib.XOpenDisplay.restype = c.c_void_p
        lib.XStringToKeysym.argtypes = [c.c_char_p]
        lib.XStringToKeysym.restype = c.c_ulong
        lib.XKeysymToKeycode.argtypes = [c.c_void_p, c.c_ulong]
        lib.XKeysymToKeycode.restype = c.c_ubyte
        display = c.c_void_p(lib.XOpenDisplay(None))
        assert display.value, "cannot open X11 display"
        xt.XTestFakeMotionEvent.argtypes = [c.c_void_p, c.c_int, c.c_int, c.c_int, c.c_ulong]
        xt.XTestFakeButtonEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
        xt.XTestFakeKeyEvent.argtypes = [c.c_void_p, c.c_uint, c.c_int, c.c_ulong]
        lib.XFlush.argtypes = [c.c_void_p]
        lib.XSync.argtypes = [c.c_void_p, c.c_int]
        lib.XMoveWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_int]
        lib.XResizeWindow.argtypes = [c.c_void_p, c.c_ulong, c.c_uint, c.c_uint]
        lib.XSetInputFocus.argtypes = [c.c_void_p, c.c_ulong, c.c_int, c.c_ulong]

        window = 0
        for _ in range(200):
            tree = subprocess.check_output(["xwininfo", "-root", "-tree"], env={**os.environ, "LC_ALL": "C"}).decode()
            for line in tree.splitlines():
                if '"Aster"' not in line:
                    continue
                wid = int(line.split()[0], 16)
                info = subprocess.run(["xwininfo", "-id", hex(wid)], capture_output=True, env={**os.environ, "LC_ALL": "C"})
                if info.returncode == 0 and b"IsViewable" in info.stdout:
                    window = wid
                    break
            if window:
                break
            if desktop.poll() is not None:
                raise AssertionError(("desktop-exited-before-window", desktop.returncode, (base / "desktop.log").read_text(errors="replace")[-2500:]))
            time.sleep(0.1)
        assert window, "no viewable Aster X11 window"
        lib.XMoveWindow(display, c.c_ulong(window), 0, 0)
        lib.XResizeWindow(display, c.c_ulong(window), 1240, 900)
        lib.XSetInputFocus(display, c.c_ulong(window), 1, c.c_ulong(0))
        lib.XSync(display, 0)
        time.sleep(0.8)

        def geometry():
            text = subprocess.check_output(["xwininfo", "-id", hex(window)], env={**os.environ, "LC_ALL": "C"}).decode()
            values = {}
            for line in text.splitlines():
                if ":" in line:
                    key, value = line.split(":", 1)
                    values[key.strip()] = value.strip()
            return tuple(int(values[key]) for key in ("Absolute upper-left X", "Absolute upper-left Y", "Width", "Height"))

        def image(name=None):
            gx, gy, width, height = geometry()
            im = ImageGrab.grab(bbox=(gx, gy, gx + width, gy + height), xdisplay=os.environ["DISPLAY"])
            assert im.size == (width, height)
            if name:
                im.save(out / f"{name}.png")
            return im

        def ocr_lines():
            scale = 2
            im = image().resize((geometry()[2] * scale, geometry()[3] * scale))
            path = base / "ocr.png"
            im.save(path)
            result = subprocess.run(
                ["tesseract", str(path), "stdout", "-l", "chi_sim+eng", "--psm", "11", "tsv"],
                capture_output=True, text=True, check=True,
            )
            grouped = {}
            raw_lines = result.stdout.splitlines()
            header = raw_lines[0].split("\t")
            for raw in raw_lines[1:]:
                # OCR sometimes emits a literal quote as a recognized glyph.
                # TSV columns are positional, not CSV-quoted; csv.DictReader
                # would swallow all following rows in that case.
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
                x = min(int(word["left"]) for word in words) // scale
                y = min(int(word["top"]) for word in words) // scale
                right = max(int(word["left"]) + int(word["width"]) for word in words) // scale
                bottom = max(int(word["top"]) + int(word["height"]) for word in words) // scale
                lines.append({
                    "text": " ".join(word["text"] for word in words),
                    "box": (x, y, right, bottom),
                })
            return lines

        def matches(needle, exact=False, y_min=0):
            wanted = norm(needle)
            found = [line for line in ocr_lines()
                     if line["box"][1] >= y_min
                     and (norm(line["text"]) == wanted if exact else wanted in norm(line["text"]))]
            return sorted(found, key=lambda line: (len(norm(line["text"])), line["box"][1]))

        def wait_text(needle, exact=False, secs=30, y_min=0):
            return until(lambda: (lambda found: found[0] if found else None)(matches(needle, exact, y_min)),
                         ("ui-text", needle, exact), secs)

        def click_text(needle, exact=True, y_min=0):
            line = wait_text(needle, exact, 30, y_min)
            x1, y1, x2, y2 = line["box"]
            click((x1 + x2) // 2, (y1 + y2) // 2)
            return line

        def click_primary():
            # White text on the accent button is not reliably OCR'ed with the
            # installed chi_sim data. Locate the large connected accent fill,
            # not a fixed y coordinate (the offer panel changes height).
            im = image().convert("RGB")
            pixels = {(x, y) for y in range(80, im.height) for x in range(280, im.width)
                      if (lambda rgb: rgb[0] < 100 and rgb[2] > 120 and rgb[2] > rgb[1] * 1.1)(im.getpixel((x, y)))}
            candidates = []
            while pixels:
                start = pixels.pop()
                stack = [start]
                part = [start]
                while stack:
                    x, y = stack.pop()
                    for point in ((x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)):
                        if point in pixels:
                            pixels.remove(point)
                            stack.append(point)
                            part.append(point)
                xs = [point[0] for point in part]
                ys = [point[1] for point in part]
                box = (min(xs), min(ys), max(xs), max(ys))
                if len(part) > 500 and box[2] - box[0] > 40 and box[3] - box[1] > 20:
                    candidates.append((len(part), box))
            assert candidates, "no primary accent button found"
            _, (x1, y1, x2, y2) = max(candidates)
            click((x1 + x2) // 2, (y1 + y2) // 2)

        def click(x, y):
            xt.XTestFakeMotionEvent(display, 0, int(x), int(y), 0)
            lib.XFlush(display)
            time.sleep(0.08)
            for down in (1, 0):
                xt.XTestFakeButtonEvent(display, 1, down, 0)
                lib.XFlush(display)
                time.sleep(0.08)
            time.sleep(0.35)

        def key(symbol, ctrl=False):
            code = lib.XKeysymToKeycode(display, lib.XStringToKeysym(symbol.encode()))
            assert code, symbol
            control = lib.XKeysymToKeycode(display, lib.XStringToKeysym(b"Control_L"))
            if ctrl:
                xt.XTestFakeKeyEvent(display, control, 1, 0)
            xt.XTestFakeKeyEvent(display, code, 1, 0)
            xt.XTestFakeKeyEvent(display, code, 0, 0)
            if ctrl:
                xt.XTestFakeKeyEvent(display, control, 0, 0)
            lib.XFlush(display)
            time.sleep(0.25)

        def type_ascii(text):
            for char in text:
                key(char.lower())

        def fixture_calls():
            path = fixture / "calls.jsonl"
            if not path.exists():
                return []
            return [json.loads(line) for line in path.read_text().splitlines()]

        def harness_status():
            status = call("status")
            return status, {item["id"]: item for item in status["harnesses"]}

        def selection():
            path = host / "harnesses/pi/current.json"
            return json.loads(path.read_text()) if path.exists() else None

        def release_dirs():
            root = host / "harnesses/pi"
            return sorted(root.glob("release-*")) if root.exists() else []

        report = {"assertions": []}
        try:
            config_text = until(lambda: (host / "host.toml").read_text() if (host / "host.toml").exists() else None, "host-config")
            port = int(re.search(r'listen\s*=\s*"127\.0\.0\.1:(\d+)"', config_text).group(1))
            token = (host / "host.token").read_text().strip()
            status, infos = until(lambda: (lambda pair: pair if pair[0].get("version") else None)(harness_status()), "managed-status")
            assert status["agents"] == [] and not infos["pi"]["installed"], (status["agents"], infos["pi"])
            assert not selection() and not release_dirs()
            image("01-home")
            report["assertions"].append("fresh managed host has no Pi agent, selection, or private release")

            key("k", ctrl=True)
            type_ascii("harness")
            key("Return")
            # Post-589da4d two-group catalog subtitle/status on a fresh host.
            wait_text("尚未检测到已安装的 Harness")
            image("02-harness-catalog")
            # Open the Pi card directly by its unique "RPC" title token. Searching
            # "pi" also matches provider "Anthropic", leaving Claude cards first.
            click_text("RPC", exact=False)
            wait_text("本机安装与程序选择")
            image("03-pi-detail")
            click_primary()
            wait_text("@earendil-works/pi-coding-agent")
            wait_text("7.8.9")
            image("04-exact-offer")
            report["assertions"].append("real X11 confirmation shows exact @earendil-works/pi-coding-agent@7.8.9 offer")
            click_primary()
            wait_text("下载已确认的版本")
            image("05-downloading")
            wait_text("校验包清单")
            image("06-verifying")
            report["assertions"].append("real X11 displays Downloading and Verifying stages during the local fixture install")
            wait_text("更改已应用", secs=40)
            image("07-install-complete")
            status, infos = until(lambda: (lambda pair: pair if pair[1]["pi"]["installed"] and pair[1]["pi"]["version"] == "7.8.9" else None)(harness_status()), "installed-status", 40)
            current = selection()
            assert current["Private"]["version"] == "7.8.9", current
            releases = release_dirs()
            assert len(releases) == 1 and releases[0].name == current["Private"]["directory"], releases
            manifest = releases[0] / "node_modules/@earendil-works/pi-coding-agent/package.json"
            package = json.loads(manifest.read_text())
            assert package["name"] == "@earendil-works/pi-coding-agent" and package["version"] == "7.8.9", package
            assert infos["pi"]["path"].startswith(str(releases[0])) and not infos["pi"]["path"].startswith(str(fixture)), infos["pi"]
            assert status["agents"] == ["pi"], status["agents"]
            assert any(item["name"] == "pi" and item["discovered"] for item in status["agent_details"]), status["agent_details"]
            calls = fixture_calls()
            installed = [entry for entry in calls if entry["event"] == "install_finished"]
            assert [(entry["package"], entry["version"]) for entry in installed] == [("@earendil-works/pi-coding-agent", "7.8.9")], calls
            report["install_status"] = status
            report["install_selection"] = current
            report["install_release_directories"] = [str(path) for path in releases]
            report["assertions"].append("real X11 install reaches completion, backend rescans Pi 7.8.9, and exact private release is on disk")

            (fixture / "version").write_text("8.0.0")
            (fixture / "mode").write_text("cancel")
            before_cancel = (host / "harnesses/pi/current.json").read_bytes()
            click_text("再次检查")
            wait_text("8.0.0")
            image("08-update-offer")
            click_primary()
            wait_text("下载已确认的版本")
            until(lambda: any(entry["event"] == "install_started" and entry.get("version") == "8.0.0" for entry in fixture_calls()), "cancel-fixture-started")
            image("09-update-downloading")
            click_text("取消", exact=False)
            wait_text("操作已取消")
            image("10-update-cancelled")
            assert (host / "harnesses/pi/current.json").read_bytes() == before_cancel
            assert selection() == current and release_dirs() == releases
            _, after_infos = harness_status()
            assert after_infos["pi"]["installed"] and after_infos["pi"]["version"] == "7.8.9", after_infos["pi"]
            calls = fixture_calls()
            assert any(entry["event"] == "install_started" and entry.get("version") == "8.0.0" for entry in calls), calls
            assert not any(entry["event"] == "install_finished" and entry.get("version") == "8.0.0" for entry in calls), calls
            report["cancel_status"] = harness_status()[0]
            report["cancel_selection"] = selection()
            report["cancel_release_directories"] = [str(path) for path in release_dirs()]
            report["assertions"].append("real X11 slow 8.0.0 update shows Downloading, Cancel cleans staging, and backend/filesystem stay on 7.8.9")
            report["fixture_calls"] = calls
            for assertion in report["assertions"]:
                print("PASS: " + assertion, flush=True)
        finally:
            if desktop.poll() is None:
                try:
                    image("99-final-window")
                except Exception:
                    pass
            try:
                os.killpg(desktop.pid, 15)
            except ProcessLookupError:
                pass
            time.sleep(0.5)
            if desktop.poll() is None:
                try:
                    os.killpg(desktop.pid, 9)
                except ProcessLookupError:
                    pass
            desktop_log.close()
            shutil.copy2(base / "desktop.log", out / "desktop.log")
            if (fixture / "calls.jsonl").exists():
                shutil.copy2(fixture / "calls.jsonl", out / "fixture-calls.jsonl")
            report["out"] = str(out)
            (out / "report.json").write_text(json.dumps(report, ensure_ascii=False, indent=2))

    print(f"HARNESS_PARITY_OK ({len(report['assertions'])} assertions); evidence in {out}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())

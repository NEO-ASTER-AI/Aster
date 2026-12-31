"""End-to-end checks for the authenticated Linux desktop channel.

Always spawn a new Xvfb with its own Xauthority file. Neither the service nor
the input test is ever run on the developer's desktop.
"""
import base64
import contextlib
import ctypes
import http.client
import io
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import time

from PIL import Image


ROOT = Path(__file__).resolve().parents[1]
SERVER = ROOT / "target" / os.getenv("PROFILE", "debug") / "aster-server"
SIZE = (960, 600)


@contextlib.contextmanager
def fixture():
    x = ctypes.CDLL("libX11.so.6")
    pointer, ulong, integer = ctypes.c_void_p, ctypes.c_ulong, ctypes.c_int
    x.XOpenDisplay.restype = pointer
    x.XDefaultRootWindow.restype = x.XCreateSimpleWindow.restype = ulong
    for name, types in {
        "XOpenDisplay": (ctypes.c_char_p,),
        "XDefaultRootWindow": (pointer,),
        "XDisplayWidth": (pointer, integer),
        "XDisplayHeight": (pointer, integer),
        "XCreateSimpleWindow": (pointer, ulong, integer, integer, integer, integer, integer, ulong, ulong),
        "XSelectInput": (pointer, ulong, ctypes.c_long),
        "XMapWindow": (pointer, ulong),
        "XSetInputFocus": (pointer, ulong, integer, ulong),
        "XSync": (pointer, integer),
        "XPending": (pointer,),
        "XNextEvent": (pointer, pointer),
        "XKeysymToKeycode": (pointer, ulong),
        "XDestroyWindow": (pointer, ulong),
        "XCloseDisplay": (pointer,),
    }.items():
        getattr(x, name).argtypes = types

    class Input(ctypes.Structure):
        _fields_ = [
            ("type", integer), ("serial", ulong), ("send_event", integer),
            ("display", pointer), ("window", ulong), ("root", ulong),
            ("child", ulong), ("time", ulong), ("x", integer), ("y", integer),
            ("x_root", integer), ("y_root", integer), ("state", ctypes.c_uint),
            ("code", ctypes.c_uint), ("same_screen", integer),
            ("padding", ctypes.c_long * 24),
        ]

    display = x.XOpenDisplay(None)
    assert display
    assert (x.XDisplayWidth(display, 0), x.XDisplayHeight(display, 0)) == SIZE
    win = x.XCreateSimpleWindow(display, x.XDefaultRootWindow(display), 0, 0, *SIZE, 0, 0, 0x22AA66)
    x.XSelectInput(display, win, 15 | 64 | 128)
    x.XMapWindow(display, win)
    x.XSetInputFocus(display, win, 1, 0)
    x.XSync(display, 1)

    def events():
        result = []
        x.XSync(display, 0)
        while x.XPending(display):
            item = Input()
            x.XNextEvent(display, ctypes.byref(item))
            if item.type in (2, 3, 4, 5, 6):
                result.append((item.type, item.code, item.x, item.y, item.state))
        return result

    try:
        yield events, lambda sym: x.XKeysymToKeycode(display, sym)
    finally:
        x.XDestroyWindow(display, win)
        x.XCloseDisplay(display)


@contextlib.contextmanager
def service(control=None):
    token = secrets.token_hex(32)
    with tempfile.TemporaryDirectory(prefix="aster-screen-") as folder:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        config = f"""listen="127.0.0.1:{port}"
database="state.sqlite"
parallel=1
[agents.fixture]
program="/bin/cat"
protocol="text"
cwd="{folder}"
timeout_secs=5
"""
        if control is not None:
            config += f"\n[desktop]\nenabled=true\nallow_control={str(control).lower()}\n"
        Path(folder, "server.toml").write_text(config)
        child = subprocess.Popen([SERVER, "server.toml"], cwd=folder,
                                 env=dict(os.environ, ASTER_TOKEN=token))

        def request(op, expected=200, authorized=True, **data):
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=8)
            try:
                headers = {"Content-Type": "application/json"}
                if authorized:
                    headers["Authorization"] = "Bearer " + token
                conn.request("POST", "/v1/desktop", json.dumps(dict(op=op, **data)), headers)
                reply = conn.getresponse()
                assert reply.status == expected, (op, reply.status)
                if expected == 200:
                    return json.load(reply)
            finally:
                conn.close()

        try:
            for _ in range(100):
                assert child.poll() is None
                try:
                    request("status")
                    break
                except ConnectionRefusedError:
                    time.sleep(.05)
            else:
                raise AssertionError("desktop host did not start")
            yield request
        finally:
            child.terminate()
            child.wait(timeout=5)


def exercise():
    with fixture() as (events, key):
        with service() as request:
            assert not request("status")["enabled"]
            request("status", expected=401, authorized=False)
            request("frame", expected=403, max_width=480, quality=70)
            request("key", expected=403, key="enter")
        with service(control=False) as request:
            assert request("status") == dict(type="status", enabled=True, control=False, platform="Linux X11")
            reply = request("frame", max_width=480, quality=70)
            assert reply["type"] == "frame" and (reply["width"], reply["height"]) == SIZE
            image = Image.open(io.BytesIO(base64.b64decode(reply["jpeg"], validate=True)))
            assert image.size == (480, 300) and image.format == "JPEG"
            pixel = image.getpixel((100, 100))
            assert all(abs(a - b) < 5 for a, b in zip(pixel, (34, 170, 102))), pixel
            request("frame", expected=400, max_width=0, quality=70)
            request("frame", expected=400, max_width=480, quality=100)
            request("text", expected=403, text="Hi")
            assert events() == []
        with service(control=True) as request:
            assert request("status")["control"]
            click = dict(width=960, height=600, x=300, y=410, button=1)
            for invalid in ({"width": 900}, {"x": 960}, {"y": 600}, {"button": 99}):
                request("click", expected=400, **(click | invalid))
            request("text", expected=400, text="mixed\n")
            request("text", expected=400, text="a" * 257)
            assert events() == []
            assert request("click", **click) == {"type": "ok"}
            clicks = events()
            assert [e[:4] for e in clicks if e[0] in (4, 5)] == [(4, 1, 300, 410), (5, 1, 300, 410)], clicks
            right = click | {"button": 3}
            request("click", **right)
            right_events = events()
            assert [e[:2] for e in right_events if e[0] in (4, 5)] == [(4, 3), (5, 3)], right_events
            request("wheel", x=320, y=420, delta=120, width=960, height=600)
            wheel = events()
            assert [e[:2] for e in wheel if e[0] in (4, 5)] == [(4, 4), (5, 4)], wheel
            request("wheel", x=320, y=420, delta=-120, width=960, height=600)
            wheel = events()
            assert [e[:2] for e in wheel if e[0] in (4, 5)] == [(4, 5), (5, 5)], wheel
            drag = dict(x=90, y=100, to_x=400, to_y=350, button=1, width=960, height=600)
            for invalid in ({"to_x": 960}, {"to_y": 600}, {"button": 2}, {"width": 959}):
                request("drag", expected=400, **(drag | invalid))
            request("drag", **drag)
            dragged = events()
            assert [e[0] for e in dragged if e[0] in (4, 5)] == [4, 5], dragged
            assert [e[2:4] for e in dragged if e[0] == 6][-2:] == [(90, 100), (400, 350)], dragged
            for invalid in ({"delta": 0}, {"delta": 1201}, {"x": 960}):
                request("wheel", expected=400,
                        **(dict(x=300, y=400, delta=120, width=960, height=600) | invalid))
            assert events() == []
            request("text", text="aB!")
            request("key", key="enter")
            typed = [(code, state & 1) for kind, code, _, _, state in events()
                     if kind == 2 and code != key(0xFFE1)]
            assert typed == [(key(ord("a")), 0), (key(ord("b")), 1),
                             (key(ord("1")), 1), (key(0xFF0D), 0)], typed
            request("shortcut", modifiers=["control"], key={"character": "c"})
            shortcut = events()
            assert [(e[0], e[1]) for e in shortcut if e[0] in (2, 3)] == [
                (2, key(0xFFE3)), (2, key(ord("c"))),
                (3, key(ord("c"))), (3, key(0xFFE3)),
            ], shortcut
            request("shortcut", expected=400,
                    modifiers=["control", "control"], key={"character": "c"})
    print("Private desktop checks passed: authentication, policy, image, pointer and keyboard.")


if __name__ == "__main__":
    subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 960x600x24 -nolisten tcp",
                    sys.executable, "-c", "import remote_desktop; remote_desktop.exercise()"],
                   cwd=ROOT / "tests", check=True)

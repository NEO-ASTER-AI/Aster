#!/usr/bin/env python3
"""Verify single-binary Desktop embedded host out-of-box startup and shutdown.

Usage (inside Xvfb):
  xvfb-run -a -s '-screen 0 1280x860x24' python3 tests/embedded_release_smoke.py \
      --bin-dir target/release --out target/embedded-smoke
"""
import argparse
import http.client
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

from PIL import ImageGrab


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--bin-dir", default="target/release")
    ap.add_argument("--out", default="target/embedded-smoke")
    args = ap.parse_args()
    bin_dir = Path(args.bin_dir).resolve()
    out = Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)

    with tempfile.TemporaryDirectory(prefix="aster-embedded-smoke-") as tmp:
        base = Path(tmp)
        data_dir = base / "host-data"
        env = dict(os.environ)
        # Deliberately unset client-mode and auth overrides: single-binary out-of-box mode.
        for k in ("ASTER_URL", "ASTER_TOKEN", "ASTER_CA", "ASTER_IDENTITY", "ASTER_SETTINGS", "WAYLAND_DISPLAY", "WAYLAND_SOCKET"):
            env.pop(k, None)
        env["ASTER_DATA_DIR"] = str(data_dir)
        env["ASTER_SETTINGS"] = str(base / "prefs.toml")
        env["XDG_SESSION_TYPE"] = "x11"
        # Include common user CLI install locations for PATH discovery of pi / codex.
        extra_bins = [
            str(Path.home() / ".local" / "bin"),
            "/root/.local/share/mise/installs/node/26/bin",
        ]
        env["PATH"] = ":".join(p for p in extra_bins if Path(p).is_dir()) + ":" + env.get("PATH", "/usr/bin:/bin")

        log = open(base / "desktop.log", "w")
        proc = subprocess.Popen([str(bin_dir / "aster-desktop")], cwd=base, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        addr = None
        token = None
        try:
            deadline = time.time() + 30
            host_toml = data_dir / "host.toml"
            host_token = data_dir / "host.token"
            while time.time() < deadline:
                assert proc.poll() is None, "embedded desktop exited before ready"
                if host_toml.is_file() and host_token.is_file():
                    for line in host_toml.read_text().splitlines():
                        if line.strip().startswith("listen"):
                            addr = line.split("=", 1)[1].strip().strip('"')
                    token = host_token.read_text().strip()
                    try:
                        conn = http.client.HTTPConnection(addr, timeout=2)
                        conn.request("GET", "/healthz")
                        r = conn.getresponse()
                        r.read()
                        if r.status == 200:
                            conn.close()
                            break
                        conn.close()
                    except Exception:
                        pass
                time.sleep(0.25)
            assert addr and token, "embedded host.toml/host.token or /healthz not ready"

            # Verify Unix permission hygiene on token.
            mode = host_token.stat().st_mode & 0o777
            assert mode == 0o600, f"host.token mode {oct(mode)} expected 0600"

            conn = http.client.HTTPConnection(addr, timeout=8)
            conn.request("POST", "/v1/call", json.dumps({"method": "status"}), {
                "Content-Type": "application/json", "Authorization": "Bearer " + token,
            })
            r = conn.getresponse()
            body = json.loads(r.read().decode())
            conn.close()
            assert r.status == 200, body
            status = body["data"]
            agents = status.get("agents") or []
            print("embedded address:", addr, "discovered agents:", agents, flush=True)

            # Wait for window mapping and capture screenshot.
            time.sleep(2.5)
            frame = ImageGrab.grab(bbox=(0, 0, 1240, 820), xdisplay=env["DISPLAY"])
            frame.save(out / "embedded-home.png")
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
            log.close()

        # After Desktop process exits, the embedded host port must stop serving.
        offline = False
        for _ in range(30):
            try:
                c = http.client.HTTPConnection(addr, timeout=1)
                c.request("GET", "/healthz")
                rr = c.getresponse()
                rr.read()
                c.close()
            except Exception:
                offline = True
                break
            time.sleep(0.2)
        assert offline, "embedded host still serving after Desktop exit"

        (out / "embedded-result.json").write_text(json.dumps({
            "ok": True,
            "agents": agents,
            "offline_after_exit": True,
            "token_mode": oct(mode),
        }, ensure_ascii=False, indent=2))
    print(f"EMBEDDED_RELEASE_SMOKE_OK agents={agents}", flush=True)


if __name__ == "__main__":
    main()

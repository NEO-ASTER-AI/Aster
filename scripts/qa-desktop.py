#!/usr/bin/env python3
"""Run Aster's real-window Linux Desktop scenarios sequentially with logs and summaries.

Usage:
  python3 scripts/qa-desktop.py --list
  python3 scripts/qa-desktop.py --only 'projects|stash'
  PROFILE=release python3 scripts/qa-desktop.py --timeout 300

Each scenario runs in its own Xvfb and temporary fixture directory. The browser
scenario runs as an unprivileged uid in /var/tmp (disk-backed) so Chromium keeps
its sandbox and tmpfs memory is not consumed by binary copies.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]

# (name, arguments, run_as_nobody)
SCENARIOS = [
    ("projects", ["--projects"], False),
    ("first-memory", ["--first-memory"], False),
    ("git-push", ["--git-push"], False),
    ("overview-actions", ["--overview-actions", "--batch-archive"], False),
    ("stash", ["--stash"], False),
    ("stash-draft-shortcut", ["--stash", "--draft-shortcut"], False),
    ("side-command", ["--side-command"], False),
    ("side-rebind", ["--side-rebind"], False),
    ("terminal", ["--terminal"], False),
    ("context", ["--context"], False),
    ("studio", ["--studio"], False),
    ("tools", ["--tools"], False),
    ("board", ["--board"], False),
    ("board-direct-answer", ["--board", "--direct-answer"], False),
    ("inbox-actions", ["--inbox-actions"], False),
    ("inbox-later", ["--inbox-later"], False),
    ("agents", ["--agents"], False),
    ("harness", ["--harness"], False),
    ("providers", ["--providers"], False),
    ("steer", ["--steer"], False),
    ("questions", ["--questions"], False),
    ("progress", ["--progress"], False),
    ("workbench-keyboard", ["--workbench", "--keyboard-parity"], False),
    ("plugins", ["--plugins"], False),
    ("shelf", ["--shelf"], False),
    ("files", ["--files"], False),
    ("access", ["--access"], False),
    ("models", ["--models"], False),
    ("browser-nonroot", ["--browser"], True),
    ("studio-ssh", ["--studio", "--ssh"], False),
]


def run_non_root(name, args, profile, python_bin, timeout, log_path, bin_dir):
    parent = Path("/var/tmp") if Path("/var/tmp").is_dir() else Path("/tmp")
    with tempfile.TemporaryDirectory(prefix=f"aster-qa-{name}-", dir=parent) as tmp:
        d = Path(tmp)
        files = [
            "README.md",
            "Cargo.toml",
            "rust-toolchain.toml",
            f"target/{profile}/aster-desktop",
            f"target/{profile}/aster-server",
        ]
        for py in (ROOT / "tests").glob("*.py"):
            files.append(f"tests/{py.name}")
        for rel in files:
            dst = d / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(ROOT / rel, dst)
        os.chown(d, 65534, 65534)
        for sub in ("tests", "target", f"target/{profile}"):
            os.chown(d / sub, 65534, 65534)
        for rel in files:
            os.chown(d / rel, 65534, 65534)
        shots_dir = d / "target/screens"
        shots_dir.mkdir(exist_ok=True)
        os.chown(shots_dir, 65534, 65534)
        env = {
            "HOME": str(d),
            "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
            "LC_ALL": "C.UTF-8",
            "LANG": "C.UTF-8",
            "PROFILE": profile,
            "ASTER_BIN_DIR": str(d / "target" / profile),
            "XDG_SESSION_TYPE": "x11",
        }
        cmd = [
            "xvfb-run",
            "-a",
            "-s",
            "-screen 0 1440x960x24",
            python_bin,
            "-u",
            "tests/desktop.py",
            *args,
        ]
        started = time.monotonic()
        try:
            with log_path.open("wb") as log:
                proc = subprocess.Popen(
                    cmd,
                    cwd=d,
                    env=env,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                    user=65534,
                    group=65534,
                    extra_groups=[],
                )
                try:
                    rc = proc.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    try:
                        os.killpg(proc.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    proc.wait(timeout=10)
                    rc = -9
            out = log_path.read_text(errors="replace")
            return rc, time.monotonic() - started, out
        finally:
            for png in shots_dir.glob("*.png") if shots_dir.exists() else []:
                if png.is_file() and not png.is_symlink():
                    shutil.copyfile(png, ROOT / "target/screens" / png.name)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", default=os.environ.get("PROFILE", "debug"))
    parser.add_argument("--only", help="Regex matched against scenario names")
    parser.add_argument("--exclude", help="Regex excluded from scenario names")
    parser.add_argument("--timeout", type=int, default=300, help="Seconds per scenario")
    parser.add_argument("--python", default="/usr/bin/python3")
    parser.add_argument("--ssh", action="store_true", help="Include studio-ssh scenario")
    parser.add_argument("--bin-dir", default=os.environ.get("ASTER_BIN_DIR"), help="Directory containing aster-server and aster-desktop")
    parser.add_argument("--list", action="store_true")
    args = parser.parse_args()

    if args.profile not in ("debug", "release"):
        parser.error("--profile must be debug or release")
    selected = []
    for name, argv, non_root in SCENARIOS:
        if name == "studio-ssh" and not (args.ssh or (args.only and re.search(args.only, name))):
            continue
        if args.only and not re.search(args.only, name):
            continue
        if args.exclude and re.search(args.exclude, name):
            continue
        selected.append((name, argv, non_root))
    if args.list:
        for name, argv, non_root in selected:
            tag = " (non-root)" if non_root else ""
            print(f"{name:24} {' '.join(argv)}{tag}")
        return 0
    if not selected:
        print("No scenarios matched", file=sys.stderr)
        return 2

    bin_dir = Path(args.bin_dir) if args.bin_dir else (ROOT / "target" / args.profile)
    for binary in ("aster-desktop", "aster-server"):
        path = bin_dir / binary
        if not path.is_file():
            print(
                f"Missing {path}; run cargo build -p aster-server -p aster-desktop first.",
                file=sys.stderr,
            )
            return 2

    logs = ROOT / "target/qa-logs"
    logs.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ, PROFILE=args.profile, ASTER_BIN_DIR=str(bin_dir))
    results = []
    print(f"Running {len(selected)} scenarios (profile={args.profile})", flush=True)
    for index, (name, argv, non_root) in enumerate(selected, 1):
        slug = f"{index:02d}-{name}"
        log_path = logs / f"{slug}.log"
        print(f"[{index}/{len(selected)}] {name} ...", flush=True)
        if non_root and hasattr(os, "geteuid") and os.geteuid() == 0:
            rc, elapsed, out = run_non_root(
                name, argv, args.profile, args.python, args.timeout, log_path, bin_dir
            )
        else:
            cmd = [
                "xvfb-run",
                "-a",
                "-s",
                "-screen 0 1440x960x24",
                args.python,
                "-u",
                "tests/desktop.py",
                *argv,
            ]
            started = time.monotonic()
            with log_path.open("wb") as log:
                proc = subprocess.Popen(
                    cmd,
                    cwd=ROOT,
                    env=env,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    start_new_session=True,
                )
                try:
                    rc = proc.wait(timeout=args.timeout)
                except subprocess.TimeoutExpired:
                    try:
                        os.killpg(proc.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    proc.wait(timeout=10)
                    rc = -9
            elapsed = time.monotonic() - started
            out = log_path.read_text(errors="replace")
        passes = [line for line in out.splitlines() if line.startswith("PASS:")]
        ok = rc == 0
        results.append(
            {
                "name": name,
                "args": argv,
                "ok": ok,
                "returncode": rc,
                "elapsed_s": round(elapsed, 2),
                "pass_markers": passes,
                "log": str(log_path.relative_to(ROOT)),
            }
        )
        state = "PASS" if ok else f"FAIL(rc={rc})"
        print(f"  -> {state} in {elapsed:.1f}s ({len(passes)} PASS markers)", flush=True)

    summary = {
        "profile": args.profile,
        "total": len(results),
        "passed": sum(1 for r in results if r["ok"]),
        "failed": sum(1 for r in results if not r["ok"]),
        "scenarios": results,
    }
    (logs / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2))
    print(
        f"\nSummary: {summary['passed']}/{summary['total']} passed; "
        f"{summary['failed']} failed. Details: {logs / 'summary.json'}",
        flush=True,
    )
    for r in results:
        if not r["ok"]:
            log_file = ROOT / r["log"]
            lines = log_file.read_text(errors="replace").splitlines()
            print(f"\n--- FAILED {r['name']} (tail of {r['log']}) ---", flush=True)
            print("\n".join(lines[-30:]), flush=True)
    return 0 if summary["failed"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())

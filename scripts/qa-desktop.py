#!/usr/bin/env python3
"""Run Aster's real-window Linux Desktop scenarios with isolation, logs and summaries.

Usage:
  python3 scripts/qa-desktop.py --list
  python3 scripts/qa-desktop.py --only 'projects|stash' --jobs 4
  python3 scripts/qa-desktop.py --bin-dir /path/to/target/debug

Each scenario runs in its own Xvfb and isolated staging directory on /var/tmp
(disk-backed, so tmpfs RAM is never consumed by binary or fixture copies).
Screenshots are archived per scenario under target/qa-screens/<name>/.
"""
import argparse
import concurrent.futures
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


def run_one(index, total, name, argv, non_root, profile, python_bin, timeout, bin_dir, log_path):
    base = Path("/var/tmp") if Path("/var/tmp").is_dir() else Path("/tmp")
    log_path.parent.mkdir(parents=True, exist_ok=True)
    shots_out = ROOT / "target" / "qa-screens" / name
    if shots_out.exists():
        shutil.rmtree(shots_out, ignore_errors=True)
    started = time.monotonic()
    rc = 1
    with tempfile.TemporaryDirectory(prefix=f"aster-qa-{name}-", dir=base, ignore_cleanup_errors=True) as tmp:
        stage = Path(tmp)
        (stage / "target").mkdir(parents=True, exist_ok=True)
        (stage / "tests").mkdir(exist_ok=True)
        for rel in ("README.md", "Cargo.toml", "rust-toolchain.toml"):
            src = ROOT / rel
            if src.is_file():
                shutil.copy2(src, stage / rel)
        for py in (ROOT / "tests").glob("*.py"):
            shutil.copy2(py, stage / "tests" / py.name)

        env = dict(os.environ)
        for key in ("WAYLAND_DISPLAY", "WAYLAND_SOCKET", "XAUTHORITY"):
            env.pop(key, None)
        env.update({
            "HOME": str(stage / "home"),
            "LC_ALL": "C.UTF-8",
            "LANG": "C.UTF-8",
            "PROFILE": profile,
            "ASTER_BIN_DIR": str(bin_dir),
            "XDG_SESSION_TYPE": "x11",
        })
        (stage / "home").mkdir(exist_ok=True)
        run_as_nobody = non_root and hasattr(os, "geteuid") and os.geteuid() == 0
        if run_as_nobody:
            for p in (stage, stage / "target", stage / "tests", stage / "home"):
                os.chown(p, 65534, 65534)
            for sub in stage.iterdir():
                os.chown(sub, 65534, 65534)
            for sub in (stage / "tests").iterdir():
                os.chown(sub, 65534, 65534)
            (stage / "target" / "screens").mkdir(exist_ok=True)
            os.chown(stage / "target" / "screens", 65534, 65534)

        cmd = [
            "xvfb-run", "-a", "-s", "-screen 0 1440x960x24",
            python_bin, "-u", str(stage / "tests" / "desktop.py"), *argv,
        ]
        proc = subprocess.Popen(
            cmd,
            cwd=stage,
            env=env,
            stdout=open(log_path, "wb"),
            stderr=subprocess.STDOUT,
            start_new_session=True,
            user=65534 if run_as_nobody else None,
            group=65534 if run_as_nobody else None,
            extra_groups=[] if run_as_nobody else None,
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
        shots_dir = stage / "target" / "screens"
        if shots_dir.is_dir():
            shots_out.mkdir(parents=True, exist_ok=True)
            for png in shots_dir.glob("*.png"):
                if png.is_file():
                    shutil.copy2(png, shots_out / png.name)
        # The scenario exits while its server, window and display may still be
        # writing. Stop the whole session before the staging directory is
        # removed, otherwise a late writer makes cleanup fail with ENOTEMPTY.
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass
        time.sleep(0.2)

    elapsed = time.monotonic() - started
    out = log_path.read_text(errors="replace")
    passes = [line for line in out.splitlines() if line.startswith("PASS:")]
    result = {
        "index": index,
        "name": name,
        "args": argv,
        "ok": rc == 0,
        "returncode": rc,
        "elapsed_s": round(elapsed, 2),
        "pass_markers": passes,
        "log": str(log_path.relative_to(ROOT)),
    }
    state = "PASS" if rc == 0 else f"FAIL(rc={rc})"
    print(f"  -> [{index}/{total}] {name}: {state} in {elapsed:.1f}s ({len(passes)} PASS markers)", flush=True)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", default=os.environ.get("PROFILE", "debug"))
    parser.add_argument("--only", help="Regex matched against scenario names")
    parser.add_argument("--exclude", help="Regex excluded from scenario names")
    parser.add_argument("--timeout", type=int, default=240, help="Seconds per scenario")
    parser.add_argument("--jobs", type=int, default=1, help="Parallel scenarios")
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

    bin_dir = Path(args.bin_dir or (ROOT / "target" / args.profile)).resolve()
    for binary in ("aster-desktop", "aster-server"):
        path = bin_dir / binary
        if not path.is_file():
            print(f"Missing {path}; build aster-server and aster-desktop first.", file=sys.stderr)
            return 2

    logs = ROOT / "target" / "qa-logs"
    logs.mkdir(parents=True, exist_ok=True)
    total = len(selected)
    jobs = max(1, args.jobs)
    print(f"Running {total} scenarios (profile={args.profile}, jobs={jobs}, bin={bin_dir})", flush=True)
    indexed_results = []
    if jobs == 1:
        for index, (name, argv, non_root) in enumerate(selected, 1):
            print(f"[{index}/{total}] {name} ...", flush=True)
            log_path = logs / f"{index:02d}-{name}.log"
            indexed_results.append(run_one(index, total, name, argv, non_root, args.profile, args.python, args.timeout, bin_dir, log_path))
    else:
        with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
            futures = []
            for index, (name, argv, non_root) in enumerate(selected, 1):
                log_path = logs / f"{index:02d}-{name}.log"
                futures.append(pool.submit(run_one, index, total, name, argv, non_root, args.profile, args.python, args.timeout, bin_dir, log_path))
            for fut in concurrent.futures.as_completed(futures):
                indexed_results.append(fut.result())
    indexed_results.sort(key=lambda r: r["index"])
    results = [{k: v for k, v in r.items() if k != "index"} for r in indexed_results]

    summary = {
        "profile": args.profile,
        "total": len(results),
        "passed": sum(1 for r in results if r["ok"]),
        "failed": sum(1 for r in results if not r["ok"]),
        "scenarios": results,
    }
    (logs / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2))
    print(f"\nSummary: {summary['passed']}/{summary['total']} passed; {summary['failed']} failed.", flush=True)
    for r in results:
        if not r["ok"]:
            lines = (ROOT / r["log"]).read_text(errors="replace").splitlines()
            print(f"\n--- FAILED {r['name']} ---", flush=True)
            print("\n".join(lines[-12:]), flush=True)
    return 0 if summary["failed"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Check that an APK and AAB are completely signed with the intended certificate."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]


def build_tool(name):
    if os.environ.get(name.upper()):
        return os.environ[name.upper()]
    program = shutil.which(name)
    if program:
        return program
    base = os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT")
    if base:
        versions = [p for p in (Path(base) / "build-tools").glob(f"*/{name}")
                    if re.fullmatch(r"\d+\.\d+\.\d+", p.parent.name)]
        if versions:
            return max(versions, key=lambda p: tuple(map(int, p.parent.name.split("."))))
    raise FileNotFoundError(f"Set {name.upper()} or provide Android build-tools")


def verify_apk(apk, quiet=False):
    result = subprocess.check_output([build_tool("apksigner"), "verify", "--verbose", "--print-certs", apk],
                                     stderr=subprocess.PIPE if quiet else None, text=True, env={**os.environ, "LC_ALL": "C"})
    certs = re.findall(r"^Signer #\d+ certificate SHA-256 digest: ([a-fA-F0-9]{64})$", result, re.M)
    if len(certs) != 1 or not re.search(r"^Verified using v[23](?:\.1)? scheme .*: true$", result, re.M):
        raise ValueError("Expected one APK signer and a v2 or v3 signature")
    return certs[0].lower()


def verify_bundle(bundle, certificate, negative=False):
    result = subprocess.run(["java", ROOT / "scripts/VerifyBundle.java", bundle, certificate],
                            capture_output=negative, text=True)
    if negative:
        if result.returncode == 0 or "SecurityException" not in result.stderr:
            raise ValueError("AAB negative test did not report a signature failure")
    else:
        result.check_returncode()


def verify(apk, bundle, expected, test):
    actual = verify_apk(apk)
    if actual != expected.replace(":", "").lower():
        raise ValueError("Unexpected APK certificate")
    verify_bundle(bundle, actual)
    if test:
        with tempfile.TemporaryDirectory(dir=apk.parent) as work:
            # The bundle verifier must also reject newly added unsigned files.
            extra = Path(work) / "unsigned-entry.aab"
            shutil.copyfile(bundle, extra)
            with ZipFile(extra, "a") as archive:
                archive.writestr("base/assets/extra.txt", b"unsigned")
            verify_bundle(extra, actual, negative=True)
            verify_bundle(bundle, "00" * 32, negative=True)
            modified = Path(work) / "damaged.apk"
            shutil.copyfile(apk, modified)
            with ZipFile(modified, "a") as archive:
                archive.writestr("assets/extra.txt", b"unsigned")
            try:
                verify_apk(modified, quiet=True)
            except (subprocess.CalledProcessError, ValueError):
                pass
            else:
                raise ValueError("Accepted a changed APK")
            print("PASS: APK and AAB changes and unrelated signer rejected")
    print("PASS: APK and AAB match the expected SHA-256 certificate", actual)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk", type=Path)
    parser.add_argument("bundle", type=Path)
    parser.add_argument("certificate_sha256")
    parser.add_argument("--negative-tests", action="store_true")
    args = parser.parse_args()
    verify(args.apk, args.bundle, args.certificate_sha256, args.negative_tests)


if __name__ == "__main__":
    main()

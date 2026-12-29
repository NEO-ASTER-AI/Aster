#!/usr/bin/env python3
"""Build and verify local signed Aster desktop packages. Python 3.11+ required."""
import argparse
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shutil
import subprocess
import tempfile
import tomllib
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
PACKAGER = "cargo-packager"
TARGETS = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin",
           "windows": "x86_64-pc-windows-msvc"}


def config_for(platform_name, identity, timestamp):
    data = tomllib.loads((ROOT / "Packager.toml").read_text())
    version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
    if data["version"] != version:
        raise ValueError("Update Packager.toml to match the workspace")
    if platform_name == "Darwin":
        if not re.fullmatch(r"Developer ID Application: [^\r\n]+ \([A-Z0-9]{10}\)", identity):
            raise ValueError("Expected a Developer ID Application signing identity with team ID")
        data["macos"]["signingIdentity"] = identity
    elif platform_name == "Windows":
        if not re.fullmatch("[A-Fa-f0-9]{40}", identity):
            raise ValueError("Expected Windows certificate store thumbprint")
        server = urlsplit(timestamp or "")
        if server.scheme not in ("https", "http") or not server.hostname or server.username or server.password:
            raise ValueError("An RFC 3161 timestamp server is required")
        data["windows"] = {"certificateThumbprint": identity, "digestAlgorithm": "sha256",
                           "timestampUrl": timestamp, "tsp": True, "allowDowngrades": False}
    else:
        raise ValueError("Signing requires Windows or macOS")
    return data


def apple_check(app, dmg, architecture, cfg, profile):
    with (app / "Contents/Info.plist").open("rb") as source:
        info = plistlib.load(source)
    if info["CFBundleIdentifier"] != cfg["identifier"] or info["CFBundleShortVersionString"] != cfg["version"]:
        raise ValueError("Unexpected application metadata")
    subprocess.run(["lipo", app / "Contents/MacOS" / info["CFBundleExecutable"],
                    "-verify_arch", architecture], check=True)
    identity = cfg["macos"]["signingIdentity"]
    for path in (app, dmg):
        subprocess.run(["codesign", "--verify", "--strict", "--verbose=2", path], check=True)
        details = subprocess.check_output(["codesign", "-dv", "--verbose=4", path],
                                          stderr=subprocess.STDOUT, text=True)
        if ("Authority=" + identity) not in details.splitlines() or "Timestamp=" not in details:
            raise ValueError("Unexpected macOS signature or missing timestamp")
        if path == app and "(runtime)" not in details:
            raise ValueError("Hardened Runtime missing")
    if profile:
        # cargo-packager submits and staples the app before creating the disk image.
        subprocess.run(["xcrun", "stapler", "validate", app], check=True)
        status = subprocess.check_output(["xcrun", "notarytool", "submit", dmg, "--wait",
                                          "--keychain-profile", profile, "--output-format", "json"])
        if json.loads(status)["status"] != "Accepted":
            raise RuntimeError("Apple did not accept the disk image")
        subprocess.run(["xcrun", "stapler", "staple", dmg], check=True)
        subprocess.run(["xcrun", "stapler", "validate", dmg], check=True)
        subprocess.run(["spctl", "--assess", "--type", "execute", app], check=True)
        subprocess.run(["spctl", "--assess", "--type", "open", "--context", "context:primary-signature",
                        dmg], check=True)


def windows_check(paths, identity):
    query = """
    $ErrorActionPreference = 'Stop'
    $item = Get-AuthenticodeSignature -LiteralPath $env:ASTER_VERIFY_PATH
    if ($item.Status -ne 'Valid' -or $item.SignerCertificate.Thumbprint -ne $env:ASTER_EXPECTED_CERT -or
        $null -eq $item.TimeStamperCertificate) { throw 'Missing or unexpected Authenticode signature' }
    """
    for path in paths:
        subprocess.run(["powershell.exe", "-NonInteractive", "-NoProfile", "-Command", query],
                       env={**os.environ, "ASTER_VERIFY_PATH": str(path), "ASTER_EXPECTED_CERT": identity},
                       check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--identity", required=True, help="Developer ID Application name or Windows thumbprint")
    parser.add_argument("--timestamp", help="Windows RFC 3161 endpoint")
    parser.add_argument("--arch", choices=("arm64", "x86_64"))
    parser.add_argument("--notarize", metavar="KEYCHAIN_PROFILE",
                        help="Explicitly submit the APP and DMG to Apple for notarization")
    parser.add_argument("--out", type=Path, required=True, help="A new release directory")
    args = parser.parse_args()
    system = platform.system()
    config = config_for(system, args.identity, args.timestamp)
    mac = system == "Darwin"
    if not mac and (args.arch or args.notarize):
        parser.error("--arch and --notarize apply only to macOS")
    if subprocess.check_output([PACKAGER, "--version"], text=True).strip() != "cargo-packager 0.11.8":
        raise RuntimeError("Use cargo-packager 0.11.8")
    target = TARGETS[(args.arch or platform.machine()) if mac else "windows"]
    out = args.out.resolve()
    out.parent.mkdir(parents=True, exist_ok=True)
    if out.exists():
        raise FileExistsError(out)
    env = {key: value for key, value in os.environ.items()
           if not key.startswith(("APPLE_", "CARGO_PACKAGER_SIGN_"))}
    if args.notarize:
        env["APPLE_KEYCHAIN_PROFILE"] = args.notarize
    subprocess.run(["cargo", "build", "--release", "--locked", "-p", "aster-desktop",
                    "--target", target, "--target-dir", ROOT / "target"], cwd=ROOT, env=env, check=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as directory:
        stage = Path(directory)
        packages = stage / "packages"
        name = "aster-desktop" if mac else "aster-desktop.exe"
        # Sign only a staged copy, leaving Cargo's build cache untouched.
        binary = stage / name
        shutil.copy2(ROOT / "target" / target / "release" / name, binary)
        config.update(binariesDir=str(stage), outDir=str(packages))
        subprocess.run([PACKAGER, "--config", json.dumps(config), "--target", target, "--formats",
                        "app,dmg" if mac else "nsis,wix"], cwd=ROOT, env=env, check=True)
        if mac:
            app, = packages.glob("*.app")
            dmg, = packages.glob("*.dmg")
            apple_check(app, dmg, args.arch or platform.machine(), config, args.notarize)
            results = [app, dmg]
        else:
            msi, = packages.glob("*.msi")
            exe, = packages.glob("*.exe")
            windows_check([binary, exe, msi], args.identity)
            results = [binary, exe, msi]
        verified = stage / "verified"
        verified.mkdir()
        for path in results:
            path.rename(verified / path.name)
        verified.rename(out)
    print("Verified packages in", out)


if __name__ == "__main__":
    main()

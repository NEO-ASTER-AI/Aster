#!/usr/bin/env python3
"""Offline desktop metadata guards used before native signing."""
from pathlib import Path
import sys
import tomllib
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "scripts"))
from desktop_sign import config_for


class PackageConfig(unittest.TestCase):
    def test_desktop_package_embeds_the_host_without_a_second_executable(self):
        root = Path(__file__).resolve().parents[1]
        package = tomllib.loads((root / "Packager.toml").read_text())
        desktop = tomllib.loads((root / "apps/desktop/Cargo.toml").read_text())
        self.assertEqual(
            package["binaries"], [{"path": "aster-desktop", "main": True}]
        )
        self.assertIn("aster-server", desktop["dependencies"])

    def test_mac(self):
        identity = "Developer ID Application: Aster QA (1234567890)"
        mac = config_for("Darwin", identity, None)
        self.assertEqual(mac["macos"]["signingIdentity"], identity)
        self.assertEqual(mac["macos"]["minimumSystemVersion"], "13.0")
        self.assertNotIn("notarizationCredentials", mac["macos"])
        for wrong in ("-", "Apple Development: Aster (1234567890)", identity + "\n"):
            with self.assertRaises(ValueError):
                config_for("Darwin", wrong, None)

    def test_windows(self):
        config = config_for("Windows", "A" * 40, "https://tsa.invalid")
        self.assertEqual(config["windows"]["digestAlgorithm"], "sha256")
        self.assertTrue(config["windows"]["tsp"])
        self.assertIn(config["nsis"]["installerIcon"], config["icons"])
        self.assertTrue(config["nsis"]["installerIcon"].endswith(".ico"))
        self.assertFalse(config["windows"]["allowDowngrades"])
        for endpoint in ("file:///tmp", "https://user@example.org", "", None):
            with self.assertRaises(ValueError):
                config_for("Windows", "A" * 40, endpoint)
        with self.assertRaises(ValueError):
            config_for("Windows", "wrong", "https://tsa.invalid")


if __name__ == "__main__":
    unittest.main()

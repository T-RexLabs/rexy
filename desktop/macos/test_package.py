"""Offline checks for the macOS distribution gates. No Apple submissions."""

import os
from pathlib import Path
import plistlib
import tempfile
import unittest
from unittest.mock import patch

import package


class PackagingTests(unittest.TestCase):
    def test_upgrade_requires_same_product_and_monotonic_versions(self):
        with tempfile.TemporaryDirectory() as root:
            app = Path(root) / "Old Rexy.app"
            info = app / "Contents/Info.plist"
            info.parent.mkdir(parents=True)
            data = dict(CFBundleIdentifier=package.IDENTIFIER, CFBundleExecutable="RexyDesktop",
                        CFBundleVersion="9", CFBundleShortVersionString="1.9.0")
            info.write_bytes(plistlib.dumps(data))
            package.check_upgrade(app, ("1.10.0", 10))
            for current in [("1.8.9", 10), ("1.9.0", 9), ("2.0.0", 8)]:
                with self.assertRaises(ValueError):
                    package.check_upgrade(app, current)
            data["CFBundleIdentifier"] += ".other"
            info.write_bytes(plistlib.dumps(data))
            with self.assertRaises(ValueError):
                package.check_upgrade(app, ("1.10.0", 10))

    @patch.dict(os.environ, {}, clear=True)
    def test_no_signing_fallback_or_implicit_upload(self):
        with self.assertRaises(ValueError):
            package.signing(True)
        os.environ["REXY_DESKTOP_NOTARY_PROFILE"] = "test"
        os.environ["REXY_DESKTOP_SIGN_IDENTITY"] = "Apple Development: Test"
        with self.assertRaises(ValueError):
            package.signing(True)
        os.environ["REXY_DESKTOP_SIGN_IDENTITY"] = "Developer ID Application: Test"
        with patch.object(package, "output", return_value="0 valid identities found"):
            with self.assertRaises(ValueError):
                package.signing(True)
        self.assertEqual(package.signing(False), ("-", None))

    def test_notary_rejection_prevents_stapling(self):
        with patch.object(package, "archive"), patch.object(package, "run") as run:
            with patch.object(package, "output", return_value='{"status":"Invalid","id":"test"}'):
                with self.assertRaisesRegex(ValueError, "Notarization failed"):
                    package.notarize(Path("Rexy.app"), Path("."), "test")
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()

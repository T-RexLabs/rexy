"""Check build storage and guest installation in disposable directories."""

import fcntl
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class BuildStorage(unittest.TestCase):
    def setUp(self):
        fixture = tempfile.TemporaryDirectory()
        self.addCleanup(fixture.cleanup)
        self.root = Path(fixture.name)
        (self.root / "scripts").mkdir()
        shutil.copy(ROOT / "Makefile", self.root)
        shutil.copy(ROOT / "scripts/build-storage.py", self.root / "scripts")
        self.debug = self.root / "target/debug"
        self.debug.mkdir(parents=True)
        (self.debug.parent / "CACHEDIR.TAG").write_text(
            "Signature: 8a477f597d28d172789f06886806bc55\n"
        )
        self.lock = self.debug / ".cargo-lock"
        self.lock.touch()
        self.cache = self.debug / "deps"
        self.cache.mkdir()
        self.image = self.debug / "rexy-macos-dev-sandbox/initramfs"
        self.image.parent.mkdir()
        self.image.write_bytes(b"keep")

    def make(self, *args, succeeds=True):
        result = subprocess.run(
            ["make", "CARGO_TARGET_DIR=target", *args], cwd=self.root,
            capture_output=True, text=True,
        )
        self.assertEqual(result.returncode == 0, succeeds, result.stderr)
        return result.stdout

    def test_only_marked_directories_are_removed(self):
        binary = self.debug / "rexy"
        binary.write_bytes(b"keep")
        evidence = self.root / "build/releases"
        evidence.mkdir(parents=True)
        self.assertIn("target/debug/deps  [clean-cache]", self.make("storage"))
        self.assertTrue(self.cache.exists())
        self.make("clean-cache")
        self.make("clean-cache")
        self.assertFalse(self.cache.exists())
        self.assertEqual(self.image.read_bytes(), b"keep")
        self.assertEqual(binary.read_bytes(), b"keep")
        self.assertTrue(evidence.exists())
        self.assertTrue(self.lock.exists())

    def test_busy_install_prevents_partial_cleanup(self):
        compact = self.root / "target/compact"
        deps = compact / "deps"
        deps.mkdir(parents=True)
        binary = compact / "rexy"
        binary.write_bytes(b"keep")
        with (compact / ".cargo-lock").open("w") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.make("clean-cache", succeeds=False)
        self.assertTrue(self.cache.exists())
        self.assertTrue(deps.exists())
        self.assertIn("target/compact/deps  [clean-cache]", self.make("storage"))
        self.make("clean-cache")
        self.assertFalse(deps.exists())
        self.assertEqual(binary.read_bytes(), b"keep")

    def test_refuses_busy_or_redirected_builds_before_removal(self):
        with self.lock.open("r+") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            self.make("clean-cache", succeeds=False)
        self.make("CARGO_TARGET_DIR=other", "clean-cache", succeeds=False)
        (self.debug / "incremental").symlink_to(self.image.parent)
        self.make("clean-cache", succeeds=False)
        self.assertTrue(self.cache.exists())
        self.assertEqual(self.image.read_bytes(), b"keep")

    def test_refuses_linked_target_and_unmarked_output(self):
        target = self.debug.parent
        elsewhere = target.rename(self.root / "shared")
        target.symlink_to(elsewhere)
        self.make("clean-cache", succeeds=False)
        self.assertTrue(self.cache.exists())
        target.unlink()
        elsewhere.rename(target)
        (target / "CACHEDIR.TAG").write_text("unrelated directory")
        self.make("clean-cache", succeeds=False)
        self.assertTrue(self.cache.exists())


class GuestInstall(unittest.TestCase):
    def test_guest_selection_and_incomplete_update(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            source = root / "debug"
            destination = root / "bin"
            destination.mkdir()
            standard = "rexy-macos-sandbox"
            development = "rexy-macos-dev-sandbox"
            for name in (standard, development):
                (source / name).mkdir(parents=True)
                for file in ("launcher", "kernel", "initramfs"):
                    (source / name / file).write_text("original")
            identity = source / development / "development"
            identity.write_text("identity")
            install = ["sh", ROOT / "scripts/install-macos-sandboxes.sh", source, destination]

            subprocess.run([*install, "standard"], check=True, capture_output=True)
            self.assertEqual(list(destination.iterdir()), [destination / standard])
            subprocess.run([*install, "development"], check=True, capture_output=True)
            self.assertEqual((destination / development / "development").read_text(), "identity")

            (source / standard / "kernel").write_text("replacement")
            identity.unlink()
            result = subprocess.run([*install, "development"], capture_output=True, text=True)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("make macos-dev-sandbox", result.stderr)
            self.assertEqual((destination / standard / "kernel").read_text(), "original")
            self.assertEqual((destination / development / "development").read_text(), "identity")


if __name__ == "__main__":
    unittest.main()

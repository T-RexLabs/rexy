"""Check the storage commands in a disposable checkout."""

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


if __name__ == "__main__":
    unittest.main()

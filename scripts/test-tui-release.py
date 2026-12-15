"""Exercise the release gates in disposable directories without a remote."""

import importlib.util
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest


HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("package_tui", HERE / "package-tui.py")
package = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(package)
REVISION = "a" * 40


class Packages(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.destination = self.root / "release"
        self.files = self.root / "files"
        (self.files / "bin").mkdir(parents=True)
        for program in package.PROGRAMS:
            path = self.files / "bin" / program
            path.write_bytes(b"fixture")
            path.chmod(0o755)
        for notice in package.NOTICES:
            path = self.files / notice
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(package.ROOT / notice, path)
        for platform in package.PLATFORMS.values():
            self.make_archive(platform)

    def make_archive(self, platform, revision=REVISION):
        name = f"rexy-1.0.0-{platform}"
        directory = self.root / f"package-{platform}-2"
        directory.mkdir(exist_ok=True)
        (self.files / "BUILD.txt").write_text(f"Rexy 1.0.0\n{platform}\n{revision}\nrustc\n")
        archive = directory / f"{name}.tar.gz"
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(self.files, arcname=name)
        (directory / (archive.name + ".sha256")).write_text(package.checksum(archive))
        return archive

    def collect(self):
        package.collect(self.root, self.destination, "1.0.0", REVISION, "2")

    def test_complete_release(self):
        self.collect()
        archives = sorted(self.destination.glob("*.tar.gz"))
        self.assertEqual(len(archives), 4)
        self.assertEqual((self.destination / "SHA256SUMS").read_text(),
                         "".join(map(package.checksum, archives)))

    def test_missing_platform_cannot_reuse_previous_attempt(self):
        (self.root / "package-macos-x64-2").rename(self.root / "package-macos-x64-1")
        with self.assertRaises(FileNotFoundError):
            self.collect()
        self.assertFalse(self.destination.exists())

    def test_changed_bytes(self):
        self.make_archive("linux-arm64").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            self.collect()
        self.assertFalse(self.destination.exists())

    def test_wrong_revision_with_valid_checksum(self):
        self.make_archive("macos-x64", REVISION + "-dirty")
        with self.assertRaisesRegex(ValueError, "Wrong build identity"):
            self.collect()

    def test_guest_content(self):
        (self.files / "guest.img").write_bytes(b"guest")
        self.make_archive("macos-arm64")
        with self.assertRaisesRegex(ValueError, "Unexpected archive entry"):
            self.collect()

    def test_missing_helper(self):
        (self.files / "bin/rexy-task-checker").unlink()
        self.make_archive("linux-x64")
        with self.assertRaisesRegex(ValueError, "Missing files"):
            self.collect()

    def test_changed_notice(self):
        (self.files / "THIRD_PARTY_NOTICES.md").write_bytes(b"")
        self.make_archive("linux-x64")
        with self.assertRaisesRegex(ValueError, "Changed notice"):
            self.collect()


class VersionPolicy(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q")
        (self.root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/*"]\n')
        for name in ("rexy-tui", "rexy-server", "harness-core", "harness-runtime", "harness-store", "rexy-bend"):
            directory = self.root / "crates" / name
            (directory / "src").mkdir(parents=True)
            (directory / "src/lib.rs").touch()
            self.version(name, "0.1.0")
        self.git("add", ".")
        self.git("commit", "-qm", "chore: establish baseline")
        self.base = self.git("rev-parse", "HEAD")
        (self.root / "crates/rexy-tui/src/lib.rs").write_text("// Added a terminal feature.")
        self.git("commit", "-qam", "feat: add terminal")

    def git(self, *args):
        return subprocess.check_output(
            ["git", "-c", "user.name=Fixture", "-c", "user.email=test@example.invalid",
             "-c", "commit.gpgSign=false", "-c", "tag.gpgSign=false", *args],
            cwd=self.root, text=True,
        ).strip()

    def version(self, name, version):
        (self.root / "crates" / name / "Cargo.toml").write_text(
            f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2021"\n'
        )

    def run_policy(self, *args, error=None, product="tui"):
        result = subprocess.run(
            [sys.executable, HERE / "release-policy.py", f"{product}-version", *args],
            cwd=self.root, text=True, capture_output=True,
        )
        if error:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)
        else:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.strip()

    def test_independent_tags_and_notes(self):
        self.git("tag", "v0.1.0", self.base)
        self.git("tag", "sdk-v0.1.0", self.base)
        self.run_policy("--draft", product="sdk", error="no release")
        (self.root / "crates/harness-runtime/src/lib.rs").write_text("// SDK fix")
        (self.root / "Cargo.lock").write_text("# Generated dependency changes")
        self.git("add", ".")
        self.git("commit", "-qm", "fix(sdk): restore model selection")
        for name in ("harness-core", "harness-runtime", "harness-store", "rexy-bend"):
            self.version(name, "0.1.1")
        self.version("rexy-tui", "0.2.0")
        self.version("rexy-server", "0.2.0")
        self.assertEqual(self.run_policy("--draft", "--notes", "sdk.md", product="sdk"), "0.1.1")
        self.assertEqual(self.run_policy("--draft", "--notes", "terminal.md"), "0.2.0")
        self.assertEqual((self.root / "sdk.md").read_text(), "- fix(sdk): restore model selection\n")
        self.assertEqual((self.root / "terminal.md").read_text(), "- feat: add terminal\n")

    def test_release_history_spans_the_workspace_move(self):
        self.git("mv", "crates", "sdk")
        (self.root / "Cargo.toml").write_text('[workspace]\nmembers = ["sdk/*"]\n')
        self.git("commit", "-qam", "refactor: move packages")
        (self.root / "sdk/harness-store/src/lib.rs").write_text("// New storage feature")
        self.git("commit", "-qam", "feat: support another event")
        for product in ("tui", "sdk"):
            self.run_policy("--draft", "--initial-base", self.base, product=product, error="gives 0.2.0")

    def test_shared_checker_affects_both_versions(self):
        (self.root / "verification").mkdir()
        (self.root / "verification/check.rs").touch()
        self.git("add", ".")
        self.git("commit", "-qm", "feat!: replace checker")
        for product in ("tui", "sdk"):
            self.run_policy("--draft", "--initial-base", self.base, product=product, error="gives 1.0.0")

    def test_preview_and_draft(self):
        self.assertEqual(self.run_policy(), "0.1.0")
        self.run_policy("--draft", error="reviewed baseline")
        self.run_policy("--draft", "--initial-base", self.base, error="gives 0.2.0")
        self.version("rexy-tui", "0.2.0")
        self.run_policy(error="same stable version")
        self.version("rexy-server", "0.2.0")
        self.assertEqual(self.run_policy("--draft", "--initial-base", self.base), "0.2.0")
        self.git("tag", "v0.1.0", self.base)
        self.assertEqual(self.run_policy("--draft"), "0.2.0")
        self.git("tag", "v0.2.0")
        self.run_policy("--draft", error="no release")


if __name__ == "__main__":
    unittest.main()

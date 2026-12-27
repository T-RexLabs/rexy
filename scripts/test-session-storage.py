"""Regression cases for stopped-workspace archives. All inputs are disposable."""
from contextlib import closing
import fcntl
from pathlib import Path
import sqlite3
import tempfile
import unittest

from session_storage import archive, restore, readonly


class ArchiveTests(unittest.TestCase):
    def setUp(self):
        base = tempfile.TemporaryDirectory()
        self.addCleanup(base.cleanup)
        root = Path(base.name)
        self.archive = root / "archive"
        self.restored = root / "restored"
        self.main = root / ("workspace-" + "0" * 64 + ".sqlite3")
        self.lock = self.main.with_suffix(".sqlite3-broker-lock")
        self.lock.touch()
        self.commands = self.main.with_suffix(".sqlite3-commands")
        self.edits = self.main.with_suffix(".sqlite3-edits")
        self.registry = self.main.with_suffix(".task-contracts")
        self.registry.mkdir()
        (self.registry / "registry.json").write_text("{}", encoding="utf-8")
        for path, table in [(self.commands, "commands"), (self.edits, "edits")]:
            with closing(sqlite3.connect(path)) as db:
                db.executescript(f"CREATE TABLE {table}(state TEXT); INSERT INTO {table} VALUES('saved');")
        self.db = sqlite3.connect(self.main)
        self.addCleanup(self.db.close)
        self.db.executescript("""
            PRAGMA journal_mode=WAL;
            CREATE TABLE sessions(id TEXT PRIMARY KEY);
            CREATE TABLE events(session_id TEXT REFERENCES sessions, sequence INTEGER);
            CREATE TABLE runs(status TEXT);
            CREATE TABLE activations(status TEXT);
            INSERT INTO sessions VALUES('parent'), ('child');
            INSERT INTO events VALUES('parent',4),('child',9);
        """)

    def test_round_trip_includes_committed_wal_and_ledgers(self):
        original = archive(self.main, self.archive)
        self.assertEqual(len(original["files"]), 4)
        self.assertEqual(len(original["sessions"]), 2)
        self.assertEqual(restore(self.archive, self.restored), original)
        with readonly(self.restored / self.main.name) as db:
            self.assertEqual(db.execute("SELECT sum(sequence) FROM events").fetchone(), (13,))
        self.assertEqual(self.db.execute("SELECT count(*) FROM events").fetchone(), (2,))
        with self.assertRaises(FileExistsError):
            restore(self.archive, self.restored)
        self.assertTrue((self.restored / self.commands.name).is_file())

    def test_refuses_active_server_and_pending_work(self):
        with self.lock.open("rb") as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                archive(self.main, self.archive)
        with closing(sqlite3.connect(self.commands)) as db, db:
            db.execute("INSERT INTO commands VALUES('approved')")
        with self.assertRaisesRegex(ValueError, "unsettled command"):
            archive(self.main, self.archive)
        self.assertFalse(self.archive.exists())
        self.db.executescript("INSERT INTO activations VALUES('pending');")
        with self.assertRaisesRegex(ValueError, "pending work"):
            archive(self.main, self.archive)

    def test_refuses_unsettled_edits_and_running_improvements(self):
        with closing(sqlite3.connect(self.edits)) as db, db:
            db.execute("INSERT INTO edits VALUES('applying')")
        with self.assertRaisesRegex(ValueError, "unsettled edit"):
            archive(self.main, self.archive)
        with closing(sqlite3.connect(self.edits)) as db, db:
            db.execute("UPDATE edits SET state='applied'")
        improvements = self.main.with_suffix(".improvements.sqlite3")
        with closing(sqlite3.connect(improvements)) as db, db:
            for table in ("trials", "drafts", "training_runs"):
                db.execute(f"CREATE TABLE {table}(status TEXT)")
            db.execute("INSERT INTO training_runs VALUES('running')")
        with self.assertRaisesRegex(ValueError, "running improvement"):
            archive(self.main, self.archive)
        self.assertFalse(self.archive.exists())

    def test_refuses_changed_or_missing_artifacts(self):
        archive(self.main, self.archive)
        artifact = self.archive / self.registry.name / "registry.json"
        artifact.write_text("changed", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "manifest"):
            restore(self.archive, self.restored)
        self.assertFalse(self.restored.exists())
        artifact.unlink()
        with self.assertRaisesRegex(ValueError, "manifest"):
            restore(self.archive, self.restored)

    def test_refuses_bad_references_and_links(self):
        link = self.registry / "outside"
        link.symlink_to(self.main)
        with self.assertRaisesRegex(ValueError, "Unexpected task registry"):
            archive(self.main, self.archive)
        link.unlink()
        self.db.executescript("PRAGMA foreign_keys=OFF; INSERT INTO events VALUES('missing',10);")
        with self.assertRaisesRegex(ValueError, "broken references"):
            archive(self.main, self.archive)
        self.assertFalse(self.archive.exists())


if __name__ == "__main__":
    unittest.main()

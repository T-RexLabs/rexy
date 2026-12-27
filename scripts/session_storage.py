#!/usr/bin/env python3
"""Archive or restore a stopped Rexy workspace. Never prune the source."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sqlite3

DATABASE = re.compile(r"(?:offline|workspace)-[0-9a-f]{64}\.sqlite3")
SUFFIXES = (".sqlite3", ".sqlite3-commands", ".sqlite3-edits",
            ".goals.sqlite3", ".checks.sqlite", ".improvements.sqlite3")
MANIFEST = "archive.json"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def database_path(path):
    require(DATABASE.fullmatch(path.name) and not path.is_symlink() and path.is_file(),
            "Specify a regular Rexy workspace database")
    return path


def files(main):
    for suffix in SUFFIXES:
        path = main.with_suffix(suffix)
        require(not path.is_symlink(), f"Refusing link {path.name}")
        if path.exists():
            require(path.is_file(), f"Expected a database at {path}")
            yield path
    registry = main.with_suffix(".task-contracts")
    require(not registry.is_symlink(), "Refusing a linked task registry")
    if registry.exists():
        for path in sorted(registry.iterdir()):
            require(path.is_file() and not path.is_symlink(), "Unexpected task registry entry")
            yield path


def readonly(path, frozen=False):
    uri = path.absolute().as_uri() + "?mode=ro"
    return contextlib.closing(sqlite3.connect(uri + ("&immutable=1" if frozen else ""), uri=True))


def check_database(path):
    with readonly(path, frozen=True) as db:
        require(db.execute("PRAGMA integrity_check").fetchall() == [("ok",)], path.name + " failed integrity check")
        require(db.execute("PRAGMA foreign_key_check").fetchone() is None, path.name + " has broken references")


def inventory(main):
    with readonly(main, frozen=True) as db:
        rows = db.execute("""SELECT s.id, count(e.sequence), max(e.sequence)
            FROM sessions s LEFT JOIN events e ON e.session_id=s.id
            GROUP BY s.id ORDER BY s.id""")
        return [dict(session=name, events=count, last_event=last) for name, count, last in rows]


@contextlib.contextmanager
def new_directory(path):
    # Exclusive creation prevents an existing state directory from being overwritten.
    path.mkdir(mode=0o700)
    try:
        yield
    except BaseException:
        shutil.rmtree(path)
        raise


def checksum(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def describe(main):
    entries = {}
    for path in files(main):
        if path.parent == main.parent:
            check_database(path)
        entries[str(path.relative_to(main.parent))] = checksum(path)
    return dict(version=1, database=main.name, sessions=inventory(main), files=entries)


def check_idle(db, path):
    if DATABASE.fullmatch(path.name) or path.name.endswith((".goals.sqlite3", ".checks.sqlite")):
        require(not db.execute("SELECT 1 FROM runs WHERE status='leased' LIMIT 1").fetchone(),
                "Workspace has a leased run")
        require(not db.execute("SELECT 1 FROM activations WHERE status='pending' LIMIT 1").fetchone(),
                "Workspace has pending work")
    elif path.name.endswith("-commands"):
        require(not db.execute("SELECT 1 FROM commands WHERE state IN ('running','approved','pending') LIMIT 1").fetchone(),
                "Workspace has an unsettled command")
    elif path.name.endswith("-edits"):
        require(not db.execute("SELECT 1 FROM edits WHERE state IN ('pending','applying') LIMIT 1").fetchone(),
                "Workspace has an unsettled edit")
    elif path.name.endswith(".improvements.sqlite3"):
        for table in ("trials", "drafts", "training_runs"):
            require(not db.execute(f"SELECT 1 FROM {table} WHERE status='running' LIMIT 1").fetchone(),
                    "Workspace has running improvement work")


def archive(main, destination):
    import fcntl
    database_path(main)
    lock = main.with_suffix(".sqlite3-broker-lock")
    require(lock.is_file() and not lock.is_symlink(), "Missing workspace broker lock")
    with lock.open("rb") as handle:
        try:
            fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise BlockingIOError("Workspace is in use. Stop the workspace server first.") from error
        with new_directory(destination):
            for path in files(main):
                target = destination / path.relative_to(main.parent)
                if path.parent != main.parent:
                    target.parent.mkdir(mode=0o700, exist_ok=True)
                    shutil.copyfile(path, target)
                    continue
                with readonly(path) as source, contextlib.closing(sqlite3.connect(target)) as backup:
                    source.execute("BEGIN")
                    check_idle(source, path)
                    source.backup(backup)
            manifest = describe(destination / main.name)
            (destination / MANIFEST).write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    return manifest


def restore(source, destination):
    manifest = json.loads((source / MANIFEST).read_text(encoding="utf-8"))
    name = manifest["database"]
    require(DATABASE.fullmatch(name) and manifest["version"] == 1, "Invalid archive")
    main = database_path(source / name)
    require(not any(source.glob(name.removesuffix(".sqlite3") + "*-wal")),
            "Archive contains a live write-ahead log")
    with new_directory(destination):
        # Enumerate known files from disk. Never use manifest entries as paths.
        for path in files(main):
            target = destination / path.relative_to(source)
            target.parent.mkdir(mode=0o700, exist_ok=True)
            shutil.copyfile(path, target)
        require(describe(destination / name) == manifest, "Archive contents differ from the manifest")
    return manifest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=["archive", "restore"])
    parser.add_argument("source", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("Workspace locking requires a Unix host")
    os.umask(0o077)
    try:
        action = archive if args.operation == "archive" else restore
        print(json.dumps(action(args.source, args.destination), indent=2))
    except (OSError, sqlite3.Error, ValueError, KeyError, TypeError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()

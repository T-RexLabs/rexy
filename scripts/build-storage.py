#!/usr/bin/env python3
"""Inspect local build output and clear only regenerable debug intermediates."""

import argparse
import fcntl
import os
from pathlib import Path
import shutil
import subprocess


TARGET = Path("target")
DEBUG = TARGET / "debug"
INTERMEDIATES = (".fingerprint", "build", "deps", "incremental")


def report():
    # One du invocation counts hard-linked executables only once.
    roots = [path for path in (TARGET, Path("build")) if path.exists()]
    if not roots:
        print("No local build output.")
        return
    usage = subprocess.check_output(["du", "-k", "-d", "2", *roots], text=True)
    rows = []
    for line in usage.splitlines():
        blocks, name = line.split("\t", 1)
        path = Path(name)
        if path.parent not in (Path("."), TARGET, DEBUG):
            continue
        clean = path.parent == DEBUG and path.name in INTERMEDIATES
        if clean or int(blocks) >= 1024 or path in roots:
            rows.append((path, int(blocks), clean))

    print("Directory totals include subdirectories. Entries under 1 MiB are hidden unless marked.")
    for path, blocks, clean in sorted(rows):
        label = "  [clean-cache]" if clean else ""
        print(f"{blocks / 1024:9.1f} MiB  {path}{label}")


def clean():
    if TARGET.is_symlink() or DEBUG.is_symlink():
        raise SystemExit("Refusing to clean a linked build directory.")
    if not DEBUG.exists():
        return
    tag = TARGET / "CACHEDIR.TAG"
    if tag.is_symlink() or not tag.is_file():
        raise SystemExit("Missing Cargo cache tag.")
    with tag.open("rb") as marker:
        if marker.readline(64).strip() != b"Signature: 8a477f597d28d172789f06886806bc55":
            raise SystemExit("Unexpected cache tag.")

    # Share Cargo's lock for the entire check and removal. Never unlink it.
    lock_path = DEBUG / ".cargo-lock"
    if lock_path.is_symlink() or not lock_path.is_file():
        raise SystemExit("Missing Cargo lock file.")
    with lock_path.open("r+") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit("Cargo is using target/debug.") from None

        paths = [DEBUG / name for name in INTERMEDIATES]
        for path in paths:
            if path.is_symlink() or (path.exists() and not path.is_dir()):
                raise SystemExit(f"Unexpected cache path: {path}")
        for path in paths:
            if path.exists():
                shutil.rmtree(path)
                print(f"Removed {path}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["storage", "clean-cache"])
    args = parser.parse_args()
    os.chdir(Path(__file__).resolve().parents[1])
    if Path(os.environ.get("CARGO_TARGET_DIR", "target")) != TARGET:
        parser.error("Only the checkout's default target directory is supported.")
    if args.action == "storage":
        report()
    else:
        clean()

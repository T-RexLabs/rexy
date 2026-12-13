#!/usr/bin/env python3
"""Build and exercise the standalone Rexy terminal distribution."""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile


ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "aarch64-apple-darwin": "macos-arm64",
    "x86_64-apple-darwin": "macos-x64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-unknown-linux-gnu": "linux-x64",
}
PROGRAMS = {"rexy", "rexy-server", "rexy-task-checker", "rexy-lua-runner"}
NOTICES = (
    "THIRD_PARTY_NOTICES.md",
    "contracts/workspace-task/BEND-LICENSE.txt",
    "crates/rexy-platform/web/fonts/dm-sans.OFL.txt",
    "crates/rexy-platform/web/fonts/instrument-serif.OFL.txt",
)


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def native_platform():
    host = output("rustc", "--print", "host-tuple")
    if host not in PLATFORMS or os.environ.get("CARGO_BUILD_TARGET", host) != host:
        raise SystemExit(f"Packaging requires a supported native build, got {host}")
    return PLATFORMS[host]


def stage(directory, version, platform):
    subprocess.run(
        ["make", "install", "MACOS_SANDBOX=none", f"DESTDIR={directory}", "BINDIR=/bin"],
        check=True,
    )
    for notice in NOTICES:
        destination = directory / notice
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(ROOT / notice, destination)

    revision = output("git", "rev-parse", "HEAD")
    if output("git", "status", "--porcelain"):
        revision += "-dirty"
    if os.environ.get("GITHUB_SHA", revision) != revision:
        raise SystemExit("Package source differs from the workflow revision")
    (directory / "BUILD.txt").write_text(
        f"Rexy {version}\n{platform}\n{revision}\n{output('rustc', '--version')}\n"
    )
    return revision


def checksum(archive):
    digest = hashlib.sha256(archive.read_bytes()).hexdigest()
    return f"{digest}  {archive.name}\n"


def verify_archive(archive, version, platform, revision):
    name = f"rexy-{version}-{platform}"
    programs = {f"{name}/bin/{p}" for p in PROGRAMS}
    build = f"{name}/BUILD.txt"
    expected = programs | {build} | {f"{name}/{path}" for path in NOTICES}
    directories = {str(d) for path in expected for d in Path(path).parents if d != Path(".")}
    with tarfile.open(archive, "r:gz") as bundle:
        for member in bundle:
            if member.isdir() and member.name in directories:
                directories.remove(member.name)
                continue
            if not member.isfile() or member.name not in expected:
                raise ValueError(f"Unexpected archive entry: {member.name}")
            expected.remove(member.name)
            if member.name in programs and (not member.size or not member.mode & 0o100):
                raise ValueError(f"Invalid executable: {member.name}")
        if expected:
            raise ValueError(f"Missing files: {sorted(expected)}")
        identity = bundle.extractfile(build).read().decode().splitlines()
        if identity[:3] != [f"Rexy {version}", platform, revision]:
            raise ValueError(f"Wrong build identity: {archive.name}")
        for notice in NOTICES:
            if bundle.extractfile(f"{name}/{notice}").read() != (ROOT / notice).read_bytes():
                raise ValueError(f"Changed notice: {notice}")


def collect(packages, destination, version, revision, attempt):
    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent) as temp:
        staged = Path(temp) / "release"
        staged.mkdir()
        checksums = []
        for platform in sorted(PLATFORMS.values()):
            source = packages / f"package-{platform}-{attempt}"
            filename = f"rexy-{version}-{platform}.tar.gz"
            if {p.name for p in source.iterdir()} != {filename, filename + ".sha256"}:
                raise ValueError(f"Unexpected assets for {platform}")
            archive = staged / filename
            shutil.copyfile(source / filename, archive)
            line = checksum(archive)
            if (source / (filename + ".sha256")).read_text() != line:
                raise ValueError(f"Checksum mismatch: {filename}")
            verify_archive(archive, version, platform, revision)
            checksums.append(line)
        (staged / "SHA256SUMS").write_text("".join(checksums))
        staged.rename(destination)


def package(destination):
    version = output(sys.executable, "scripts/release-policy.py", "tui-version")
    platform = native_platform()
    name = f"rexy-{version}-{platform}"
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="rexy-release-") as temporary:
        root = Path(temporary)
        staged = root / name
        revision = stage(staged, version, platform)
        archive = root / f"{name}.tar.gz"
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.add(staged, arcname=name)

        verify_archive(archive, version, platform, revision)
        unpacked = root / "unpacked"
        with tarfile.open(archive) as bundle:
            bundle.extractall(unpacked, filter="data")
        programs = unpacked / name / "bin"
        if output(programs / "rexy", "--version") != f"rexy {version}":
            raise SystemExit("Packaged Rexy version differs from the manifest")
        subprocess.run(
            [sys.executable, "-B", ROOT / "scripts/check-tui-training.py", programs],
            cwd=unpacked, check=True,
        )
        manifest = root / f"{archive.name}.sha256"
        manifest.write_text(checksum(archive))
        for asset in (archive, manifest):
            shutil.move(asset, destination / asset.name)
        print(destination / archive.name)


def main():
    os.chdir(ROOT)
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command")
    commands.add_parser("collect").add_argument("version")
    args = parser.parse_args()
    destination = ROOT / "build/tui-release"
    if args.command == "collect":
        collect(ROOT / "packages", destination, args.version,
                os.environ["GITHUB_SHA"], os.environ["GITHUB_RUN_ATTEMPT"])
    else:
        package(destination)


if __name__ == "__main__":
    main()

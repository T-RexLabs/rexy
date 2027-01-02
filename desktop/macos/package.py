#!/usr/bin/env python3
"""Build a native Mac candidate or a verified, notarized distribution ZIP."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import subprocess
import tempfile

DESKTOP = Path(__file__).resolve().parent
ROOT = DESKTOP.parents[1]
HELPERS = ("rexy-server", "rexy-task-checker", "rexy-lua-runner", "rexy-highlight")
IDENTIFIER = "com.t-rexlabs.rexy.desktop"


def output(*args):
    return subprocess.check_output(args, cwd=ROOT, text=True).strip()


def run(*args, **kwargs):
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def version(plist):
    with plist.open("rb") as stream:
        info = plistlib.load(stream)
    if info.get("CFBundleIdentifier") != IDENTIFIER or info.get("CFBundleExecutable") != "RexyDesktop":
        raise ValueError(f"Unexpected Rexy identity in {plist}")
    name = info.get("CFBundleShortVersionString", "")
    build = info.get("CFBundleVersion", "")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", name) or not re.fullmatch(r"[1-9][0-9]*", build):
        raise ValueError(f"Invalid version or build number in {plist}")
    return name, int(build)


def check_upgrade(previous, current):
    old_version, old_build = version(previous / "Contents/Info.plist")
    name, build = current
    if build <= old_build or tuple(map(int, name.split("."))) < tuple(map(int, old_version.split("."))):
        raise ValueError(f"Expected a newer build than {old_version} ({old_build})")


def signing(public):
    if not public:
        return "-", None
    identity = os.getenv("REXY_DESKTOP_SIGN_IDENTITY", "")
    profile = os.getenv("REXY_DESKTOP_NOTARY_PROFILE")
    if not identity.startswith("Developer ID Application: ") or not profile:
        raise ValueError("Distribution requires a Developer ID Application identity and a notarytool Keychain profile")
    if f'"{identity}"' not in output("security", "find-identity", "-v", "-p", "codesigning"):
        raise ValueError("Developer ID Application identity is unavailable")
    return identity, profile


def verify(app, expected, identity):
    contents = app / "Contents"
    if version(contents / "Info.plist") != expected:
        raise ValueError("Bundle version changed during packaging")
    with (contents / "Info.plist").open("rb") as stream:
        minimum = plistlib.load(stream)["LSMinimumSystemVersion"]
    for resource in ("RexyMark.icns", "Yams-LICENSE.txt", "MermaidKit-LICENSE.txt", "SwiftTerm-LICENSE.txt",
                     "THIRD_PARTY_NOTICES.md", "BEND-LICENSE.txt"):
        if not (contents / "Resources" / resource).stat().st_size:
            raise ValueError(f"Empty resource: {resource}")
    run("codesign", "--verify", "--deep", "--strict", app)
    for binary in [contents / "MacOS/RexyDesktop", *(contents / "Helpers" / name for name in HELPERS)]:
        if binary.is_symlink() or not binary.is_file() or not os.access(binary, os.X_OK):
            raise ValueError(f"Missing executable: {binary}")
        if output("lipo", "-archs", binary) != platform.machine():
            raise ValueError(f"Unexpected architecture: {binary}")
        target = re.search(r"\bminos ([\d.]+)", output("otool", "-l", binary))
        if not target or os_version(target[1]) > os_version(minimum):
            raise ValueError(f"Cannot confirm macOS {minimum} support: {binary.name}")
        for line in output("otool", "-L", binary).splitlines()[1:]:
            if not line.strip().startswith(("/System/Library/", "/usr/lib/")):
                raise ValueError(f"Non-system dependency in {binary.name}: {line}")
        details = subprocess.check_output(
            ["codesign", "-dv", "--verbose=4", binary], text=True, stderr=subprocess.STDOUT
        )
        if not re.search(r"flags=0x[0-9a-f]+\([^)]*\bruntime\b", details) or (identity != "-" and
                (f"Authority={identity}" not in details.splitlines() or "Timestamp=" not in details)):
            raise ValueError(f"Unexpected signing configuration: {binary.name}")


def os_version(value):
    parts = tuple(map(int, value.split(".")))
    return parts + (0,) * (3 - len(parts))


def archive(app, path):
    run("ditto", "-c", "-k", "--keepParent", app, path)


def notarize(app, staging, profile):
    submission = staging / "submission.zip"
    archive(app, submission)
    result = json.loads(output("xcrun", "notarytool", "submit", submission,
                               "--keychain-profile", profile, "--wait", "--output-format", "json"))
    if result.get("status") != "Accepted":
        raise ValueError(f"Notarization failed. Inspect notarytool log for {result.get('id')}")
    run("xcrun", "stapler", "staple", app)
    return result["id"]


def package(mode, previous):
    public = mode == "distribution"
    identity, profile = signing(public)
    if public and not previous:
        raise ValueError("Pass --previous with the preceding Rexy.app to verify the upgrade")
    current = version(DESKTOP / "Info.plist")
    if previous:
        check_upgrade(previous, current)
    revision = output("git", "rev-parse", "HEAD")
    dirty = bool(output("git", "status", "--porcelain"))
    if public and dirty:
        raise ValueError("Distribution requires a clean checkout")
    compiler = re.search(r"Swift version (\d+)\.(\d+)", output("swift", "--version"))
    if not compiler or tuple(map(int, compiler.groups())) < (6, 2):
        raise ValueError("Swift 6.2 or newer is required for Terminal and native diagrams")

    name, build = current
    label = f"Rexy-{name}-{build}-macos-{platform.machine()}"
    if not public:
        label += "-local"
    base = ROOT / "build/desktop"
    base.mkdir(parents=True, exist_ok=True)
    destination = base / label
    if destination.exists():
        raise ValueError(f"Move the previous output before rebuilding: {destination}")

    with tempfile.TemporaryDirectory(dir=base) as directory:
        staging = Path(directory)
        run(DESKTOP / "build.sh", "--optimized", staging,
            env={**os.environ, "REXY_DESKTOP_SIGN_IDENTITY": identity})
        app = staging / "Rexy.app"
        verify(app, current, identity)
        receipt = {"version": name, "build": build, "mode": mode, "architecture": platform.machine(),
                   "commit": revision, "modified": dirty}
        if public:
            if output("git", "status", "--porcelain") or revision != output("git", "rev-parse", "HEAD"):
                raise ValueError("Source changed during the build")
            receipt["notarization"] = notarize(app, staging, profile)

        # Verify the exact ZIP that users install, including the stapled ticket.
        ready = staging / "ready"
        ready.mkdir()
        path = ready / (label + ".zip")
        archive(app, path)
        run("ditto", "-x", "-k", path, ready)
        installed = ready / "Rexy.app"
        verify(installed, current, identity)
        if public:
            run("xcrun", "stapler", "validate", installed)
            run("spctl", "--assess", "--type", "execute", installed)
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        (ready / "SHA256SUMS").write_text(f"{digest}  {path.name}\n")
        (ready / "BUILD.json").write_text(json.dumps(receipt, indent=2) + "\n")
        ready.rename(destination)
    print(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=["candidate", "distribution"])
    parser.add_argument("--previous", type=Path, help="Check upgrade from this Rexy.app before building")
    options = parser.parse_args()
    try:
        package(options.mode, options.previous)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"Packaging failed: {error}\n")

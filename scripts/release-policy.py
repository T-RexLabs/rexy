#!/usr/bin/env python3
"""Check squash titles and calculate the next stable release version."""

import argparse
import re
import subprocess


SUBJECT = re.compile(r"(?P<type>[a-z][a-z0-9-]*)(?:\([^()\s]+\))?(?P<breaking>!)?: \S[^\r\n]*")
VERSION = re.compile(r"v?(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)")
BREAKING = re.compile(r"^BREAKING[ -]CHANGE: \S", re.MULTILINE)


def git(*args):
    return subprocess.check_output(["git", *args], text=True, encoding="utf-8").strip()


def change_level(message):
    subject, _, body = message.partition("\n")
    match = SUBJECT.fullmatch(subject)
    if not match:
        raise ValueError(f"Expected a Conventional Commit subject: {subject!r}")
    if match["breaking"] or BREAKING.search(body):
        return 3
    return {"fix": 1, "feat": 2}.get(match["type"], 0)


def next_release(base, version, head):
    match = VERSION.fullmatch(version)
    if not match:
        raise ValueError(f"Expected a stable version such as 0.1.0: {version!r}")
    major, minor, patch = (int(part) for part in match.groups())

    base_sha = git("rev-parse", "--verify", "--end-of-options", base + "^{commit}")
    head_sha = git("rev-parse", "--verify", "--end-of-options", head + "^{commit}")
    history = git("rev-list", "--first-parent", head_sha).splitlines()
    if base_sha not in history:
        raise ValueError("The base must be on the first-parent history of the release revision")

    messages = git("log", "--first-parent", "--format=%B%x00", f"{base_sha}..{head_sha}")
    level = max((change_level(message.strip()) for message in messages.split("\0") if message.strip()), default=0)
    if level == 3:
        return f"{major + 1}.0.0"
    if level == 2:
        return f"{major}.{minor + 1}.0"
    if level == 1:
        return f"{major}.{minor}.{patch + 1}"
    return "no release"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    title = commands.add_parser("title", help="check a proposed squash commit subject")
    title.add_argument("subject")
    release = commands.add_parser("dry-run", help="calculate a version without writing a tag")
    release.add_argument("--base", required=True, help="last release tag or initial baseline revision")
    release.add_argument("--version", required=True, help="stable version at the baseline")
    release.add_argument("--head", default="HEAD", help="revision to check")
    args = parser.parse_args()

    try:
        if args.command == "title":
            if "\n" in args.subject:
                raise ValueError("The pull request title must be a single line")
            change_level(args.subject)
        else:
            print(next_release(args.base, args.version, args.head))
    except (ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()

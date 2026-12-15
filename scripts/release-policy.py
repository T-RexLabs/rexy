#!/usr/bin/env python3
"""Check squash titles and calculate the next stable release version."""

import argparse
import json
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


PRODUCT_PATHS = {
    "sdk": (
        "sdk/", "crates/harness-core/", "crates/harness-runtime/", "crates/harness-store/",
        "crates/harness-cli/",
    ),
    "tui": (
        "terminal/", "crates/rexy-tui/", "crates/rexy-server/", "crates/rexy-protocol/",
        "crates/rexy-lua/", "crates/rexy-lua-runtime/", "scripts/package-tui.py",
    ),
}
SHARED = ("verification/", "contracts/workspace-task/", "Cargo.toml", "rust-toolchain.toml")
PRODUCT_CRATES = {
    "sdk": ("harness-runtime", "harness-store", "harness-core", "rexy-bend"),
    "tui": ("rexy-tui", "rexy-server"),
}
PREFIX = {"tui": "v", "sdk": "sdk-v"}


def product_messages(base, head, product):
    paths = (*PRODUCT_PATHS[product], *SHARED)
    log = git("log", "--first-parent", "--format=%B%x00", f"{base}..{head}", "--", *paths)
    for entry in log.split("\0"):
        message = entry.strip()
        if message:
            yield message


def next_release(base, version, head, product):
    match = VERSION.fullmatch(version)
    if not match:
        raise ValueError(f"Expected a stable version such as 0.1.0: {version!r}")
    major, minor, patch = (int(part) for part in match.groups())

    base_sha = git("rev-parse", "--verify", "--end-of-options", base + "^{commit}")
    head_sha = git("rev-parse", "--verify", "--end-of-options", head + "^{commit}")
    history = git("rev-list", "--first-parent", head_sha).splitlines()
    if base_sha not in history:
        raise ValueError("The base must be on the first-parent history of the release revision")

    messages = product_messages(base_sha, head_sha, product)
    level = max((change_level(message) for message in messages), default=0)
    if level == 3:
        return f"{major + 1}.0.0"
    if level == 2:
        return f"{major}.{minor + 1}.0"
    if level == 1:
        return f"{major}.{minor}.{patch + 1}"
    return "no release"


def product_version(product):
    metadata = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]
    )
    versions = {p["name"]: p["version"] for p in json.loads(metadata)["packages"]}
    names = PRODUCT_CRATES[product]
    version = versions[names[0]]
    if not VERSION.fullmatch(version) or any(versions[name] != version for name in names):
        raise ValueError(f"{', '.join(names)} must declare the same stable version")
    return version


def check_draft(product, version, initial_base, notes):
    prefix = PREFIX[product]
    tags = git("tag", "--merged", "HEAD", "--list", prefix + "*").splitlines()
    stable = [
        tag for tag in tags
        if not tag.removeprefix(prefix).startswith("v") and VERSION.fullmatch(tag.removeprefix(prefix))
    ]
    if stable:
        base = max(stable, key=lambda tag: tuple(map(int, tag.removeprefix(prefix).split("."))))
        previous = base.removeprefix(prefix)
    else:
        import tomllib

        if not re.fullmatch("[0-9a-f]{40}", initial_base):
            raise ValueError("The first release needs a reviewed baseline commit SHA")
        base = initial_base
        name = PRODUCT_CRATES[product][0]
        paths = git("ls-tree", "-r", "--name-only", base).splitlines()
        manifest_path = next((path for path in paths if path.endswith(f"/{name}/Cargo.toml")), None)
        if not manifest_path:
            raise ValueError(f"Baseline lacks a manifest for {name}")
        manifest = git("show", f"{base}:{manifest_path}")
        previous = tomllib.loads(manifest)["package"]["version"]
    expected = next_release(base, previous, "HEAD", product)
    if version != expected:
        raise ValueError(f"Release policy from {base} gives {expected}, declared {version}")
    if git("tag", "--list", f"{prefix}{version}"):
        raise ValueError(f"Tag {prefix}{version} already exists")
    if notes:
        with open(notes, "w", encoding="utf-8") as output:
            for message in product_messages(base, "HEAD", product):
                if change_level(message):
                    print(f"- {message.splitlines()[0]}", file=output)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    title = commands.add_parser("title", help="check a proposed squash commit subject")
    title.add_argument("subject")
    release = commands.add_parser("dry-run", help="calculate a version without writing a tag")
    release.add_argument("--base", required=True, help="last release tag or initial baseline revision")
    release.add_argument("--version", required=True, help="stable version at the baseline")
    release.add_argument("--head", default="HEAD", help="revision to check")
    release.add_argument("--product", choices=PRODUCT_PATHS, default="tui")
    for product in PRODUCT_PATHS:
        check = commands.add_parser(f"{product}-version", help=f"check the {product} versions")
        check.set_defaults(product=product)
        check.add_argument("--draft", action="store_true", help="also enforce the release policy")
        check.add_argument("--initial-base", default="", help="reviewed first baseline SHA")
        check.add_argument("--notes", help="write scoped draft notes to this file")
    args = parser.parse_args()

    try:
        if args.command == "title":
            if "\n" in args.subject:
                raise ValueError("The pull request title must be a single line")
            change_level(args.subject)
        elif args.command.endswith("-version"):
            version = product_version(args.product)
            if args.draft:
                check_draft(args.product, version, args.initial_base, args.notes)
            print(version)
        else:
            print(next_release(args.base, args.version, args.head, args.product))
    except (ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()

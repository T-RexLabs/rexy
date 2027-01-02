#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")/.."
mkdir -p .build
out=$(mktemp -d "$PWD/.build/filter-test.XXXXXXXX")
trap 'rm -rf "$out"' EXIT
app="$out/FilterDemo.app/Contents"
mkdir -p "$app/MacOS"
plutil -create xml1 "$app/Info.plist"
plutil -insert CFBundleIdentifier -string local.rexy-evaluation.FilterDemo "$app/Info.plist"
plutil -insert CFBundleExecutable -string FilterDemo "$app/Info.plist"
plutil -insert CFBundlePackageType -string APPL "$app/Info.plist"
swiftc Fixtures/FilterDemo.swift -o "$app/MacOS/FilterDemo"
codesign --force --sign - "$out/FilterDemo.app"
if [[ $# -eq 0 ]]; then set -- --filter WindowInspectionTests; fi
REXY_TEST_FILTER_DEMO="$app/MacOS/FilterDemo" swift test "$@"

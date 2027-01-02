#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")"
root="$(cd ../.. && pwd)"
identity="${REXY_DESKTOP_SIGN_IDENTITY:--}"
app="$root/build/Rexy.app"
profile=debug
swift_args=(-c debug)
sign_args=(--force --sign "$identity")
if [[ $# -eq 2 && $1 == --optimized && $2 == /* && -d $2 && ! -e $2/Rexy.app ]]; then
    # package.py supplies a new staging directory for every archive.
    app="$2/Rexy.app"
    profile=compact
    swift_args=(-c release --force-resolved-versions)
    sign_args+=(--options runtime)
    if [[ "$identity" != - ]]; then sign_args+=(--timestamp); fi
elif [[ $# -ne 0 ]]; then
    echo "Use package.py to build an optimized app." >&2
    exit 2
fi

cargo_profile=dev
if [[ $profile == compact ]]; then cargo_profile=compact; fi
(cd "$root" && cargo build --locked --profile "$cargo_profile" -p rexy-server)
cargo build --locked --release --manifest-path Highlight/Cargo.toml
swift build "${swift_args[@]}" --product RexyDesktop
bin="$(swift build "${swift_args[@]}" --show-bin-path)"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers"
cp "$bin/RexyDesktop" "$app/Contents/MacOS/"
# Online startup loads the task checker next to the server, even for Plan sessions.
for helper in rexy-server rexy-task-checker rexy-lua-runner; do
    cp "${CARGO_TARGET_DIR:-$root/target}/$profile/$helper" "$app/Contents/Helpers/"
done
cp "${CARGO_TARGET_DIR:-$PWD/Highlight/target}/release/rexy-highlight" "$app/Contents/Helpers/"
resources="$app/Contents/Resources"
mkdir -p "$resources"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
mkdir "$work/Rexy.iconset"
cat Sources/RexyDesktop/{FlightDeck,RexyMark}.swift Icon.swift > "$work/icon.swift"
swift "$work/icon.swift" "$work/Rexy.iconset"
icon="$(plutil -extract CFBundleIconFile raw Info.plist)"
iconutil -c icns "$work/Rexy.iconset" -o "$resources/$icon"
rm -f "$resources/Rexy.icns"
install -m 644 Yams-LICENSE.txt MermaidKit-LICENSE.txt SwiftTerm-LICENSE.txt "$resources/"
install -m 644 "$root/THIRD_PARTY_NOTICES.md" "$root/contracts/workspace-task/BEND-LICENSE.txt" "$resources/"
cp Info.plist "$app/Contents/"
plutil -lint "$app/Contents/Info.plist"
for helper in rexy-server rexy-task-checker rexy-lua-runner rexy-highlight; do
    codesign "${sign_args[@]}" "$app/Contents/Helpers/$helper"
done
codesign "${sign_args[@]}" "$app"
codesign --verify --deep --strict "$app"
printf 'Built %s\n' "$app"

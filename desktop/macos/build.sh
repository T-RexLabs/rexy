#!/bin/bash
set -euo pipefail

cd "$(dirname "$0")"
root="$(cd ../.. && pwd)"
app="$root/build/Rexy.app"
identity="${REXY_DESKTOP_SIGN_IDENTITY:--}"

(cd "$root" && cargo build --locked -p rexy-server)
cargo build --locked --release --manifest-path Highlight/Cargo.toml
swift build --product RexyDesktop
bin="$(swift build --show-bin-path)"

mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers"
cp "$bin/RexyDesktop" "$app/Contents/MacOS/"
# Online startup loads the task checker next to the server, even for Plan sessions.
for helper in rexy-server rexy-task-checker rexy-lua-runner; do
    cp "${CARGO_TARGET_DIR:-$root/target}/debug/$helper" "$app/Contents/Helpers/"
    codesign --force --sign "$identity" "$app/Contents/Helpers/$helper"
done
cp "${CARGO_TARGET_DIR:-$PWD/Highlight/target}/release/rexy-highlight" "$app/Contents/Helpers/"
mkdir -p "$app/Contents/Resources" "$root/build/Rexy.iconset"
cat Sources/RexyDesktop/{FlightDeck,RexyMark}.swift Icon.swift > "$root/build/icon.swift"
swift "$root/build/icon.swift" "$root/build/Rexy.iconset"
icon="$(plutil -extract CFBundleIconFile raw Info.plist)"
iconutil -c icns "$root/build/Rexy.iconset" -o "$app/Contents/Resources/$icon"
rm -f "$app/Contents/Resources/Rexy.icns"
install -m 644 Yams-LICENSE.txt MermaidKit-LICENSE.txt SwiftTerm-LICENSE.txt "$app/Contents/Resources/"
cp Info.plist "$app/Contents/"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign "$identity" "$app/Contents/Helpers/rexy-highlight"
codesign --force --sign "$identity" "$app"
codesign --verify --deep --strict "$app"
printf 'Built %s\n' "$app"

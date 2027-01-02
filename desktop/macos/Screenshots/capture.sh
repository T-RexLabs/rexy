#!/bin/bash
# Run after build.sh on a Mac with a window server. Keep the regular app untouched.
set -euo pipefail
cd "$(dirname "$0")/.."
output="$PWD/../../build/screenshots"
tmp="$(mktemp -d)"
trap 'if [[ -n "${server:-}" ]]; then kill "$server" || true; fi; rm -rf "$tmp"' EXIT
mkdir -p "$output"
cp -R Screenshots/Fieldwork "$tmp/"
cp -R ../../build/Rexy.app "$tmp/"
# Keep the fixture build independent of the regular SwiftPM lock and build flags.
swift build --scratch-path "$tmp/swift" --product RexyDesktop -Xswiftc -DREXY_SCREENSHOTS
cp "$(swift build --scratch-path "$tmp/swift" --show-bin-path)/RexyDesktop" "$tmp/RexyDesktop"
mv "$tmp/RexyDesktop" "$tmp/Rexy.app/Contents/MacOS/"
# Isolate preferences so captures cannot show the developer’s project history.
plutil -replace CFBundleIdentifier -string "dev.rexy.screenshots.$(uuidgen)" "$tmp/Rexy.app/Contents/Info.plist"
codesign --force --sign - "$tmp/Rexy.app"
python3 -m http.server 38471 --bind 127.0.0.1 --directory "$tmp/Fieldwork" &
server=$!
export NSUnbufferedIO=YES
export REXY_SCREENSHOT_DIR="$output"
"$tmp/Rexy.app/Contents/MacOS/RexyDesktop"

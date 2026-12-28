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
swift build --product RexyDesktop -Xswiftc -DREXY_SCREENSHOTS
cp "$(swift build --show-bin-path)/RexyDesktop" "$tmp/RexyDesktop"
mv "$tmp/RexyDesktop" "$tmp/Rexy.app/Contents/MacOS/"
codesign --force --sign - "$tmp/Rexy.app"
python3 -m http.server 38471 --bind 127.0.0.1 --directory "$tmp/Fieldwork" &
server=$!
open -n -W --stdout "$tmp/log" --stderr "$tmp/error" "$tmp/Rexy.app" --args "$output"
cat "$tmp/log"
if [[ ! -s "$output/07-review.png" ]]; then
    tail -40 "$tmp/error"
    exit 1
fi

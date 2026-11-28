#!/bin/sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
sources="$repo/crates/rexy-server/native/macos"
output="${1:-$repo/target/debug/rexy-macos-sandbox}"

mac_arch=$(uname -m)
case "$(uname -s):$mac_arch" in
    Darwin:arm64) platform=linux/arm64 ;;
    Darwin:x86_64) platform=linux/amd64 ;;
    *) printf '%s\n' 'The native runner must be built on macOS.' >&2; exit 1 ;;
esac

mkdir -p "$output"
working=$(mktemp -d "$output/.build.XXXXXXXX")
trap 'rm -rf -- "$working"' EXIT HUP INT TERM

swiftc -target "$mac_arch-apple-macosx13.0" -module-cache-path "$working/cache" \
    "$sources/Launcher.swift" -o "$working/launcher"
codesign --force --sign - --entitlements "$sources/virtualization.entitlements" "$working/launcher"
codesign --verify --strict "$working/launcher"
docker build --platform "$platform" -f "$sources/Guest.Dockerfile" --output "type=local,dest=$working/guest" "$sources"

mv -f "$working/guest/kernel" "$working/guest/initramfs" "$working/launcher" "$output/"
printf 'Native macOS sandbox built in %s\n' "$output"

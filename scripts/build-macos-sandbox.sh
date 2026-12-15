#!/bin/sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
sources="$repo/terminal/rexy-server/native/macos"
profile=standard
if [ "${1:-}" = --development ]; then
    profile=development
    shift
fi
case "$profile" in
    standard) default_output="$repo/target/debug/rexy-macos-sandbox" ;;
    development) default_output="$repo/target/debug/rexy-macos-dev-sandbox" ;;
esac
output="${1:-$default_output}"
if [ "$#" -gt 1 ]; then
    printf '%s\n' 'Usage: build-macos-sandbox.sh [--development] [OUTPUT]' >&2
    exit 2
fi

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

project="$sources"
if [ "$profile" = development ]; then
    project="$working/project"
    mkdir "$project"
    git -C "$repo" ls-files -z -- Cargo.toml Cargo.lock rust-toolchain.toml \
        sdk terminal verification contracts/workspace-task > "$working/files"
    tar -C "$repo" -cf "$working/project.tar" --null -T "$working/files"
    tar -C "$project" -xf "$working/project.tar"
fi
docker build --platform "$platform" --build-arg "REXY_GUEST_PROFILE=$profile" \
    --build-context "project=$project" -f "$sources/Guest.Dockerfile" \
    --output "type=local,dest=$working/guest" "$sources"

if [ "$profile" = development ]; then
    # This identity scopes build artifacts to the exact provisioned guest.
    (
        cd "$working/guest"
        shasum -a 256 kernel initramfs | shasum -a 256 | cut -d ' ' -f 1
    ) > "$working/development"
fi

rm -f -- "$output/development"
mv -f "$working/guest/kernel" "$working/guest/initramfs" "$working/launcher" "$output/"
if [ "$profile" = development ]; then
    mv -f "$working/development" "$output/development"
fi
printf 'Native macOS sandbox built in %s\n' "$output"

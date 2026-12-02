#!/bin/sh
set -eu

source=$1
destination=$2

install_bundle() (
    name=$1
    inputs="$source/$name"
    output="$destination/$name"
    shift
    if [ ! -d "$inputs" ]; then
        if [ ! -d "$output" ]; then
            printf '%s\n' "No built $name bundle found."
        fi
        exit 0
    fi
    staging=$(mktemp -d "$destination/.rexy-sandbox.XXXXXXXX")
    trap 'if [ -e "$staging/previous" ] || [ -L "$staging/previous" ]; then
              if [ ! -e "$output" ] && [ ! -L "$output" ]; then
                  mv "$staging/previous" "$output" || exit 1
              fi
          fi
          rm -rf "$staging"' EXIT
    mkdir "$staging/bundle"
    install -m 755 "$inputs/launcher" "$staging/bundle/launcher"
    for file do
        install -m 644 "$inputs/$file" "$staging/bundle/$file"
    done
    if [ -e "$output" ] || [ -L "$output" ]; then
        mv "$output" "$staging/previous"
    fi
    mv "$staging/bundle" "$output"
    printf '%s\n' "Installed $name."
)

if [ "$source" = --uninstall ]; then
    for name in rexy-macos-sandbox rexy-macos-dev-sandbox; do
        directory="$destination/$name"
        if [ -d "$directory" ] && [ ! -L "$directory" ]; then
            rm -f "$directory/launcher" "$directory/kernel" "$directory/initramfs" "$directory/development"
            rmdir "$directory" 2>/dev/null || :
        fi
    done
    exit 0
fi

install_bundle rexy-macos-sandbox kernel initramfs
install_bundle rexy-macos-dev-sandbox kernel initramfs development

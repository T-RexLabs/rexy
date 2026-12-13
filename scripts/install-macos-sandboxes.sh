#!/bin/sh
set -eu

source=$1
destination=$2

install_bundle() (
    name=$1
    inputs="$source/$name"
    output="$destination/$name"
    shift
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

require_bundle() {
    name=$1
    shift
    for file do
        if [ ! -f "$source/$name/$file" ]; then
            echo "Missing $name/$file. Run make ${name#rexy-} first." >&2
            exit 1
        fi
    done
}

case "$3" in
    standard) ;;
    development) require_bundle rexy-macos-dev-sandbox launcher kernel initramfs development ;;
    *) echo 'MACOS_SANDBOX must be none, standard or development.' >&2; exit 1 ;;
esac
require_bundle rexy-macos-sandbox launcher kernel initramfs
install_bundle rexy-macos-sandbox kernel initramfs
if [ "$3" = development ]; then
    install_bundle rexy-macos-dev-sandbox kernel initramfs development
fi

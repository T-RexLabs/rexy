#!/usr/bin/env bash
set -euo pipefail

destination=${1:?usage: setup-bend.sh DESTINATION}
case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) platform=darwin-arm64; digest=b2be003b041eb6cfc65326be18f79eb2e0bae2189be79a18c507e661b4b6900b ;;
    Darwin-x86_64) platform=darwin-x64; digest=9229c8bdd0a93f63fa45cc5af5e9e56389ebb620d655920915daf966c6ca561c ;;
    Linux-aarch64) platform=linux-arm64; digest=2f42a6fa34ecdaa71ae105e5fa734f9a07e129d333e45448ab6d2ff03a837570 ;;
    Linux-x86_64) platform=linux-x64; digest=c9ff8d67bd903fb6ad9a26b43d8a62c01021de82a44d55ce4a3dcd4732113d6b ;;
    *) echo 'Bend 2.0.40 has no configured archive for this platform.' >&2; exit 1 ;;
esac
if [[ -e $destination ]]; then
    echo "The Bend installation path already exists: $destination" >&2
    exit 1
fi

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
asset="bend-2.0.40-$platform.tar.gz"
curl --proto '=https' --fail --silent --show-error --location --retry 2 \
    "https://github.com/bendlang/bend/releases/download/v2.0.40/$asset" --output "$scratch/$asset"
(
    cd "$scratch"
    printf '%s  %s\n' "$digest" "$asset" | shasum -a 256 --check
    tar -xzf "$asset"
    [[ $(bend/bin/bend version) == 'bend 2.0.40' ]]
)
mkdir -p "$(dirname "$destination")"
mv "$scratch/bend" "$destination"

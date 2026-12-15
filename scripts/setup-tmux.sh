#!/usr/bin/env bash
# Build the release test driver without upgrading the macOS runner's Homebrew tools.
set -euo pipefail

prefix=${1:?usage: setup-tmux.sh ABSOLUTE_NEW_DIRECTORY}
if [[ "$prefix" != /* || -e "$prefix" ]]; then
    echo "Select a new absolute directory for tmux." >&2
    exit 1
fi

export PATH=/usr/bin:/bin:/usr/sbin:/sbin
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cd "$scratch"

extract_release() {
    local url=$1 digest=$2 archive=${1##*/}
    curl --proto '=https' --fail --silent --show-error --location --retry 2 "$url" --output "$archive"
    printf '%s  %s\n' "$digest" "$archive" | shasum -a 256 --check
    tar -xzf "$archive"
}

extract_release https://github.com/libevent/libevent/releases/download/release-2.1.13-stable/libevent-2.1.13-stable.tar.gz \
    f7e9383b8c0baa81b687e5b5eecc01beefaf1b19b64151d95ed61647fe7a315c
extract_release https://github.com/JuliaStrings/utf8proc/releases/download/v2.12.0/utf8proc-2.12.0.tar.gz \
    a393fbef160835fb315bc3e91ba8d86f7a73a7cec9e6198b6c60b848b498bfeb
extract_release https://github.com/tmux/tmux/releases/download/3.8a/tmux-3.8a.tar.gz \
    fabf29af2d69e2760f3d07aed912f281907290a25ec4459e31e4b8cff154d0c9

(
    cd libevent-2.1.13-stable
    ./configure --prefix="$prefix" --disable-shared --disable-openssl --disable-samples --disable-libevent-regress
    make -j 3 install
)

(
    cd utf8proc-2.12.0
    make libutf8proc.a
    install -m 644 utf8proc.h "$prefix/include/"
    install -m 644 libutf8proc.a "$prefix/lib/"
)

cd tmux-3.8a
CPPFLAGS="-I$prefix/include" LDFLAGS="-L$prefix/lib" ./configure --prefix="$prefix" --enable-utf8proc --disable-jemalloc
make -j 3
mkdir -p "$prefix/bin"
install -m 755 tmux "$prefix/bin/tmux"
"$prefix/bin/tmux" -V

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)-$(uname -m)" in
    Darwin-arm64) platform=aarch64-apple-darwin; digest=84101204e5b8013c9a8d7251766aebdef3e7fa1a3ef040cde44d65b48b8c4056 ;;
    Darwin-x86_64) platform=x86_64-apple-darwin; digest=845ec02452dd233c292be887700ac99a38a697299423081ee0d8ea1a0c961464 ;;
    Linux-aarch64) platform=aarch64-unknown-linux-gnu; digest=00eff3158429b9629abe8748e971f29f99ee53d4cff54a25072cbb15167bdda8 ;;
    Linux-x86_64) platform=x86_64-unknown-linux-gnu; digest=b77993532b253fcbf550996d7716465ec3d734d4e74e7f87bfb65a19add0fb59 ;;
    *) echo 'The audit tool has no configured archive for this platform.' >&2; exit 1 ;;
esac

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
asset="cargo-audit-$platform-v0.23.0.tgz"
curl --proto '=https' --fail --silent --show-error --location --retry 2 \
    "https://github.com/RustSec/rustsec/releases/download/cargo-audit%2Fv0.23.0/$asset" \
    --output "$scratch/$asset"
(
    cd "$scratch"
    printf '%s  %s\n' "$digest" "$asset" | shasum -a 256 --check >&2
    tar -xzf "$asset"
)
audit=$(find "$scratch" -type f -name cargo-audit)
"$audit" audit --file Cargo.lock --json

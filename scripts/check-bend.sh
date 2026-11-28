#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

bend=${BEND_BIN:-bend}
if [[ $("$bend" version) != 'bend 2.0.40' ]]; then
    printf '%s\n' 'The proof fixture requires Bend 2.0.40.' >&2
    exit 1
fi

fixture=crates/harness-runtime/tests/fixtures/assertion
proof=$("$bend" "$fixture/PROOF.bend" --verdict)
printf '%s\n' "$proof"
[[ $proof == 'ALL PROOFS CHECK' ]]

build_dir=$(mktemp -d)
trap 'rm -rf -- "$build_dir"' EXIT
"$bend" "$fixture/check.bend" -o "$build_dir/assertion"
[[ $("$build_dir/assertion" 1 0) == pass ]]
[[ $("$build_dir/assertion" 0 1) == fail ]]
[[ $("$build_dir/assertion" 0 0) == needs_review ]]
HARNESS_ASSERTION_CHECKER="$build_dir/assertion" cargo test --locked -p harness-runtime --test host_workload

#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)" in
    Darwin) backend='Apple Virtualization (Rust development)' ;;
    Linux) backend='Bubblewrap' ;;
    *) printf '%s\n' 'Native TUI acceptance requires macOS or Linux.' >&2; exit 1 ;;
esac

for tool in tmux python3; do
    command -v "$tool" >/dev/null || { printf 'Missing %s\n' "$tool" >&2; exit 1; }
done

fixture=$(mktemp -d "${TMPDIR:-/tmp}/rexy-native.XXXXXXXX")
trap 'rm -rf -- "$fixture"' EXIT
bin="$fixture/bin"
make install DESTDIR="$fixture" BINDIR=/bin

if [[ $(uname -s) == Darwin ]]; then
    export REXY_MACOS_SANDBOX_DIR="$bin/rexy-macos-sandbox"
    export REXY_MACOS_DEV_SANDBOX_DIR="$bin/rexy-macos-dev-sandbox"
    export REXY_MACOS_DEV_CACHE_DIR="$fixture"
    test -x "$REXY_MACOS_SANDBOX_DIR/launcher" || { echo 'Build the standard guest with make macos-sandbox.' >&2; exit 1; }
    test -f "$REXY_MACOS_DEV_SANDBOX_DIR/development" || { echo 'Build the Rust development guest with make macos-dev-sandbox.' >&2; exit 1; }
    export REXY_TEST_TASK_SANDBOX="$REXY_MACOS_SANDBOX_DIR"
else
    export REXY_TEST_TASK_SANDBOX=linux
fi

export REXY_REQUIRE_SANDBOX=1
export REXY_TEST_SERVER="$bin/rexy-server"

"$bin/rexy" --version
"$bin/rexy-server" --sandbox-check | tee "$fixture/sandbox.json"
python3 - "$backend" "$fixture/sandbox.json" <<'PYTHON'
import json
from pathlib import Path
import sys

backend, path = sys.argv[1:]
report = json.loads(Path(path).read_text())
compiler_check = {
    "Bubblewrap": "system compiler and scratch executable",
    "Apple Virtualization (Rust development)": "compiled and executed a C program in guest scratch",
}
if not (
    report["passed"]
    and report["sandbox"]["backend"] == backend
    and compiler_check[backend] in report["checks"]
):
    sys.exit(f"Native qualification did not exercise the compiler with {backend}")
PYTHON

python3 scripts/check-tui-recovery.py "$bin/rexy" "$bin/rexy-server"
python3 scripts/check-tui-recovery.py "$bin/rexy" "$bin/rexy-server" --attached
run_provider_test() {
    local name=$1
    # Sandbox-backed provider tests are ignored by default so that ordinary runs show the skip.
    cargo test --locked -p rexy-server --test providers "$name" -- --exact --include-ignored \
        | tee "$fixture/provider-test.log"
    # Cargo succeeds when a filter selects zero tests.
    grep -Fqx "test $name ... ok" "$fixture/provider-test.log"
}

run_provider_test coding_checks::named_check_resumes_after_restart_and_repairs_a_grouped_patch
run_provider_test autonomous_repository_task_rejects_a_hardcoded_cli_and_repairs_it
if [[ $(uname -s) == Darwin ]]; then
    run_provider_test default_bend_task_builds_a_rust_regression_in_the_private_guest
fi
printf 'Installed native TUI acceptance passed with %s.\n' "$backend"

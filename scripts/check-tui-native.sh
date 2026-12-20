#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)" in
    Darwin)
        backend='Apple Virtualization (Rust development)'
        export MACOS_SANDBOX=development
        ;;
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

REXY_TEST_HOST_CONFINEMENT=1 python3 -B scripts/check-tui-daily.py "$bin/rexy" "$bin/rexy-server"
python3 scripts/check-tui-recovery.py "$bin/rexy" "$bin/rexy-server"
python3 scripts/check-tui-recovery.py "$bin/rexy" "$bin/rexy-server" --attached
run_native_test() {
    local suite=$1 name=$2
    cargo test --locked -p rexy-server --test "$suite" "$name" -- --exact --include-ignored \
        | tee "$fixture/native-test.log"
    # Cargo succeeds when a filter selects zero tests.
    grep -Fqx "test $name ... ok" "$fixture/native-test.log"
}

REXY_TEST_LUA_CONFINEMENT=1 run_native_test lua_runner uses_the_platform_sandbox_where_it_is_required
run_native_test providers coding_checks::named_check_resumes_after_restart_and_repairs_a_grouped_patch
run_native_test providers coding_checks::implementation_proposal_stays_private_until_approved
run_native_test providers autonomous_repository_task_rejects_a_hardcoded_cli_and_repairs_it
if [[ $(uname -s) == Darwin ]]; then
    run_native_test stdio native_automatic_command_runs_without_review_and_keeps_the_live_workspace_read_only
    run_native_test providers default_bend_task_builds_a_rust_regression_in_the_private_guest
fi
printf 'Installed native TUI acceptance passed with %s.\n' "$backend"

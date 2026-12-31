#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

bend=${BEND_BIN:-bend}
if ! version=$("$bend" version) || [[ $version != 'bend 2.0.40' ]]; then
    printf '%s\n' 'The proof checks require Bend 2.0.40.' >&2
    exit 1
fi

check_proof() {
    local proof
    printf 'Checking %s\n' "$1/PROOF.bend"
    proof=$("$bend" "$1/PROOF.bend" --verdict) || {
        printf '%s\n' "$proof" >&2
        return 1
    }
    printf '%s\n' "$proof"
    [[ $proof == 'ALL PROOFS CHECK' ]]
}

assertion=sdk/harness-runtime/tests/fixtures/assertion
completion=sdk/harness-store/tests/fixtures/goal_completion
file=contracts/workspace-file
task=contracts/workspace-task
check_proof "$assertion"
check_proof "$completion"
check_proof "$file"
check_proof "$task"
build_dir=$(mktemp -d)
trap 'rm -rf -- "$build_dir"' EXIT

# A specification that shares the implementation's labels can prove an inversion.
# First check the unmodified copy to distinguish a broken import from a bad law.
mutant="$build_dir/inverted"
mkdir "$mutant"
cp "$task/"*.bend "$mutant/"
check_proof "$mutant"
sed -e 's/True{}: "pass"/True{}: "fail"/' -e 's/False{}: "fail"/False{}: "pass"/' \
    "$task/check.bend" > "$mutant/check.bend"
if cmp -s "$task/check.bend" "$mutant/check.bend"; then
    echo "The verdict mutation did not change the checker" >&2
    exit 1
fi
"$bend" "$mutant/check.bend" -o "$build_dir/inverted-check"
[[ $("$build_dir/inverted-check" a a) == fail ]]
[[ $("$build_dir/inverted-check" a b) == pass ]]
if check_proof "$mutant" > "$build_dir/mutation.log" 2>&1; then
    echo "The task proof accepted inverted verdicts" >&2
    exit 1
fi
cat "$build_dir/mutation.log"
# A tool failure or a missing import is not a successful mutation test.
grep -Fq 'SOME PROOFS FAIL' "$build_dir/mutation.log"
grep -Fq 'Location: remaining_flat' "$build_dir/mutation.log"
echo "The task law rejected the inverted verdict mapping."

"$bend" "$task/check.bend" -o "$build_dir/task-generated.c"
cmp "$task/generated.c" "$build_dir/task-generated.c"
"$bend" "$task/check.bend" -o "$build_dir/task-check"
[[ $("$build_dir/task-check" file file cli cli) == pass ]]
[[ $("$build_dir/task-check" file file cli wrong) == fail ]]
[[ $("$build_dir/task-check" file wrong cli) == needs_review ]]
cargo build --locked -p rexy-server --bin rexy-task-checker
python3 -B scripts/check-task-verdicts.py "$build_dir/task-check" \
    --wrapper "${CARGO_TARGET_DIR:-target}/debug/rexy-task-checker"

"$bend" "$assertion/check.bend" -o "$build_dir/assertion"
[[ $("$build_dir/assertion" 1 0) == pass ]]
[[ $("$build_dir/assertion" 0 1) == fail ]]
[[ $("$build_dir/assertion" 0 0) == needs_review ]]
[[ $("$build_dir/assertion" 1 1) == needs_review ]]
[[ $("$build_dir/assertion" 1 invalid) == needs_review ]]
HARNESS_ASSERTION_CHECKER="$build_dir/assertion" cargo test --locked -p harness-runtime --test host_workload

"$bend" "$completion/check.bend" -o "$build_dir/completion"
HARNESS_COMPLETION_ORACLE="$build_dir/completion" cargo test --locked -p harness-store --lib verification::completion_tests::

"$bend" "$file/check.bend" -o "$build_dir/file-check"
[[ $("$build_dir/file-check" abcd abcd) == pass ]]
[[ $("$build_dir/file-check" abcd 1234) == fail ]]
[[ $("$build_dir/file-check") == needs_review ]]

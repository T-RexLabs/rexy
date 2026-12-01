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

assertion=crates/harness-runtime/tests/fixtures/assertion
completion=crates/harness-store/tests/fixtures/goal_completion
file=contracts/workspace-file
task=contracts/workspace-task
discussions=contracts/platform-discussions
grants=contracts/platform-grants
workflows=contracts/platform-workflows
delivery=contracts/platform-delivery
check_proof "$assertion"
check_proof "$completion"
check_proof "$file"
check_proof "$task"
check_proof "$discussions"
check_proof "$grants"
check_proof "$workflows"
check_proof "$delivery"

build_dir=$(mktemp -d)
trap 'rm -rf -- "$build_dir"' EXIT
"$bend" "$task/check.bend" -o "$build_dir/task-generated.c"
cmp "$task/generated.c" "$build_dir/task-generated.c"
"$bend" "$task/check.bend" -o "$build_dir/task-check"
[[ $("$build_dir/task-check" file file cli cli) == pass ]]
[[ $("$build_dir/task-check" file file cli wrong) == fail ]]
[[ $("$build_dir/task-check" file wrong cli) == needs_review ]]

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

"$bend" "$discussions/check.bend" -o "$build_dir/discussions"
REXY_DISCUSSION_ORACLE="$build_dir/discussions" cargo test --locked -p rexy-platform --bin rexy-platform discussions::tests::home_requires_a_discussion_with_a_started_run

"$bend" "$grants/check.bend" -o "$build_dir/grants"
REXY_GRANT_ORACLE="$build_dir/grants" cargo test --locked -p rexy-platform --bin rexy-platform checks::tests::saved_result_requires_its_current_grant_revision

"$bend" "$workflows/check.bend" -o "$build_dir/workflows"
REXY_WORKFLOW_ORACLE="$build_dir/workflows" cargo test --locked -p rexy-platform --bin rexy-platform workflows::tests::run_modes_pin_the_intended_definition_revision

"$bend" "$delivery/check.bend" -o "$build_dir/delivery"
REXY_DELIVERY_ORACLE="$build_dir/delivery" cargo test --locked -p rexy-platform --bin rexy-platform workflows::delivery::tests::delivery_preserves_the_event_identity_and_requires_current_approval_and_grants

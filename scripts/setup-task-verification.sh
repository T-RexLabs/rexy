#!/usr/bin/env bash
set -euo pipefail
destination=${1:?usage: setup-task-verification.sh ABSOLUTE_DIRECTORY APPROVAL_REFERENCE ABSOLUTE_EVALUATOR}
approval=${2:?supply the owner approval reference for workspace.task revision 1}
evaluator=${3:?supply the path to your approved task evaluator}
case "$destination" in
    /*) ;;
    *) printf '%s\n' 'Use an absolute registry path outside the workspace.' >&2; exit 1 ;;
esac
case "$evaluator" in
    /*) ;;
    *) printf '%s\n' 'Use an absolute path to the approved evaluator.' >&2; exit 1 ;;
esac
[[ ! -e "$destination" && -f "$evaluator" && -x "$evaluator" ]]

cd "$(dirname "$0")/.."
cargo build --locked -p rexy-server --bin rexy-task-checker
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
cp "${CARGO_TARGET_DIR:-target}/debug/rexy-task-checker" "$scratch/rexy-task-checker"
cp "$evaluator" "$scratch/task-evaluator"
python3 - "$scratch" "$approval" <<'PY'
import hashlib
import json
from pathlib import Path
import sys

root = Path(sys.argv[1])

def digest(name):
    return "sha256:" + hashlib.sha256((root / name).read_bytes()).hexdigest()

contract = {
    "schema": 1,
    "id": "workspace.task",
    "revision": "1",
    "goal_kind": "workspace.task",
    "collector": {"id": "workspace-task-v1", "version": "1"},
    "evidence_schema": "workspace-task-v1",
    "required_checks": ["all_conditions"],
    "executable": "rexy-task-checker",
    "verifier_digest": digest("rexy-task-checker"),
    "artifacts": [{"file": "task-evaluator", "digest": digest("task-evaluator")}],
    "approval": {"owner": "local operator", "reference": sys.argv[2]},
}
(root / "registry.json").write_text(json.dumps({
    "schema": 1,
    "contracts": [contract],
    "active": [{"id": contract["id"], "revision": contract["revision"]}],
}, indent=2) + "\n")
PY
mkdir -m 700 -- "$destination"
cp "$scratch/rexy-task-checker" "$scratch/task-evaluator" "$scratch/registry.json" "$destination/"

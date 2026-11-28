#!/usr/bin/env bash
set -euo pipefail
destination=${1:?usage: setup-file-verification.sh ABSOLUTE_DIRECTORY APPROVAL_REFERENCE}
approval=${2:?supply an operator approval reference for workspace.file revision 1}
case "$destination" in
    /*) ;;
    *) printf '%s\n' 'Use an absolute registry path outside the workspace.' >&2; exit 1 ;;
esac
if [[ -e "$destination" ]]; then
    printf '%s\n' 'Choose a new registry directory.' >&2
    exit 1
fi

cd "$(dirname "$0")/.."
bend=${BEND_BIN:-bend}
[[ $("$bend" version) == 'bend 2.0.40' ]]
contract=contracts/workspace-file
proof=$("$bend" "$contract/PROOF.bend" --verdict)
printf '%s\n' "$proof"
[[ $proof == 'ALL PROOFS CHECK' ]]
cargo build --locked -p rexy-server --bin rexy-file-checker

scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
"$bend" "$contract/check.bend" -o "$scratch/file-check"
cp "${CARGO_TARGET_DIR:-target}/debug/rexy-file-checker" "$scratch/rexy-file-checker"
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
    "id": "workspace.file",
    "revision": "1",
    "goal_kind": "workspace.file",
    "collector": {"id": "workspace-file", "version": "1"},
    "evidence_schema": "workspace-file-v1",
    "required_checks": ["content_matches"],
    "executable": "rexy-file-checker",
    "verifier_digest": digest("rexy-file-checker"),
    "artifacts": [{"file": "file-check", "digest": digest("file-check")}],
    "approval": {"owner": "local operator", "reference": sys.argv[2]},
}
(root / "registry.json").write_text(json.dumps({
    "schema": 1,
    "contracts": [contract],
    "active": [{"id": contract["id"], "revision": contract["revision"]}],
}, indent=2) + "\n")
PY
mkdir -m 700 -- "$destination"
cp "$scratch/file-check" "$scratch/rexy-file-checker" "$scratch/registry.json" "$destination/"

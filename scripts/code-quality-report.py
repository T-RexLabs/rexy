#!/usr/bin/env python3
"""Bind an independent, language-neutral code review to exact artifact bytes.

The reviewer, not this script or the work model, decides the rubric results.
Builds and tests are independent observations, not substitutes for review.
"""

import argparse
import hashlib
import json
from pathlib import Path

DIMENSIONS = (
    "layout", "responsibilities", "naming", "complexity", "error_handling",
    "resource_lifetime", "project_conventions", "scope", "functional_correctness",
)


def artifact(workspace, files):
    """Record the exact handwritten files selected by the external reviewer."""
    root = workspace.resolve()
    entries = {}
    for name in sorted(set(files)):
        path = (root / name).resolve()
        relative = path.relative_to(root).as_posix()
        data = path.read_bytes()
        entries[relative] = {
            "sha256": hashlib.sha256(data).hexdigest(),
            "lines": len(data.decode("utf-8").splitlines()),
        }
    if not entries:
        raise ValueError("Select the changed handwritten source and tests")
    encoded = json.dumps(entries, sort_keys=True, separators=(",", ":")).encode()
    return {"files": entries, "artifact_digest": hashlib.sha256(encoded).hexdigest()}


def evaluate(snapshot, review):
    """Fail closed for incomplete or stale reviewer observations."""
    if review.get("artifact_digest") != snapshot["artifact_digest"]:
        raise ValueError("Review does not identify the supplied artifact")
    results = review.get("results", {})
    if set(results) != set(DIMENSIONS):
        raise ValueError("Review must cover every rubric dimension")
    for dimension, result in results.items():
        if result.get("status") not in ("pass", "fail", "unknown"):
            raise ValueError(f"{dimension}: invalid review status")
        if not result.get("note", "").strip():
            raise ValueError(f"{dimension}: missing observation")
        if result["status"] != "unknown" and not result.get("evidence"):
            raise ValueError(f"{dimension}: missing evidence")
        for item in result.get("evidence", []):
            if "path" in item:
                file = snapshot["files"].get(item["path"])
                if not file or not 1 <= item.get("line", 0) <= file["lines"]:
                    raise ValueError(f"{dimension}: invalid source reference")
            elif not item.get("observation", "").strip():
                raise ValueError(f"{dimension}: missing external observation")
    status = {result["status"] for result in results.values()}
    verdict = "fail" if "fail" in status else "unknown" if "unknown" in status else "pass"
    return {**snapshot, "results": results, "grade": verdict}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workspace", type=Path)
    parser.add_argument("files", nargs="+", help="All changed handwritten source and test paths")
    parser.add_argument("--review", type=Path, help="External review JSON with artifact_digest and rubric results")
    args = parser.parse_args()
    snapshot = artifact(args.workspace, args.files)
    if args.review:
        snapshot = evaluate(snapshot, json.loads(args.review.read_text()))
    print(json.dumps(snapshot, indent=2))


if __name__ == "__main__":
    main()

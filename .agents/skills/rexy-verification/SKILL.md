---
name: rexy-verification
description: Verify a Rexy change with the pinned Rust quality gate, native sandbox checks, or Bend proofs. Use when choosing regression cases, reviewing completion evidence, or validating a candidate.
---

# Verify Rexy

Start with the relevant acceptance rule in [Harness acceptance](../../../docs/acceptance.md). For a behavior change, record a concrete counterexample and check it through the normal entry point. Exercise the passing case and the rejected or uncertain case when verification, permissions, or persistence are involved.

Run a targeted `cargo test --locked -p PACKAGE` first, then use `make check`, `make build`, and `make doctor` as described in [Development plan and quality gates](../../../docs/development.md). For a native command sandbox change, run `target/debug/rexy-server --sandbox-check` on the affected platform and record the backend result.

For laws, checkers, or goal completion, run `bash scripts/check-bend.sh` with Bend 2.0.40 on the path or set `BEND_BIN` to the pinned executable. Keep the approved contract revision and evidence identity fixed when comparing a baseline and candidate. A successful Bend proof covers its declared model. The paired Rust and SQLite tests check the implementation on the exercised cases.

Record the exact commands, versions, and observed results. Identify which checks used a local fixture, which used the native sandbox, and which ran in CI.

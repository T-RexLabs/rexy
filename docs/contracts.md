# Goal contracts and Bend

A completion contract names a goal type, gives it an approved revision, defines observable evidence, and states the conditions for a pass. The requester or a designated owner approves the meaning of the contract. The agent can propose amendments. The harness records which revision it used for each run.

## From request to observed result

```text
Request -> approved goal contract -> actions through tool gateway
        -> evidence from target system -> versioned verifier -> verdict
```

The verifier returns Pass, Fail, or NeedsReview. Missing evidence and parse errors cause NeedsReview. A tool or verifier process failure cannot produce Pass. A check must identify the evidence it used so that a reviewer can reproduce its result.

The [local CLI](sdk/cli.md#inspect-durable-state) lists each recorded verification with its attempt, certificate and execution status. From a source checkout, set `task_database` to the exact path of the workspace's main `workspace-*.sqlite3` database in the Rexy state directory. Set `goal_id` to the goal you want to inspect.

```sh
cargo build --locked -p harness-cli
target/debug/harness-cli --db "$task_database" --json verification-executions --goal "$goal_id"
```

A reported Bend result includes the approved artifact digest and the child verdict. If the source changed after a Bend pass, the execution history retains the child verdict and the certificate requires review. A Rust checker, an unreported engine, an unconfirmed response, and an older certificate have distinct results. The command opens the database read-only.

Bend can state and prove precise laws about Bend definitions. Its documented convention uses LAWS.bend for the rules and PROOF.bend for the proofs. The [bundled task checker](../terminal/rexy-server/src/bin/rexy-task-checker.rs) uses [generated C](../contracts/workspace-task/generated.c) from the [Bend check](../contracts/workspace-task/check.bend). [CI checks](../scripts/check-bend.sh) compare the generated code and run the proofs. See the [verification model](verification-model.md#bend-integration-decision) for the pinned tools and evidence boundaries. Include a known accepted and rejected example for each contract.

The Bend project's guide documents `bend PROOF.bend --verdict` as an additional check. Its documentation also states that this check excludes foreign code. A proof over Bend values cannot authenticate a record read from an external service. The Rust evidence collector and the target service form a separate trust boundary.

- [Bend laws and proofs](https://github.com/bendlang/bend/blob/main/guide/GUIDE.md)
- [Bend limitations](https://github.com/bendlang/bend/blob/main/README.md)

## Contract record

```text
contract_id       record-created
revision          approved-v1
requester_scope   resource-owner
evidence_schema   record-created-v1
required_checks   record-present, owner-matches
judgment_policy   incomplete provenance -> human review
```

The record is illustrative. Its implementation must specify the exact data types and the identity of the service that supplied each field.

## Evidence requirements

Define the observation source and evidence schema with the rule. Name which checks a deterministic verifier can decide and which require a human judgment. Include positive, adverse, and uncertain examples for each contract.

## Version promotion

The approved rule and the verifier build are pinned before the agent starts a goal. To change the meaning of completion, create a new revision, review the changed examples, and run the old and new revision on the same evaluation cases. Store the reason for the change. A goal created under an older revision keeps its recorded revision unless the owner explicitly moves it.

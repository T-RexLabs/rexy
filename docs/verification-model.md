# Verification model

A request can contain facts, judgments, and desired actions. The harness should identify which parts have a precise observable rule before it tries to prove or score completion. The verifier checks a typed observation against a pinned contract. The agent proposes actions and may suggest a contract change, but it does not issue its own completion certificate.

## Types of obligation

| Obligation | Example | Suitable check |
|---|---|---|
| State | An approved record exists and has the expected owner | Read the saved records and evaluate a rule |
| Protocol | An API returns an authorized record in the agreed schema | Call the running API and inspect status, data, and access result |
| Temporal | A reply arrives before a recorded deadline | Compare durable timestamps and event order |
| Authority | A person approved a consequential action | Check a recorded decision from the authorized identity |
| Quality | An explanation is clear and useful | Human review or a calibrated rubric |
| Unknown | The user has not specified what result should count | Ask or record NeedsReview |

A contract may combine several obligations. Define pass as satisfying all required obligations. A failed obligation should name the observed counterexample. A missing observation produces NeedsReview. A quality score does not override a failed required state or authority obligation.

## Proof and observation boundaries

There are four statements that must stay distinct:

1. A Bend law has a checked proof about Bend definitions.
2. The executable checker implements the approved completion rule for typed inputs.
3. The Rust collector faithfully converts the external state into those typed inputs.
4. The external system actually committed the state that the collector observed.

The first statement can have a formal proof. The other statements need interface design, testing, provenance, and system guarantees. A final certificate reports the contract revision, verifier build, evidence source and revision, checks performed, and assumptions. Do not label an end-to-end service outcome formally proved merely because a Bend law passed.

Before writing a Bend law, write independent accepted and rejected examples. State the rule against an abstract outcome, then prove the executable checker's relation to that rule. A law that defines correctness as whatever the implementation returns provides no independent constraint. Review the abstract rule and the observation mapping with the goal owner.

## Contract lifecycle

A goal starts with a versioned completion contract. The contract includes required obligations, evidence source, schema, judgment path, and verification executable. Once approved, use its digest for the whole goal. If the requester changes intent, create a new contract revision and an explicit transition of the active goal. Preserve old events and judgments. Re-evaluate the goal on the new revision only with owner authorization.

For self-modifying harness work, the target of evaluation is a candidate build. The approved verifier and scenario suite are loaded from a separate revision. The candidate's own test edits are recorded, but do not change the approved outcome check.

## Bend integration decision

The bundled v14 policy requires an isolated negative example for each host-owned
rule before admission. Only one measured value can change from the passing row.
In a host-owned counterexample, JSON `null` copies the passing observation at
the same position. An all-null row still passes and is rejected as a control.
This shorthand is unavailable in real evidence and in the passing row.
For exact or pattern-based command output, the example must retain the expected
exit code. A failed build cannot demonstrate a content check. A rejected plan can
use the existing single private retry with the same baseline and requirements.
Existing goals retain their contract pins. Explicit registries and worker proposals
keep their existing control requirements.

These are synthetic observations. They can expose a pattern that accepts every
example, but they cannot detect an omitted requirement by themselves. Use the
[independent replays](../evals/task-gate/README.md#replay-the-generated-rules) to
challenge the admitted plan against actual changes.

The task law specifies the literal verdicts separately from the executable.
The proof check inverts both labels in a temporary copy and requires rejection.
The executable checks cover each pattern of equal and unequal values for one
through eight rules, with separate cases for incomplete observations.

CI uses Bend 2.0.40 and Lean 4.34.0 to check the repository's Bend laws with `--verdict`. It also compares the bundled task checker's generated C with the compiler output and checks the Rust and SQLite behavior against reference cases. During a task, Rust runs the installed checker as a separate process. The checker receives typed input and returns a verdict. The TUI install includes the checker. [Development checks](development.md) · [Bundled task contract](../contracts/workspace-task) · [Checker entry point](../terminal/rexy-server/src/bin/rexy-task-checker.rs)

## Example: verify a TUI file task

Default Work does not enter this path. A session requests it with `/verify-task on`, or the broker sets `REXY_TASK_GATE` or `REXY_TASK_REGISTRY`; the contract, collector and certificate below are unchanged.

In the bundled-checker integration test, the request asks Rexy to write `Approved` and a trailing newline to `note.txt`. The fixture starts with `Pending`. A scripted model claims it is done before the file changes. The worker asks the host finalizer to check the outcome. The collector reads the file and the checker rejects the first attempt. The model then edits the file, the collector reads it again, and the checker passes. The test reopens the session and checks that the saved results are identical. [Provider integration test](../terminal/rexy-server/tests/providers.rs)

```mermaid
flowchart TD
    Request["File task and proposed conditions"] --> Qualify["Trusted evaluator qualifies conditions"]
    Qualify --> Goal["Save goal with approved contract pin"]
    Goal --> Ready["Worker asks to verify"]
    Ready --> Observe["Rust collector reads the file"]
    Observe --> Check["Bundled Bend checker evaluates observation"]
    Check -->|"First read: Pending"| Fail["Record failed attempt"]
    Fail --> Edit["Worker repairs the file"]
    Edit --> Ready
    Check -->|"Next read: Approved"| Pass["Record passing certificate and complete goal"]
```

The evaluator checks that the proposed rule accepts a passing example and rejects counterexamples. The collector supplies the actual observation for each attempt. A missing observation or an uncertain action can require review. The certificate records the approved contract and observed evidence for that attempt. The fixture demonstrates the running integration and its failure path. The formal proof covers the modeled Bend rules. [Task finalizer](../terminal/rexy-server/src/tasks.rs) · [Observation collector](../terminal/rexy-server/src/tasks/collect.rs) · [Bend laws and verdict](https://github.com/bendlang/bend/blob/v2.0.40/guide/GUIDE.md)

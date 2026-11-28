# Implementation contract for the first complete harness

Read [vision.md](vision.md) before this release specification. It defines the long-term domain and authority boundaries. This document is the build specification for a general-purpose Rust agent harness. Verify the shared execution and authority boundaries from a clean checkout using [the harness acceptance criteria](acceptance.md).

The harness receives requests from people and systems, persists a goal, schedules agent work, calls tools, collects observed results, verifies the result against an approved contract when the goal is checkable, and reports the final state. Use the same session and scheduling interfaces for all workload integrations. The agent may propose changes to its own code or extensions. A proposed change becomes an installed version only after the approved evaluation and review path accepts it.

## Baseline decisions

| Concern | First implementation |
|---|---|
| Language | Rust, pinned stable toolchain; update the pin in a reviewed change when dependencies require it |
| Persistence | SQLite in a local file with versioned migrations and transactions |
| Execution | One process with asynchronous agent runs; control plane and worker interfaces allow later separation |
| Model | One real HTTP provider adapter using a configured credential, plus a deterministic fake provider for offline checks |
| Tools | Typed Rust gateway with recorded action IDs and host-registered adapters |
| Contracts | Versioned registry; Bend for one checkable goal; ordinary Rust validators for wire formats |
| Evaluation | Deterministic offline scenarios, repeated model trials when credentials are supplied, optional OpenEnv adapter |
| Extensions | Versioned Lua plugin that implements one read-only tool through a restricted API |
| Promotion | Candidate source or plugin is staged; the approved evaluator and a reviewer select the active version |
| Client | Local CLI with JSON output for scripted use and readable progress for interactive use |

These choices give Codex a concrete implementation target. A real data source, public hosting, and a production model credential are integration inputs that a user supplies. The offline acceptance suite needs none of them.

## Required domain model

- A `Request` records the actor, session ID, payload, source, and an idempotency key.
- A `Goal` records the request ID, goal type, owning session, requester, approved contract ID and digest, status, and creation time.
- A `Run` is one worker activation against a session. Runs have IDs, lease tokens, start and end events, and a terminal status.
- An `Attempt` is one try to solve a goal. A failed attempt can be retried without changing the meaning of the goal. The goal has a separate terminal status.
- An `Event` has a monotone sequence per session, origin, kind, timestamp, and a reference to a stored payload.
- An `InboxItem` has a stable message ID and a consumed sequence. Record ingestion into the event history exactly once.
- A `ToolAction` has an action ID, caller authority, typed arguments, state, and a result reference. A timed-out action with unknown external outcome becomes Unknown and must be reconciled before retry.
- `Evidence` includes the goal and action IDs, collector identity, observation time, schema version, and a reference to the source state. The agent's own completion text is never evidence for an external mutation.
- A `Verification` records the approved contract digest, verifier build digest, evidence digest, check results, and one of Pass, Fail, or NeedsReview.
- A `Trial` records a scenario, environment seed, model and harness versions, tool and contract digests, observed state, grade, resource usage, and a replay reference.

Represent goal status and attempt status with separate enums. Validate legal transitions in the domain crate. Only the verifier coordinator may persist a Pass. The current `Goal::record_verdict` is available only in unit tests. Add a production boundary that accepts a recorded result from the approved verifier, including its evidence identity. Define schema versioning and a migration test for each persisted record type.

## State transitions

```text
Goal: Queued -> Active -> AwaitingEvidence -> Completed
                       -> AwaitingEvidence -> NeedsReview
                       -> AwaitingEvidence -> Failed
      Active or AwaitingEvidence -> Cancelled on an authorized request

Run:  Pending -> Leased -> Suspended | Succeeded | Failed | Cancelled

Tool action: Planned -> Dispatched -> Succeeded | Failed | Unknown
```

A rejected check can start a new attempt when the goal owner permits a retry. This creates new events and evidence. It does not erase the earlier failure. NeedsReview can return to Active after a recorded human decision. The scheduler treats messages arriving during a run as inbox items until the next model-call boundary.

## Data and scheduler guarantees

1. Append the inbox item and record its idempotency key in one transaction. A repeated request returns the same request ID.
2. Add an activation record after the inbox write. A periodic reconciler finds pending inbox work with no effective activation.
3. Claim a session with one active lease and a fencing token. Each event append checks the token so a worker with an expired claim cannot append.
4. Append model inputs, finalized model output, tool intent, and tool result as separate typed events. Store large payloads outside event rows by content digest.
5. On crash, resume from the last complete event. If a tool was dispatched with no recorded result, query its result by action ID where the tool supports it. Otherwise mark the action Unknown and request review.
6. Timers and child results enter the same inbox. A recurring timer stores its next due time and a unique occurrence ID.
7. Per-session ordering is guaranteed. Global ordering between independent sessions is not required. Configured concurrency limits bound model calls, tool calls, and evaluation trials.
8. Cancel a goal by recording a cancellation request and stopping new work. For an in-flight external action, record its eventual outcome before reporting a final cancellation state.

A correct recovery test must kill the worker between intent and result and assert that the external effect was not silently repeated. An exactly-once external effect requires the downstream system to support idempotency or reconciliation.

## Worker and tool protocol

The worker obtains a typed `ModelRequest` built from a bounded projection of the durable event stream. Store the projection ID or exact message references with the model response. The provider returns typed text, tool calls, usage, and a finish reason. Cap turns, tokens, time, and parallel tool actions per run. On a limit, save a suspended state and a reason rather than declaring the goal complete.

The gateway validates tool name, schema, actor, goal authority, and action ID before dispatch. It returns typed `Succeeded`, `Failed`, or `Unknown`. Tool implementations cannot mutate the goal registry or verification log. A tool failure can be shown to the agent for recovery. Log a request and its result without recording credentials in event payloads.

The local CLI exposes session admission, message intake, worker operation, lifecycle controls, and inspection. Applications admit checkable goals through the Rust store API. Document CLI exit status and JSON. Readiness checks the database schema, configured provider, and artifacts in any supplied registry.

## Verification protocol

The coordinator passes a versioned observation to a separately built verifier executable. The request includes goal ID, contract digest, evidence schema, and observed values. The response includes a verdict, check IDs, and a bounded diagnostic. Reject unknown fields or versions where their meaning affects the verdict. Enforce process timeout and output limits. A crash, invalid response, mismatched digest, or absent evidence yields NeedsReview and an error event.

The Bend assertion test has laws and proofs for pass, fail, and review. Conflicting assertion flags require review. The Bend goal-completion model also checks when a verdict can be recorded. Recording requires a goal awaiting verification and evidence bound to that goal, its current attempt, and its pinned contract. A pass requires confirmation of the source revision before it can complete the goal. The Rust tests apply these cases to the coordinator and the SQLite write path.

Run `bash scripts/check-bend.sh` with the pinned Bend version to check the proofs and run the corresponding Rust tests. The goal-completion model runs in tests. The Rust coordinator continues to record verdicts in normal operation. Keep the contract approval record outside the candidate extension's write path. Review the rule and evidence schema together.

Bend documents `LAWS.bend`, `PROOF.bend`, and `bend PROOF.bend --verdict`. Its proof guarantee applies to Bend semantics. It does not prove the Rust evidence collector or external API. The first implementation records that boundary in its verification result.

- [Bend laws and verdicts](https://github.com/bendlang/bend/blob/main/guide/GUIDE.md)
- [Bend limitations](https://github.com/bendlang/bend/blob/main/README.md)

## Extensions and self-change

A plugin manifest includes ID, version, API version, declared capabilities, entry point, digest, and owner. A plugin exchanges typed values through its approved gateway adapter. It cannot access the event database, secrets, filesystem, or network directly. Run Lua in a separate restricted process with a memory limit, execution limit, deadline, and per-call cancellation. The process receives only the capabilities granted by the gateway. Do not treat Lua language restrictions as the sole isolation boundary.

Changes to Rust core, prompts, tools, plugins, or Bend contracts are proposals. Build each proposal from a pinned revision in a disposable workspace. Run the quality gate and offline evaluation suite against the approved evaluator. Compare against the active version on the same scenarios. Record a reviewer decision before switching the active version. Preserve a rollback version and migrate stored data before activation. During a goal, keep the tool, plugin, and contract versions pinned to that goal's recorded versions.

The mlua API has a safe library subset and memory and instruction controls. Use these for additional limits within the isolated plugin process, and test the exact selected Lua implementation.

- [mlua runtime controls](https://docs.rs/mlua/latest/mlua/struct.Lua.html)

## Out of scope for the first release

Multi-host scheduling, public cloud deployment, training model weights, a general app store, arbitrary remote code execution, and automatic promotion of the harness's own changes have no first-release acceptance gate. Their interfaces must allow later additions. The host must be able to add a workload through the shared admission, execution, and verification interfaces.

# Evaluate a harness integration

An evaluator supplies a controlled starting state, authenticated requests, available capabilities, expected observations, and an independent test or grader. The production host supplies the same runtime interfaces it uses outside evaluation.

Replay trials in fresh state. Use identical fixture revisions, provider settings, tool permissions, and approved contract pins when comparing candidates. Repeat stochastic model calls when authorized. Keep private evaluation variants outside the candidate's control.

An embedding host can use `harness_runtime::evaluation::compare` to run the same inputs through a baseline and a candidate. The host supplies fresh state and a trusted evaluator for each trial. The result retains both observations and flags candidate completion claims that failed verification. Use `ComparisonReport` to retain the proposed change, pinned identities, paired runs, metered usage, and evidence records. Use `ReviewDecision` to record which generation an operator activated. A report's eligibility is a result of evaluation. Activation is a separate operator action.

Record attempts, verified completion, false completion, recovery, uncertainty, time, model and tool calls, and metered usage. Distinguish the result from any model-authored claim. Assess answer quality separately when saved external state cannot establish it.

A no-change control should match the baseline. A deliberately weakened candidate should change an outcome or measured property. Keep a replay of an observed regression so a later fix can be checked against the same starting point. [Acceptance criteria](acceptance.md)

## Built-in evaluation paths

| Check | TUI training | Platform seeded suite |
|---|---|---|
| Performance | Compare model and tool calls, reported tokens, and elapsed time for each case. | Record HTTP requests, provider writes, and elapsed time for each case. |
| Precision | Check that the completion response agrees with the observed file result. | Check the selected card type and attendee. |
| Correctness | Apply the approved Bend checker to the expected and observed file contents in fresh fixtures. | Apply the bundled Bend checker to results from the booking API, provider state, duplicate request, and receipt. |

The TUI compares both profiles on a development case and a held-out case. Rexy makes the candidate available for export and use in a new session when it passes both checks in both cases and fixes at least one failure the baseline had. The existing promotion rule still applies to workspace-wide guidance. [TUI training commands](rexy.md#train-a-portable-profile)

The persistent platform host runs a generated workplace at startup and once per day while it is running. It uses its normal APIs and worker in an isolated instance with synthetic connections. The suite measures deterministic calendar routing and booking. Its timing history is informational and its reports contain no live-model quality score. [Platform evaluation commands](../crates/rexy-platform/README.md#evaluation)

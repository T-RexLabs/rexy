# Evaluate a harness integration

An evaluator supplies a controlled starting state, authenticated requests, available capabilities, expected observations, and an independent test or grader. The production host supplies the same runtime interfaces it uses outside evaluation.

Replay trials in fresh state. Use identical fixture revisions, provider settings, tool permissions, and approved contract pins when comparing candidates. Repeat stochastic model calls when authorized. Keep private evaluation variants outside the candidate's control.

An embedding host can use `harness_runtime::evaluation::compare` to run the same inputs through a baseline and a candidate. The host supplies fresh state and a trusted evaluator for each trial. The result retains both observations and flags candidate completion claims that failed verification. Use `ComparisonReport` to retain the proposed change, pinned identities, paired runs, metered usage, and evidence records. Use `ReviewDecision` to record which generation an operator activated. A report's eligibility is a result of evaluation. Activation is a separate operator action.

Record attempts, verified completion, false completion, recovery, uncertainty, time, model and tool calls, and metered usage. Distinguish the result from any model-authored claim. Assess answer quality separately when saved external state cannot establish it.

A no-change control should match the baseline. A deliberately weakened candidate should change an outcome or measured property. Keep a replay of an observed regression so a later fix can be checked against the same starting point. [Acceptance criteria](acceptance.md)

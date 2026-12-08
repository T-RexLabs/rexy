# Code with intent in the Rust harness

The reference uses *intent group* for statements that carry out one operation or decision. A function's *responsibility* is the operation its caller asks it to perform. Apply these terms when writing or reviewing handwritten code. The harness uses *goal* for an outcome that a requester wants the system to achieve. These terms operate at different levels. [Reference edition](https://code-intent-evidence.emilsoderling.chatgpt.site/)

## Authoring and review

1. Before a change, read the local instructions and inspect representative files, formatter, lint settings and local and CI commands. Run the existing checks to obtain a baseline. Scope readability edits to handwritten project code. Exclude generated, vendored and third-party files.
2. Name each changed function's responsibility in one sentence. Keep an operation, its inputs and its error handling together. Keep temporaries close to use. Put independent statements on separate lines. Keep related declarations together. Do not compress source to fit a tool payload; split the patch instead. Use conventional multiline control flow and a blank line between unrelated groups. Use named intermediate values when a dense expression hides the steps.
3. Extract a function when it owns a distinct operation with a useful name. A small guard and the mutation it protects can share a function. Comments should explain a constraint or decision that the code alone cannot convey.
4. For a readability-only change, preserve public behavior, interfaces, error propagation and existing security or accessibility controls. Review evaluation order, Rust moves and borrows, transaction and guard lifetimes, and each async suspension point. Recheck those boundaries after extraction.
5. Run the behavioral tests and the existing quality command. Record the changed functions reviewed, what the tools checked, and any scoped exception with its reason. Add a behavioral test when a structural change introduces a concrete regression risk.

## Examples from the harness and Platform

**Goal transition, implemented today.** In `crates/harness-core/src/lib.rs`, `Goal::transition` checks the old status before it assigns the new one. Its responsibility is to apply one legal state transition. Keep the early error and the guarded assignment together. The existing repeated-start test checks that rejection leaves the goal in its previous state.

**Tool dispatch.** The gateway validates the call, records the intent, dispatches the adapter, and records the outcome. The store commits the intent before control passes to the adapter. Keep that transaction boundary visible when extracting functions. If the worker stops after dispatch, recovery uses the recorded action ID to reconcile the outcome. [Gateway](../crates/harness-runtime/src/gateway.rs) · [Store transaction](../crates/harness-store/src/actions.rs) · [Killed-worker test](../crates/harness-runtime/tests/gateway.rs)

**Platform navigation.** A discussion read belongs to the visit that started it. A later visit can use the same URL. Before applying the result or reporting an error, check that the original visit is still current. Keep this decision separate from drawing the conversation. The web check parses the modules and runs deferred-response tests. Use the built-in Browser to check the URL, focus, active navigation link, and Back and Forward behavior. Record those observations separately. [Navigation](../crates/rexy-platform/web/navigation.js) · [Web checks](../crates/rexy-platform/scripts/check-web.sh) · [Browser review](../crates/rexy-platform/docs/ux-review.md)

## Automated checks and review evidence

Run `./scripts/quality.sh` locally and use the same entry point in CI. The current script checks rustfmt layout, the selected compiler and Clippy lints, behavior tests and rustdoc warnings. Reviewers decide whether a group has a coherent purpose. A successful lint run alone cannot establish that judgment. For a new rule, identify the gap, verify support in the pinned tools, and document the reason. Preserve stricter existing checks and scope any exception to its cause. The reference treats numeric thresholds and exact spacing as repository policy. This starter adds no function-length threshold.

For the implementation report, include one example of a responsibility decision and any meaningful ownership or resource-lifetime check alongside the tool results. Use the following sources when updating this policy. [General instructions](https://code-intent-evidence.emilsoderling.chatgpt.site/prompts/general-instructions.md) · [Rust instructions](https://code-intent-evidence.emilsoderling.chatgpt.site/prompts/rust.md)

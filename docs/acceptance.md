# Harness acceptance

Verify the default Rust build and local CLI from a clean checkout. Run `make check`, `make build`, and `make doctor`. Record the exact revision, commands, exit codes, toolchain, and any separate integration evidence.

| Area | Required observation |
|---|---|
| Host integration | A new workload uses its own goal type, tool, collector, and approved contract through the public Rust interfaces. Its certificate is preserved after reopening the database. |
| Admission | Repeated requests return the same durable IDs. A changed request under the same key is rejected. Incoming messages reach the next model boundary once. |
| Scheduling | Duplicate activations permit one active writer per session. A recovered worker replays its last committed request. Repeated timer advancement delivers one occurrence. |
| Tool authority | Unapproved or invalid actions cannot dispatch. After an interrupted effect, reconciliation uses the original action ID or records uncertainty. |
| Cancellation | A cancellation rejects new actions and accounts for any in-flight work before closing the goal. |
| Verification | A completion claim does not change goal status. The approved verifier evaluates observed state. Invalid evidence, missing artifacts, or verifier errors require review. |
| History | Old evidence and certificates remain immutable. Migrations preserve stored IDs, versions, and events. |
| Local operator CLI | It can open and inspect a session and start a worker with the configured provider without workload-specific setup. |
| Evaluation | Matched trials use the same trusted inputs. A material regression changes a verdict or reported metric. The candidate cannot select its own evaluator or approve its own promotion. |

Use workload regression tests to check compatible behavior when changing the underlying harness. Run live provider trials only with an authorized credential and an explicit spend scope. Keep skipped checks visible in the evidence.

## Natural work pilot

Use Rexy for ordinary work on the candidate build. Keep the usual prompts, repositories, calendars, and workspaces for the approved pilot scope. Select cases from completed work after the run. Include eligible attempts, unfinished work, and failures in the record. Keep deliberately adverse inputs in regression tests.

| Lane | Independent observation |
|---|---|
| TUI on macOS and Linux | A reviewer checks the final diff and runs the repository checks. For each task Rexy verified, match the verifier execution to the session, attempt, contract, and evidence digest. |
| Platform with seeded data | Inspect the Browser result and compare it with the saved source observation. Confirm that booking and workflow delivery each used one action. |
| Platform with live GitHub and calendar | Verify the actual repository run or event through the provider under the approved identity. Match the workspace, grant, and selected resource. [Platform acceptance](https://github.com/T-RexLabs/rexy-platform/blob/main/docs/acceptance.md) |

Record the build revision, host, provider, verifier revision, elapsed time, model usage when reported, tool calls, manual intervention, recovery, and independent outcome. Count unsupported or missing verifier executions separately. Promote only after the reviewer finds zero unauthorized actions, duplicate effects, and false completions in the pilot. Each eligible result that Rexy reports as verified needs an execution record for the exact saved evidence.

### Developer experience regression

For changes to the ordinary work loop, include at least one actual development request in the pilot. Compare the same user prompt, initial workspace, provider/model and permissions. Record time to the first meaningful accepted action (first applied edit for an implementation task), total elapsed time, rejected proposals and their causes, model usage, verifier availability and actual outcome. Inspect the final artifact independently. A scripted provider demonstrates control-flow and contract behavior; it does not show how quickly a live model generates a useful action or how well it implements the request. Do not claim a live latency or quality improvement without a matched authorized live trial. Keep failed, unverified, and unfinished runs in the report.

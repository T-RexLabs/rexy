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

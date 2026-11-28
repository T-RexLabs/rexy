# Extension and improvement strategy

The harness must gain new behavior without changing the meaning of existing goals. It extends through versioned capabilities. A new model adapter, tool, evidence collector, verifier, context strategy, or goal template declares an interface version and a digest. A goal pins the versions it uses. An agent may draft code or configuration for a candidate version. The approved evaluator and reviewer select what becomes active.

## Extension classes

| Kind | Can do | Cannot do directly |
|---|---|---|
| Tool adapter | Read or mutate a named external system under gateway authority | Write goal completion or change permissions |
| Evidence collector | Read an identified external state and emit typed observations | Declare the observation to pass its own contract |
| Context provider | Select information for a model request | Rewrite raw session history |
| Model provider | Turn a typed request into model output and usage | Execute a tool without the gateway |
| Goal template | Propose contract selection and initial inputs | Change an approved contract revision |
| Verifier | Check typed evidence under an approved contract | Load candidate-authored law as an approved revision |

Design extension APIs around their authority. A read-only adapter receives scoped input, a deadline, and a bounded response. For an adapter that mutates state, declare idempotency and reconciliation behavior.

## Self-change lifecycle

1. Record a problem from a failure, user correction, tool error, or repeated review outcome.
2. Create a candidate change with a stated goal and a specific expected improvement.
3. Build the candidate in a disposable environment. Record all changed code, instructions, contracts, and extension versions.
4. Run approved quality gates and evaluations. Use the same model version and scenario set as the baseline.
5. Compare outcomes per scenario family, false completions, recovery, time, and cost. Keep individual traces, not only an aggregate score.
6. Review changes to domain meaning, authority, data schema, contracts, or the evaluator as separate decisions.
7. Activate the reviewed version for new goals. Existing goals retain pinned versions or receive an explicit migration.
8. Monitor the result and restore the previous active version if the new one regresses.

Automatic drafting and local testing are part of self-change. The first release requires an explicit promotion decision. A future auto-promotion rule must itself be independently evaluated and approved.

## Learning from runs

Collect failure reports and user corrections with origin and consent recorded. Group similar failures. Add representative cases to the regression suite after their expected behavior is reviewed. Run ablations for prompts and plugins so an old instruction that no longer helps can be removed. Keep a held-out set for release decisions and version it outside the candidate's workspace.

OpenEnv can host resettable environments while the Rust harness keeps its own loop. Trainable open models can later use reward-labeled traces through Harbor. With a hosted model, improve the harness configuration, tool APIs, scheduling, and context policy first. Training the model weights is a separate project with its own dataset and evaluation decisions.

- [OpenEnv harness paths](https://huggingface.co/docs/openenv/main/tutorials/harnesses)
- [Uber skill ablation](https://www.uber.com/us/en/blog/optimizing-ubers-agent-skills/)
- [Lovable learning from production friction](https://lovable.dev/blog/we-gave-our-agent-a-vent-tool)

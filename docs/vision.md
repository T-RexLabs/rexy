# System vision

The harness is a durable system that accepts human and system requests, gives an agent controlled ways to act, and accounts for the result. Rust owns the lifecycle and authority. Models propose decisions and actions. Extensions add capabilities. Independent checks establish what can be established about the final state. The harness can propose and test changes to itself without allowing a candidate to certify its own promotion.

A host can use the same session and scheduling system for human dialogue and machine-originated requests. Each workload supplies its own tools, request policy, and approved conditions for completion.

## Meaning of the main terms

| Term | Meaning | Lifetime |
|---|---|---|
| Request | A message or event delivered by a person or system | Immutable once admitted |
| Session | The continuing history of interaction and work | Can span many requests and goals |
| Goal | An outcome that the requester wants achieved | Until completed, cancelled, or closed for review |
| Completion contract | An approved description of what counts as success, the required observations, and any human decision | Versioned and pinned to a goal |
| Obligation | A check within a contract, such as a saved record, permission rule, or human sign-off | Until satisfied or resolved |
| Plan | The agent's proposed route to a goal | Can change as evidence arrives |
| Attempt | One period of action toward a goal | Can fail while the goal stays open |
| Action | A call through the gateway that may read or change an external system | Identified so retries can be reconciled |
| Evidence | An observation collected from a defined source | Immutable after collection |
| Verdict | The verifier's result for one contract revision and evidence set | Immutable, with later corrections appended |

A conversation request may need only an answer. It becomes a goal when the user asks for an outcome that the harness must track, with a result that can be observed. A session may own several goals. A goal may need several attempts. The model can replace a plan at any time while the approved completion contract stays pinned.

These terms describe the harness domain. The [source-code readability policy](intent-integration.md) applies at the level of functions and groups of statements. It guides how to express a goal transition or a tool action in Rust.

## Two operational loops

The responsibility areas below implement two loops, not separate agent workflows.

**Main loop.** Interpret the request in its current session: identify task type, goal membership, constraints, and the intended outcome. Keep a short, revisable plan and the next useful action. The selected mode limits both available tools and permitted effects; it does not change the meaning of the goal. Each iteration validates the proposed tool call and its authority, dispatches an allowed action, records the observed result, and adapts the plan. Escalate to the operator only for a decision or authorization that is necessary. For checkable goals, use independent observations and the pinned contract before marking completion. An invalid check or unavailable environment is not a product failure. Model claims, run status, and independent goal verdicts remain distinct.

**Improvement loop.** After a run or goal attempt settles, use its durable trajectory, actual outcome, verifier result, and any independent quality grade to identify the first relevant failure and its cause. Distinguish a missing capability, incorrect tool contract, weak context, poor model decision, and faulty verifier before proposing a change. Reuse the existing workspace guidance and matched-trial workflow. Compare the candidate with the baseline on the same starting state and retain adverse and held-out cases. A candidate cannot approve its own promotion. Learning does not hold up useful action in the main loop, and a run with no justified improvement needs no additional model call.

## Four long-lived planes

```mermaid
flowchart TD
    A["Clients and incoming events"] --> B["Control plane"]
    B --> C["Agent execution"]
    C --> D["Tools and external systems"]
    D --> E["Evidence and verification"]
    E --> B
    B --> F["Evaluation and version promotion"]
    F --> B
```

**Control plane.** Owns sessions, goals, inboxes, timers, scheduling, leases, versions, and authorization decisions. It does not delegate a goal's terminal state to a model response.

**Execution plane.** Builds a bounded model context from durable history, runs a model, and calls tools through the gateway. Runs can stop and resume. A model provider is one adapter among others.

**Verification plane.** Collects observations from the system changed by an action. It evaluates obligations against a pinned completion contract. A formal proof can support a checkable rule, but the collector and external system remain separate trust assumptions. Inconclusive evidence leads to review.

**Evaluation plane.** Runs candidate harness versions against resettable scenarios and reports outcome, recovery, quality, and cost. It can recommend a change to prompts, tools, scheduling, or code. An approved evaluator and release process select the next active version.

Each plane has its own input and output type. Store references to large data instead of passing mutable shared objects. A local first release can run these planes in one deployment. Keep the interfaces clear so the scheduler, model runner, and sandbox can later move to different processes.

## Invariants that shape the code

1. The agent can claim progress. Only a verdict tied to collected evidence can mark a checkable goal complete.
2. An agent-authored plan or summary cannot become the evidence for its own external action.
3. A session history can be reconstructed after a worker crash. Model context is a derived view, not the only record.
4. A duplicate wake-up cannot create a second active writer for a session.
5. A tool action can be retried safely only when its result can be reconciled by ID. An unknown external outcome stays explicit.
6. Every goal pins the completion contract and extension versions that governed it. A later policy version cannot silently reinterpret an earlier outcome.
7. A candidate harness version cannot replace its own approved verifier or decide its own promotion.
8. Every status report can be traced to the request, actor, actions, observed state, and contract revision that produced it.

These are behavioral requirements. A generic trait, a large number of crates, or a green test suite does not establish them without end-to-end checks.

## Architecture for growth

Organize the Rust workspace by authority and behavior, then by adapter. A possible structure is below. Create a crate when it provides a stable boundary with its own tests and dependencies; begin with modules if splitting crates adds ceremony.

```text
crates/
  domain/          goal, request, session, event, obligation, typed IDs
  store/           transactions, migrations, inbox, event and activation records
  control/         scheduler, claims, timers, recovery, lifecycle commands
  execution/       agent loop, context projection, model provider interface
  gateway/         authority checks, typed tool registry, action reconciliation
  verification/    evidence collection, contract registry, Bend runner, verdicts
  evaluation/      scenario reset, trials, graders, version comparison
  extension/       plugin manifest, restricted Lua runner, capability bridge
  cli/             interactive and machine-readable entry points
```

The dependency direction is inward. Domain types know nothing about SQLite, Bend, Lua, or model providers. The orchestration layer calls ports for storage, models, tools, and verification. Adapter crates implement those ports. The CLI assembles implementations. Put the verdict write behind the verification coordinator so an external plugin cannot bypass it. Revisit this structure after two complete scenarios. Do not create all crates as empty shells.

## How the system evolves

The host registers new workload behavior through shared execution and verification interfaces. Exercise the full path from admission through recovery and outcome delivery. Run a proposed self-change against the approved evaluation suite before it can become active.

Keep a short design decision record for changes that alter core meaning, persisted data, authority, contract semantics, or deployment topology. Each record states the reason, considered trade-offs, and migration. Update the system vision when an accepted decision changes it. Evaluation cases remain executable examples of the design.

## Sources informing the vision

Lovable separates trajectory, inbox, and activation. Anthropic separates session, harness, and sandbox. OpenAI exposes one core harness through multiple clients. Uber versions and evaluates shared skills. These provide examples of stable boundaries. The four-plane organization and the domain terms above are design choices for this project.

- [Lovable agent architecture](https://lovable.dev/blog/how-lovable-agents-work-together)
- [Anthropic managed agents](https://www.anthropic.com/research/managed-agents)
- [OpenAI Codex App Server](https://openai.com/index/unlocking-the-codex-harness/)
- [Uber skills at scale](https://www.uber.com/us/en/blog/optimizing-ubers-agent-skills/)
- [Codex agent loop](https://openai.com/index/unrolling-the-codex-agent-loop/) — repeated inference, tool dispatch and observation.
- [Claude Code execution modes](https://code.claude.com/docs/en/how-claude-code-works) and [OpenCode agents](https://opencode.ai/docs/agents) — separate guidance and allowed capabilities.
- [Pi agent core](https://github.com/earendil-works/pi/blob/main/packages/agent/README.md) — one execution loop with tool lifecycle boundaries.
- [Hermes Agent skills](https://github.com/NousResearch/hermes-agent) — learning from prior work; Rexy retains separate candidate evaluation and promotion.
- [Anthropic agent evaluation](https://www.anthropic.com/research/demystifying-evals-for-ai-agents) — grade the actual outcome, inspect trajectories, and distinguish agent defects from grader and environment defects.

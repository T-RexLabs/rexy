# Rexy architecture

Rexy is a Rust framework for running agents with durable history, controlled tool use, and independent checks of outcomes. The terminal and the separately maintained browser Platform show two ways to host this framework. Platform documentation requires access to its repository.

```mermaid
flowchart TD
    TUI["Rexy TUI"] -->|"Local JSON-RPC"| Server["Rexy server"]
    Browser["Platform browser UI"] -->|"HTTP and server-sent events"| Platform["Rexy Platform host"]
    Server --> Runtime["harness-runtime"]
    Platform --> Runtime
    CLI["harness-cli or your Rust host"] --> Runtime
    Runtime --> Store["harness-store and SQLite"]
    Store --> Core["harness-core domain types"]
```

Each host opens its own store. The diagram shows shared crates, not a shared server or database. The Platform embeds the framework in its own process. The TUI sends requests to a separate local process that embeds it.

| If you want to understand | Start here |
|---|---|
| How a terminal message reaches the worker, how Auto chooses a model and how tools access files | [TUI architecture](tui-architecture.md) |
| How a browser draft, connected event, or workflow reaches execution | [Platform architecture](https://github.com/T-RexLabs/rexy-platform/blob/main/docs/platform-architecture.md) |
| How a report links to its evidence | [Investigation sources](https://github.com/T-RexLabs/rexy-platform/blob/main/docs/platform-architecture.md#from-an-investigation-to-its-sources) |
| How to check whether a command can change the live workspace | [Command execution](rexy.md#where-commands-run) |
| How to embed the worker and store in a Rust application | [Framework integration](integration.md) |
| How a run resumes and uncertain effects are handled | [Durable execution](runtime-design.md) |
| How observations, Bend proofs, and completion certificates fit together | [Verification model](verification-model.md) |

## Framework and host responsibilities

| Component | Responsibility |
|---|---|
| [`harness-core`](../crates/harness-core/src/lib.rs) | Defines goal identity, contract pins, and lifecycle states. |
| [`harness-store`](../crates/harness-store/src/lib.rs) | Persists requests, events, activations, leases, actions, and verification certificates in SQLite. |
| [`harness-runtime`](../crates/harness-runtime/src/lib.rs) | Projects context, calls the selected model, dispatches validated tool calls, and invokes the host's finalizer where configured. |
| Host application | Authenticates actors, selects capabilities and contracts, supplies tools and collectors, and chooses how to present the result. |
| [`harness-cli`](../crates/harness-cli) | Provides a local command-line host for running and inspecting the framework from scripts. |

A session holds the conversation and can contain several goals. A run is one period during which a worker holds the session lease. A goal is a checkable outcome and can span several runs or attempts. An ordinary conversation reply can finish a run without creating a goal. [System vision](vision.md)

## Core records

| Record | Required data | Owner |
|---|---|---|
| Goal | ID, requester, goal type, approved contract revision, status, session ID | Goal registry |
| Event | Session ID, ordered sequence, kind, actor, time, payload reference | Event store |
| Inbox item | Message ID, destination session, payload, delivery position | Inbox |
| Activation | Destination session, reason, wake time, status | Scheduler |
| Tool action | Action ID, requester, tool version, input reference, outcome reference | Tool gateway |
| Verification | Goal ID, contract revision, verifier build, evidence reference, verdict | Verifier coordinator |
| Trial | Scenario and seed, full version set, final state, grades, cost | Evaluation service |

Treat model context as a view of the event history. Keep the event history durable so the harness can resume after context truncation or worker failure. The event log records what the model saw and what tools did. A separate inbox receives new messages at any time. Transfer inbox messages into the session history at the start of a run or between model calls. An explicit deferred follow-up remains in the durable inbox until a successful run boundary with no active goals; it is not delivered as steering or used to suppress a repair. Release it and schedule its wake-up in the same transaction that closes the run.

`harness-core` defines goal identity, pinned contract revisions, and lifecycle states. The SQLite store records a verification certificate, event, and goal transition in one transaction. The approved coordinator owns this write path.

The model can propose a reply or tool call. The host chooses which tools to expose, and the gateway validates each call. If a goal needs verification, the approved contract determines what the collector observes and what the checker judges. The resulting certificate identifies the evidence and contract for that attempt. [Workload boundary](decisions.md#workload-boundary)

## Scheduling and recovery

1. Append an incoming message to the inbox as a durable write.
2. Request an activation for the destination session. The activation contains an ID and a reason; the inbox holds the message itself.
3. Claim one writer for that session. A duplicate activation can wake a worker, but only the claim holder may append session events.
4. Move pending inbox messages into the session event stream at a model-call boundary and record their source message IDs.
5. Write a tool-call intent before execution and an outcome after execution. Use a stable action ID for repeatable calls. For a non-idempotent external action, query its status by action ID before retry.
6. At an iteration boundary, persist the current state and release the claim. A new worker can resume from the last complete event.
7. A reconciler periodically finds an inbox item or incomplete run that lacks an effective activation and wakes it again.
8. Record timer events the same way as other inbox arrivals. Stop a recurring timer when its goal closes.

Start with a single Rust process and a durable local database. Keep the event and scheduler interfaces stable when moving to separate processes. Run a controlled crash test after the first tool-call intent and verify that the action occurs at most once.

Lovable describes separate inboxes and trajectories, activations, exclusive writers, and a reconciler. Anthropic describes durable session logs and replaceable harness workers. These are design references.

- [Lovable agent control plane](https://lovable.dev/blog/how-lovable-agents-work-together)
- [Anthropic managed agent interfaces](https://www.anthropic.com/research/managed-agents)

## Host assembly

The host selects a model provider, request policy, approved contract registry, and tool adapters. Goal types are stable workload identifiers. The verifier finalizer selects a collector from the exact contract pin. The default CLI hosts text sessions. Applications can use the same components in their own transports and processes. [Integration guide](integration.md)

## Extension boundary

Hosts register tools and collectors through the Rust interfaces. In the terminal host, skills can supply context and configured MCP servers can supply allowed read-only tools. The host controls which extensions it loads. A tool declares how the model reaches it: core tools are always offered, extension tools are offered directly while few and otherwise found with `tool_search`, and skills are read through one `skill.load` tool whose description carries their index. This changes only what the model is shown. The session still pins every tool version, and the worker validates and authorizes every call against those pins. The [implementation specification](implementation-spec.md#extensions-and-self-change) describes the broader extension and promotion design. [Terminal extension configuration](rexy.md#skills-plugins-and-mcp)

When implementing the coordinator, review the code that persists intent, dispatches a tool and records the result as distinct operations. The [Rust review examples](intent-integration.md) explain how to check transaction lifetimes at this boundary.

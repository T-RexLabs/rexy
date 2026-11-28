# Harness architecture

Read [the system vision](vision.md) for the domain model and long-term module boundaries. This page describes the runtime and its host boundary. [Runtime design](runtime-design.md) gives scheduling detail, and [verification model](verification-model.md) gives the proof boundary.

The product is a general-purpose agent harness written in Rust. It accepts requests from people and systems. A goal represents the outcome that the requester wants. One session can hold several goals, and one goal can span several agent runs. Hosts provide workload behavior through the Rust integration interfaces. [Workload boundary](decisions.md#workload-boundary)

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

Treat model context as a view of the event history. Keep the event history durable so the harness can resume after context truncation or worker failure. The event log records what the model saw and what tools did. A separate inbox receives new messages at any time. Transfer inbox messages into the session history at the start of a run or between model calls.

`harness-core` defines goal identity, pinned contract revisions, and lifecycle states. The SQLite store records a verification certificate, event, and goal transition in one transaction. The approved coordinator owns this write path.

## Components and interfaces

| Component | Input | Output |
|---|---|---|
| API | User message, system event, scheduled request | Goal or inbox message |
| Control plane | Inbox update, timer, child result | Activation |
| Scheduler | Activation and worker availability | Exclusive run claim |
| Agent worker | Session history, pending messages, selected tools | Model and tool events |
| Tool gateway | Typed action and caller identity | Tool result and audit event |
| Evidence collector | Goal type, target system, action IDs | Typed observed result |
| Verifier coordinator | Approved contract and observed result | Pass, fail, or needs review |
| Evaluation service | Scenario, seed, harness version | Trial trace and grades |

The model may propose plans, tool calls, messages, and candidate extensions. The control plane owns scheduling. The tool gateway owns permission checks and action IDs. The verifier coordinator loads an approved contract. No agent-written completion message directly changes a goal to Completed.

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

A later plugin system can add tools, context providers, goal templates, and evidence collectors. Each extension will declare a version and capability set. The Rust gateway will invoke it with typed requests, action IDs, and per-goal authority. Version changes enter evaluation as candidate changes. The agent may propose a change to the harness or an extension. The running verifier uses an approved version to assess that proposal.

Register tools and collectors by name and revision. The host can use a separate constrained process for extensions that require isolation. The manifest, gateway, and process boundaries are specified in [implementation-spec.md](implementation-spec.md).

When implementing the coordinator, review the code that persists intent, dispatches a tool and records the result as distinct operations. The [Rust review examples](intent-integration.md) explain how to check transaction lifetimes at this boundary.

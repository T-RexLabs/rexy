# Rexy Platform architecture

Rexy Platform is the browser reference implementation. Its Axum host serves the web UI, applies workspace policy, and embeds the shared Rust worker and store. It accepts browser requests, machine API calls, signed webhooks, and scheduled occurrences. [Run the Platform locally](../crates/rexy-platform/README.md#start-locally)

## Request paths

```mermaid
flowchart TD
    Draft["Typing a draft"] --> Preview["Read-only card preview"]
    Send["Submitted message"] --> Decision["Card decision"]
    Decision -->|"Eligible card"| Card["Interactive card"]
    Decision -->|"Abstain or unavailable"| Queue["Durable Platform job"]
    Decision -->|"Eligible automatic investigation"| Queue
    Card -->|"Confirm or start work"| Queue
    Event["Authenticated event or schedule"] --> Receipt["Save receipt and apply policy"]
    Receipt -->|"Proceed"| Queue
    Receipt -->|"Needs a decision or no action"| Activity["Activity"]
    Queue -->|"Chat, investigation, or brief"| Worker["Shared harness worker"]
    Queue -->|"Bounded source action"| Source["Host action and read-back"]
    Worker --> Discussion["Conversation and saved outputs"]
    Source --> Activity
```

`POST /draft` can read available data and return a card without starting a harness run. `POST /chat` makes a new routing decision on Send. If it finds no eligible card, it queues the original text for the harness. A scoped investigation can start on Send when the user has enabled automatic investigations and current sources are available. Follow-ups go to the existing session. Chat replies appear in the conversation. Reports and other named results appear as saved outputs. A discussion appears in recent history once the worker claims it. [HTTP routes](../crates/rexy-platform/src/http.rs) · [Worker and projection](../crates/rexy-platform/src/worker.rs) · [Work view](../crates/rexy-platform/src/work.rs)

## From an investigation to its sources

In the [offline demo](../crates/rexy-platform/README.md#start-locally), type “What’s causing all the errors in production?” and select **Start investigation**. The conversation and the selected output share the page. Select **Sources** to inspect the records behind the report. An inline citation opens the corresponding record directly.

```mermaid
flowchart LR
    Conversation["Conversation"] --> Output["Selected report revision"]
    Output -->|Sources| List["Source list"]
    Output -->|Citation| Record["Selected source record"]
    List --> Record
    Record -->|Escape| Output
```

The [output view](../crates/rexy-platform/web/app.js) associates citations with the selected report. The [source explorer](../crates/rexy-platform/web/source-explorer.js) filters the available records. Closing it returns focus to the control that opened it. The demo uses simulated telemetry.

## Workspace and connection boundaries

| Boundary | What it owns |
|---|---|
| Browser | Workspace selection, drafts, card input, conversation, outputs, and workflow editing. |
| `connected.sqlite` | Platform receipts, settings, plans, connection grants, workflow definitions, and run state. The local host checks shared membership in the root workspace state. |
| `connected-harness.sqlite` | Harness sessions, messages, runs, tool calls, and results for that workspace. |
| Source adapters | Capability-specific requests, provider identifiers, and observations. Simulated sources serve seeded records and record effects through a loopback service backed by `connected-sources.sqlite`. |

Personal operations use the current user's scope. Shared operations use the workspace's configured identity and grants. GitHub CI reads, for example, use the same `CheckSource` interface for simulated and configured GitHub accounts. A saved result identifies its account, repository, and grant revision. The host checks current access before opening it. The current preview also provides simulated calendars, documents, and telemetry. [Host setup](../crates/rexy-platform/src/main.rs) · [Capability composition](platform-composition.md) · [GitHub configuration](../crates/rexy-platform/README.md#github-connections)

## Durable workflows

A user can ask the harness to draft a workflow in a shared workspace. The Platform validates and saves the graph, and the builder edits that definition. Testing uses a saved draft revision. Publishing creates an immutable revision that can be run manually or by a signed webhook, according to its trigger. The Platform workflow runner advances saved steps and retains the graph and grant revisions used by each run. [Workflow implementation](../crates/rexy-platform/src/workflows.rs) · [Operator guide](../crates/rexy-platform/README.md#workflows)

For example, the signed webhook fixture reads failed CI checks, summarizes them, waits for approval, and delivers to the simulated channel. Before a new delivery, the runner checks membership and the pinned grants and records a stable action ID. On restart after a write, it checks the destination for that ID before attempting a new delivery. The loopback integration test exercises that restart. [Delivery implementation](../crates/rexy-platform/src/workflows/delivery.rs) · [Platform integration tests](../crates/rexy-platform/tests/flow.rs)

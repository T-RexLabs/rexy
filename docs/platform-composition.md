# Platform capability composition

This page describes the design for composing capabilities across providers. See [Platform architecture](platform-architecture.md) for the routes, source adapters, and workflow operations that the current implementation exercises.

Register connections by what they can do. Calendar accounts supply calendar operations, including availability and event lookup. Document sources supply search and retrieval. Observability sources supply signal queries. A connection can supply several interfaces. Each interface has its own typed inputs and results. Adapters translate provider identifiers, time zones, permissions, and supported operations into those interfaces.

## Resolve connections for the current user

The platform resolves the user's permitted connections before it exposes operations to the harness. Keep the connection and resource identifiers on records and evidence. This lets a later lookup resolve the same provider resource, even when two accounts return the same record ID.

Each operation defines how to use several connections. Availability for the calendar owner intersects the free windows across the selected accounts. Search can return results from several sources and retain each result's origin. A write uses a selected connection and resource. Resolve and record that target before dispatch so that a retry or read-back uses the same account.

The first calendar interface is in [the calendar source group](../crates/rexy-platform/src/sources/calendar.rs). The meeting card requests availability by week and time zone. The group keeps windows that all supplied calendars return as free and preserves slot IDs from the primary account. The primary account checks availability for the attendee supplied by the directory. Additional accounts constrain the owner's availability. The local host supplies one fixture connection. Event history, invitation lookup, and booking still use that account. With live accounts, the booking operation must also check the current availability from the selected connections before dispatch.

## Compose operations and views

The capability catalog describes what the harness can use for the current actor. Each operation has an ID, version, input and output types, permissions, and an effect such as read or write. A lookup result can supply input to a later operation. A write requires its existing authorization, a fixed target, and an observed result. The harness can choose and compose eligible operations as it receives results. The host validates each call and records its inputs, outputs, and evidence.

A card is a view of a typed result, input request, or proposed action. For example, the calendar view can show availability from a typed query during a conversation, as a workflow result, or as a step that asks the user to select a time. The view uses the same selection semantics in each case. The harness can offer a card, reply in the conversation, or link to a named output.

## Author a workflow in text and inspect it visually

A user can describe a reusable process in ordinary text. The harness proposes a workflow with a trigger, steps that refer to registered operations, data passed between steps, branch conditions, and any points where a user must make a decision. A visual builder displays and edits the same workflow definition. It shows the connections and permissions each step needs and how data moves through the branches.

For example, a troubleshooting workflow can resolve a service from an alert or a typed request, fetch metrics and recent changes for the same time window, and branch on the evidence. It can stop when a defined recovery check passes, ask for review when data is missing, or open a read-only investigation with its sources. The steps can also run on their own or in a different workflow.

Validate bindings, data types, and permissions before saving a runnable version. A workflow draft cannot grant new authority or change a goal's approved completion contract. A run records the workflow version, selected connections, and evidence so it can resume and be inspected later. The browser and the harness use the same version when showing or executing a saved workflow.

Treat the existing scenarios as integration tests for these interfaces. To test composition, assemble a useful workflow from existing operations in a new order. Run it through two different adapters. The shared router and renderer should need no branches for that workflow or those providers.

# Contributor handoff

Read the architecture, [implementation specification](implementation-spec.md), and [acceptance criteria](acceptance.md) before changing the harness. Use the [integration guide](integration.md) to check that a host can assemble workload behavior through public interfaces.

Preserve recorded actor identity, tool and contract pins, action and evidence history, and certificate meaning. Adopt storage and protocol changes through compatible migrations or explicit version changes. Keep approved verifiers and evaluation data under host control. Record changes to authority in [architecture decisions](decisions.md).

Run the pinned [development checks](development.md). Exercise the affected failure path and retain evidence when updating scheduling, persistence, tool dispatch, or verification. Identify any release check that needs credentials, an approved input, or human review.

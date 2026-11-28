# Harness roadmap

Develop the harness around reusable execution and authority boundaries. Representative workloads supply regression evidence. The host application chooses the workloads it needs.

## Foundation

- Durable session delivery, scheduler leases, tool dispatch records, and recovery.
- Host-selected goal types, tool versions, request policy, observation collectors, and approved verifier contracts.
- A Rust integration surface and a local operator CLI.

## Future directions

- Define a supported transport when an integration needs a shared service. Preserve actor authentication, admission idempotency, ownership checks, and a stable event stream.
- Extend scheduling across hosts when a workload requires it. Preserve fenced writes and recovery across different worker processes.
- Evaluate provider and context strategies with matched trials. Hold out evaluation inputs from the candidate and give an approved evaluator authority over promotion.
- Add more tool and verifier implementations through their existing interfaces. Review any extension to their authority before enabling it.

Each milestone should show a reusable capability and an independently observable result. [Acceptance criteria](acceptance.md) · [Integration guide](integration.md)

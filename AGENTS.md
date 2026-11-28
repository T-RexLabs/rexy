# Contributor instructions

Read README.md, docs/vision.md, docs/implementation-spec.md, docs/acceptance.md, and docs/agent-brief.md before implementation. Read docs/architecture.md before changing the domain model, docs/contracts.md before changing verification, and docs/evaluation.md before changing evaluation or scheduling.

Every change must pass the commands in docs/development.md. Preserve the approved contract version and evidence identity in each goal. Show a counterexample for a behavior change and record the observed result. Do not weaken the completion rule to make a candidate pass. If a rule must change, propose a new contract version for owner review.

Apply [Code with intent](docs/intent-integration.md) when writing and reviewing handwritten code. Report responsibility decisions, Rust resource-lifetime checks, and scoped exceptions alongside the quality results.

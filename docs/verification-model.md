# Verification model

A request can contain facts, judgments, and desired actions. The harness should identify which parts have a precise observable rule before it tries to prove or score completion. The verifier checks a typed observation against a pinned contract. The agent proposes actions and may suggest a contract change, but it does not issue its own completion certificate.

## Types of obligation

| Obligation | Example | Suitable check |
|---|---|---|
| State | An approved record exists and has the expected owner | Read the saved records and evaluate a rule |
| Protocol | An API returns an authorized record in the agreed schema | Call the running API and inspect status, data, and access result |
| Temporal | A reply arrives before a recorded deadline | Compare durable timestamps and event order |
| Authority | A person approved a consequential action | Check a recorded decision from the authorized identity |
| Quality | An explanation is clear and useful | Human review or a calibrated rubric |
| Unknown | The user has not specified what result should count | Ask or record NeedsReview |

A contract may combine several obligations. Define pass as satisfying all required obligations. A failed obligation should name the observed counterexample. A missing observation produces NeedsReview. A quality score does not override a failed required state or authority obligation.

## Proof and observation boundaries

There are four statements that must stay distinct:

1. A Bend law has a checked proof about Bend definitions.
2. The executable checker implements the approved completion rule for typed inputs.
3. The Rust collector faithfully converts the external state into those typed inputs.
4. The external system actually committed the state that the collector observed.

The first statement can have a formal proof. The other statements need interface design, testing, provenance, and system guarantees. A final certificate reports the contract revision, verifier build, evidence source and revision, checks performed, and assumptions. Do not label an end-to-end service outcome formally proved merely because a Bend law passed.

Before writing a Bend law, write independent accepted and rejected examples. State the rule against an abstract outcome, then prove the executable checker's relation to that rule. A law that defines correctness as whatever the implementation returns provides no independent constraint. Review the abstract rule and the observation mapping with the goal owner.

## Contract lifecycle

A goal starts with a versioned completion contract. The contract includes required obligations, evidence source, schema, judgment path, and verification executable. Once approved, use its digest for the whole goal. If the requester changes intent, create a new contract revision and an explicit transition of the active goal. Preserve old events and judgments. Re-evaluate the goal on the new revision only with owner authorization.

For self-modifying harness work, the target of evaluation is a candidate build. The approved verifier and scenario suite are loaded from a separate revision. The candidate's own test edits are recorded, but do not change the approved outcome check.

## Bend integration decision

Bend offers laws and paired proofs in its current guide. The `--verdict` mode provides a stronger check over Bend terms and excludes foreign code. Pin the compiler and verify the exact invocation in the first vertical slice. Keep a typed process boundary between Rust and a built verifier so the harness can inspect input, output, timeout, and failure. A future Lean checker can implement the same verifier protocol if a goal calls for it.

- [Bend laws and verdict](https://github.com/bendlang/bend/blob/main/guide/GUIDE.md)
- [Bend stated limitations](https://github.com/bendlang/bend/blob/main/README.md)

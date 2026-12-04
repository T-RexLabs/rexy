# Versioned boundaries

Use typed Rust structures and Serde for these messages. Each persisted or external message has a schema version. Reject unknown versions, out-of-range values, and missing required fields. Apply byte and nesting limits before parsing. Use stable IDs for requests, goals, sessions, tool actions, and evidence. Store full payloads by content digest and reference them from session events.

The examples below show the intended shape. Document the exact public schemas in the code and include examples in CLI tests. A digest is computed over the stored canonical bytes, with its algorithm identified by a prefix such as `sha256:`.

## Request and goal

```json
{
  "schema": 1,
  "request_id": "req-104",
  "session_id": "session-12",
  "actor": {"kind": "user", "id": "user-7"},
  "idempotency_key": "client-7:record-104:submit",
  "goal_type": "record.create",
  "contract": {"id": "record-created", "digest": "sha256:approved-digest"},
  "input_ref": "sha256:input-digest"
}
```

A repeated request with the same actor and idempotency key returns the existing request and goal. If its payload differs, return a conflict. A worker does not choose a different contract for an existing goal.

## Event and tool action

```json
{
  "schema": 1,
  "session_id": "session-12",
  "sequence": 17,
  "kind": "tool_intent",
  "origin": {"kind": "agent", "run_id": "run-6"},
  "action_id": "action-9",
  "payload_ref": "sha256:tool-input-digest"
}
```

A tool call uses a typed name, input schema version, caller identity, goal ID, and action ID. The gateway writes intent before dispatch. It records Success, Failure, or Unknown with an output reference. Unknown requires a status query or a human decision before replaying a side effect. Errors are structured values, so the model can see a recoverable problem without parsing an exception string.

## Evidence and verification

```json
{
  "schema": 1,
  "goal_id": "goal-104",
  "contract_digest": "sha256:approved-digest",
  "collector": {"id": "record-store", "version": "1"},
  "source_revision": "record-104:revision-8",
  "observations": {
    "record_present": true,
    "owner_matches": true,
    "record_id": "record-104"
  }
}
```

```json
{
  "schema": 1,
  "goal_id": "goal-104",
  "contract_digest": "sha256:approved-digest",
  "evidence_digest": "sha256:evidence-digest",
  "verifier_digest": "sha256:verifier-build-digest",
  "verdict": "pass",
  "checks": [
    {"id": "record-present", "result": "pass"},
    {"id": "owner-matches", "result": "pass"}
  ]
}
```

The Rust coordinator checks all IDs and digests against its approved registry. The checker returns a verdict for a snapshot. For state that can change after observation, record its source revision and check freshness before reporting completion. An agent-authored JSON object cannot serve as a record-store observation.

An approved verifier artifact records its stored filename and digest. The optional `runtime_name` tells the coordinator what to call the checked bytes in that verifier's private execution directory. The name must be a single filename. Runtime names must be unique within the revision. An artifact without `runtime_name` uses its stored filename, and omitting the field preserves the contract digest for existing registries.

## Plugin manifest

```json
{
  "schema": 1,
  "plugin_id": "record-view",
  "version": "1.0.0",
  "api_version": 1,
  "digest": "sha256:approved-plugin-digest",
  "entry_point": "record-view.lua",
  "capabilities": ["record.read"],
  "owner": "records team",
  "description": "Show one record.",
  "arguments": {"type": "object"}
}
```

Only the Rust gateway resolves a named capability into an external call. Inputs and outputs are schema-checked on both sides. A plugin cannot set its own capabilities, call a verifier, mint an actor identity, or modify its manifest while a goal uses it.

## Model adapter

The internal request has a session ID, a list of typed messages, available tool schemas, a bounded budget, and a provider selection. The response has final text or typed tool calls, a finish reason, usage, and a provider request ID. Store the exact context projection reference and model version with each response. The fake adapter must implement the same interface so offline tests exercise the same worker loop.

# Embed the harness

Use the harness as a Rust framework. Your application is the host. It decides how to authenticate actors, interpret requests, and select approved contracts and tools. The harness runs authorized work and records the result in SQLite.

| Reference implementation | What to use as an example |
|---|---|
| [Harness CLI](sdk/cli.md) | A small scriptable host for local sessions, a worker, and status inspection. |
| [Rexy TUI](terminal/architecture.md) | A local client and server for persistent conversations, workspace tools, and checkable tasks. |
| [Rexy Platform](https://github.com/T-RexLabs/rexy-platform/blob/main/docs/platform-architecture.md) | An embedded HTTP host that adds workspace routing, source adapters, and durable workflows. |

## SDK compatibility

Use `harness-runtime` for execution and `harness-store` for durable state. These two crates form the supported Rust SDK. Use the store's re-exports for domain types. The CLI, local terminal protocol and server internals have separate responsibilities. An extra wrapper crate would duplicate the same interfaces.

For a separate project, set both dependencies to the same Git URL (`https://github.com/T-RexLabs/rexy.git`) and full reviewed commit in Cargo's `rev` field. Commit the resulting lockfile. Hosts that need the native workspace task checker can also select `rexy-bend` at that revision. Its `TASK_CHECKER` bytes are available on macOS and Linux. The SDK has no dependency on this checker. Keep the approved contract, artifact and evidence digests with each result.

Use `Selection::new`, `Response::new` and `Usage::new` to implement a provider. Set optional metadata only when observed. Use `with_reasoning_effort` for an explicit override. The compatibility promise covers these constructors and the documented host operations. Struct literals that enumerate optional fields can require edits when fields are added. Read existing stored events with their original schema and defaults. Changes to required fields, event meaning or supported signatures require an explicit compatibility review and a migration or version change.

Run `python3 scripts/check-sdk.py` from a committed checkout to exercise the [external host](../sdk/harness-runtime/tests/host_workload.rs). It registers a tool, reopens a certificate and detects a false completion after an incorrect write.

For image prompts, validate the source and image format in the host, then pass ordered PNG, JPEG or WebP data URLs to `Store::enqueue_owned_with_images`. The worker restores the images from the original message before each provider call. If you construct `model::Request` directly, initialize `images` with `Default::default()` for text-only requests. The field uses event sequence numbers as keys and is excluded from serialized checkpoints.

## Add the framework

A separate application can use the same reviewed revision as the first standalone Platform build.

```toml
[dependencies]
harness-store = { git = "https://github.com/T-RexLabs/rexy.git", rev = "44ec01ef5af55d3fb75aa3c47c29393630fefed8" }
harness-runtime = { git = "https://github.com/T-RexLabs/rexy.git", rev = "44ec01ef5af55d3fb75aa3c47c29393630fefed8" }
```

For local development with a neighbouring Rexy checkout, use path dependencies instead.

```toml
[dependencies]
harness-store = { path = "../rexy/sdk/harness-store" }
harness-runtime = { path = "../rexy/sdk/harness-runtime" }
```

## Assemble a host

1. Open `harness_store::Store` with the database path. Open an operator-controlled `verification::Registry` for verifiable work.
2. Authenticate the requester. For a goal, look up the approved contract and give `Store::submit_with_tools` the authenticated actor, idempotency key, canonical request bytes, and exact contract and tool pins. Use the contract's `goal_kind`. Call `Store::activate` after the admission commits. For a message-only session, use `Store::open_session` and `Store::enqueue_owned`.
3. Register the tools in `harness_runtime::gateway::Gateway`. Each tool declares its name and version, validates arguments, and supplies an observed result. When a tool can change an external system, use its stable action ID to reconcile interrupted calls. Return before the context's `deadline_ms`, for example by capping each downstream request at the time remaining. The worker's lease ends 5 seconds after that deadline. A result that arrives after the lease ends is not recorded, and the next worker calls `reconcile` or records the action as Unknown.
4. Register observation collectors with `harness_runtime::verification::ContractFinalizer`. The approved contract chooses the collector name and version and the checker artifacts. The collector reads the actual target state.
5. Provide a `harness_runtime::model::Provider`. The host can use the OpenAI adapter or implement a provider for another backend. If the host supplies a custom system prompt, assign that policy its own provider revision for replay.
6. Run `Worker::run_next_with` with the store, provider, gateway, clock, and finalizer. Use a Unix millisecond clock. In a long-running host, poll timers and use one store connection per worker. The store grants one active writer per session.

A custom listener, job queue, SDK wrapper, or HTTP endpoint can call the same Rust APIs. The CLI has its own local worker. An application that registers custom tools and collectors runs its own host process.

The [host integration test](../sdk/harness-runtime/tests/host_workload.rs) shows the complete setup with a custom goal type, configured tool, independent target state, approved checker, and a saved certificate. Run it with:

```sh
mise exec -- cargo test --locked -p harness-runtime --test host_workload
```

## Read results

Use `Store::inspect_goal` for status and attempts, `Store::events` for history, and `Store::pending_notifications` for durable outcome delivery. A passing certificate identifies the exact evidence and contract used to complete a checkable goal.

Only the host chooses the trusted registry, configures capabilities, and authenticates requests. A model output can propose a goal or a tool action. The host applies authority checks before those proposals affect durable state. [Authority boundaries](security.md)

## Add workspace memory

Open `harness_store::MemoryStore` with a host-controlled database path. Use an authenticated `MemoryScope` to save, search, share, or remove memory. Pass a `harness_runtime::memory::MemoryContext` in `ContextOptions` when you call `Worker::run_next_with_context`. The worker uses the session owner and the workspace identity supplied by the host. Saved requests include the exact memory and source revisions used for replay.

## Read-only Lua programs

The optional [Lua adapter](../terminal/rexy-lua-runtime) implements the worker's
`TurnTool` and `ToolProgram` interfaces. Ship a separate `rexy-lua-runner`
executable that calls `rexy_lua_runtime::runner_main()` beside your host.
Register `LuaProgram::installed()?` and pin `rexy_lua_runtime::PIN` for sessions
that allow programs. The adapter requires a working OS sandbox. Registering
`LuaProgram::new(None)` keeps previous pins resolvable while disabling new programs.

### Run an embedded build report

Build both examples to put the helper beside the offline host. No provider
credentials or terminal server are needed. On Linux, Bubblewrap must be able to
create user namespaces. On macOS, the runner uses Seatbelt.

```sh
cargo build --locked -p rexy-lua-runtime --examples
cargo run --locked -p rexy-lua-runtime --example builds
```

The [host](../terminal/rexy-lua-runtime/examples/builds.rs) pins a custom
`builds.list` read alongside the program. The fixture checks that the next
model request contains only the failed build name and a saved read reference.
The logs stay in the temporary session store until the example exits.

Both sequential and concurrent adapters receive `context.source`. Match
`InvocationSource::Program` to correlate a read with its parent and zero-based
index. Reconciliation uses the recorded relationship, so even a direct action
whose ID ends in `:read:0` remains direct. The index is optional for IDs
created outside the worker. Use the complete action ID for idempotency.

Use `LuaProgram::with_limits` with `harness_runtime::gateway::ProgramLimits`
to adjust the ten-second deadline up to 60 seconds or reduce the defaults
of 32 reads, eight per batch, 8 KiB of source, 16 KiB of selected JSON and
2 MiB of cumulative read data. The worker deadline still applies. Read bytes are measured after the gateway saves each
outcome. A batch that crosses the budget stays in audit history and stops the
program before Lua receives that batch. Use backend page limits to bound work
at the source.

Pass `rexy_lua_runtime::LuaResources` to `LuaProgram::with_resources` to set
CPU seconds, Lua heap bytes and instructions. The adapter rejects invalid
values. [Code Mode settings](rexy.md#configure-lua-resources) lists the ranges.
Ship the matching runner with your host. A runner that predates custom
resource settings rejects a program carrying them.

Implement `TurnTool::program_source` for reads that may share data within a
named source. For local computations over arguments alone, a trusted adapter
can instead return `ProgramAccess::Pure` from `program_access`. The two
permissions are independent of whether the tool implements `ConcurrentRead`.

For a pinned extension to be callable before the model loads it, also return
`true` from `TurnTool::allow_deferred_program_calls`. This defaults to false.
The worker records the permission in the request and checks the live adapter
again at dispatch. Older requests lack this permission. Loading a tool for
direct calls still goes through the normal search path.

### Compare direct and Lua calls offline

After building both examples, run the same read in fresh sessions with a
scripted provider. Each session gets 64 KiB per record so the direct result
fits. Both paths must agree on every failed build, and the Lua path must keep
the logs out of the next model request.

```sh
cargo run --locked -p rexy-lua-runtime --example builds -- --benchmark
cargo run --locked -p rexy-lua-runtime --example builds -- --payloads
```

The benchmark counts the serialized proposal (including Lua source) plus
the result text sent back to the provider. The second command also emits
those two strings in each of `direct` and `lua`. Tokenize each string separately
and sum the two lengths. This sample uses `o200k_base` from `js-tiktoken` 1.0.21.

| Builds | Direct bytes | Lua bytes | Direct tokens | Lua tokens |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 152 | 531 | 41 | 148 |
| 10 | 1,169 | 531 | 293 | 148 |
| 100 | 11,528 | 630 | 2,813 | 184 |
| 300 | 34,948 | 870 | 8,413 | 264 |

The one-row response costs less to send directly. As logs grow, filtering in
Lua pays for its source by dropping fields and passing only failed build names
and a read reference. These counts exclude shared instructions, schemas,
provider framing, caching, reasoning and the final reply. Production costs
depend on the model, output pricing and how much data the program selects.

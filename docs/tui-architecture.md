# Rexy TUI architecture

Rexy TUI is the terminal reference implementation. The `rexy` executable handles input, rendering, and local drafts. The companion `rexy-server` opens the workspace, owns the durable session, and provides the models, tools, and verifiers for local work. [Terminal user guide](rexy.md)

## From a prompt to a saved reply

```mermaid
sequenceDiagram
    participant T as rexy TUI
    participant S as rexy-server
    participant D as SQLite session store
    participant W as Harness worker
    participant A as Model and workspace tools
    T->>S: Send message with session and message IDs
    S->>D: Save message and request activation
    W->>D: Claim session and load history
    W->>A: Call model and dispatch eligible tools
    W->>D: Save tool outcomes and reply
    S-->>T: Send progress and return saved events
```

On Linux and macOS, the client asks a per-user supervisor, `rexy-server supervise`, for the workspace server. The supervisor starts one server for each workspace and provider mode, returns setup issues to the client, and stops servers that have no clients or work. Each client attaches to that server over a Unix socket, so terminals on a workspace share its sessions. With `--standalone`, and on Windows, the client launches a private `rexy-server` and communicates over standard input and output. With `--attach`, the client connects to an existing broker over a Unix socket or a Windows named pipe. All paths use the same local JSON-RPC messages. A draft can stay in the client before submission. After submission, the server owns the accepted message and its history, so a client can reopen the session. A separately launched broker can continue a run after its clients detach. [Client connection](../crates/rexy-tui/src/connection.rs) · [Local protocol](../crates/rexy-protocol/src/lib.rs) · [Supervisor](../crates/rexy-server/src/supervise/unix.rs) · [Supervisor test](../crates/rexy-server/tests/supervisor.rs) · [Broker recovery test](../crates/rexy-server/tests/broker.rs)

## Workspace work and verification

| Work | Where to follow it |
|---|---|
| Read files, search, or inspect Git history | The server exposes scoped tools for the current workspace. [Workspace tools](../crates/rexy-server/src/workspace_tools.rs) · [Git tooling](../crates/rexy-server/src/workspace_git.rs) |
| Review edits or run commands | The server records reviews and requests. Command execution uses the native sandbox when it is available. The TUI displays the review and result. [Server edit handling](../crates/rexy-server/src/edits.rs) · [Sandbox implementations](../crates/rexy-server/src/sandbox.rs) |
| Complete a checkable task | Default Work finishes when the model replies. After `/verify-task on` (or an explicit gate or registry), the server qualifies proposed conditions, collects fresh observations, and invokes the checker pinned by the approved contract. `/task-result` opens the recorded attempts and checks. [Verification walkthrough](verification-model.md#example-verify-a-tui-file-task) |
| Compare and export task guidance | TUI training runs matched cases and can export a passing profile for use on another machine. [Training guide](rexy.md#train-a-portable-profile) |

Provider selection and workspace tools belong to the server. An offline run uses a deterministic provider and separate session storage. It still exercises the same terminal protocol and worker path. [Server assembly](../crates/rexy-server/src/main.rs) · [Framework integration](integration.md)

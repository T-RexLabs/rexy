# Rexy TUI architecture

Rexy TUI is the terminal reference implementation. The `rexy` executable handles input, rendering, and local drafts. The companion `rexy-server` opens the workspace, owns the durable session, and provides the models, tools, and verifiers for local work. [Terminal user guide](../rexy.md)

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
    W-->>S: Publish the streamed draft and append events
    S-->>T: Notify that the session changed
    T->>S: Read events after the cursor
    S-->>T: Return saved events and the current draft
```

## Progress and streamed text

The client requests recent history with `session.open`. The response contains the latest exchange, the current session state, and two cursors. The client follows new events from the live cursor. Scrolling and history commands read older pages with `session.earlier`. Those pages supply saved records and cannot change the active run or its pending approvals. The server keeps drafts and saved replies intact. If a history page exceeds the 4 MiB protocol frame limit, the server reads fewer events from the same boundary and recalculates both the page and its cursors. With an older protocol-7 server, the client retries the original open request and replays events from the beginning.

After it opens a session, the client calls `session.subscribe`. From then on the server sends a `session.progress` notification, a JSON-RPC message without an ID, on that connection when the session has new events or a new draft. The worker's draft updates trigger it directly, and a scan of the session's event cursor catches events that any writer appended. A coalescer limits each session to one notification per 25 ms, so a fast token stream cannot flood the socket. A notification carries only the session ID. The client reads the change with `session.events`, so one read returns saved events and the current draft together. Only subscribed connections receive notifications, and a client ignores notification methods it does not know. A server that predates `session.subscribe` rejects it as an unknown method, and the client keeps polling every 200 ms. While the subscription is active, the poll is only a fallback and runs once per second.

The client shows the draft through a pacer instead of as each chunk lands. While the backlog is short, the pacer reveals one line, or at most 72 bytes, every 50 ms. When the oldest unrevealed text is older than 120 ms, or the backlog is eight units deep, it reveals half the backlog on each tick until it catches up. When the response is saved, the draft ends. The server projects public commentary and provider summaries through the optional `updates` array on both current and earlier history pages. The TUI uses the output sequence to replace the draft, split tool groups at commentary and keep one tool count on the final reply. Only the final reply closes the conversation turn. A scrolled-up transcript still does not move when new text arrives, and Ctrl+End follows the latest text. The event loop collects all redraw requests of one iteration into a single frame and spaces the frames it draws for those requests by about 8 ms, while key presses are drawn at once. The work spinner schedules its next frame at the next 80 ms step, even when the server sends no updates. An idle screen refreshes once per second. [Pacer](../../terminal/rexy-tui/src/pacing.rs) · [Frame coalescing](../../terminal/rexy-tui/src/redraw.rs) · [Subscription state](../../terminal/rexy-tui/src/follow.rs) · [Server notifier](../../terminal/rexy-server/src/progress.rs) · [Push test](../../terminal/rexy-server/tests/broker.rs)

On Linux and macOS, the client asks a per-user supervisor, `rexy-server supervise`, for the workspace server. The supervisor starts one server for each workspace and provider mode, returns setup issues to the client, and stops servers that have no clients or work. Each client attaches to that server over a Unix socket, so terminals on a workspace share its sessions. With `--standalone`, and on Windows, the client launches a private `rexy-server` and communicates over standard input and output. With `--attach`, the client connects to an existing broker over a Unix socket or a Windows named pipe. All paths use the same local JSON-RPC messages. A draft can stay in the client before submission. After submission, the server owns the accepted message and its history, so a client can reopen the session. A separately launched broker can continue a run after its clients detach. [Client connection](../../terminal/rexy-tui/src/connection.rs) · [Local protocol](../../terminal/rexy-protocol/src/lib.rs) · [Supervisor](../../terminal/rexy-server/src/supervise/unix.rs) · [Supervisor test](../../terminal/rexy-server/tests/supervisor.rs) · [Broker recovery test](../../terminal/rexy-server/tests/broker.rs)

## Module map

The TUI crate keeps the session state machine apart from drawing. `App` in `app.rs` owns the state and its types. Each submodule of `app/` adds the methods for one responsibility to `App`, and the draw code in `view/` only reads that state. [App](../../terminal/rexy-tui/src/app.rs) · [View](../../terminal/rexy-tui/src/view.rs)

| Module | Responsibility |
|---|---|
| `app/events.rs`, `app/notices.rs` | Polling, pushed progress, the paced draft, saved events, and the dispatch of each server reply |
| `app/replies.rs`, `app/learning.rs`, `app/review.rs` | Replies to session, share, permission, and policy requests, improvement and training, and edit and command review |
| `app/input.rs`, `app/compose.rs`, `app/commands.rs` | Key routing, composer actions and prompt sending, and the slash commands and palette |
| `app/session.rs`, `app/queue.rs`, `app/navigation.rs`, `app/history.rs` | Opening and switching sessions, the prompt queue, transcript search and scrolling, and workspace history |
| `app/activity.rs`, `app/results.rs`, `app/model_picker.rs`, `app/session_info.rs` | The activity screen, result screens, the model picker, and session facts |
| `app/lua.rs` | The bridge that applies `ui.lua` effects and shares state with scripts |
| `view.rs`, `view/layout.rs`, `view/style.rs` | The frame, the viewport the app reads back, shared geometry, and theme styles |
| `view/transcript.rs`, `view/activity.rs`, `view/results.rs`, `view/workspace.rs`, `view/panels.rs` | The transcript, activity rows, result view, header and workspace overview, and Lua panels |
| `view/bottom_pane.rs`, `view/status.rs` | The composer editor, hint footer and feedback row, and the work status row |
| `view/menu.rs`, `view/palette.rs`, `view/model_menu.rs`, `view/session_menu.rs`, `view/session_popup.rs`, `view/dialog.rs` | Inline menus, the palette, the model and session pickers, the history, context, and queue popups, and modal dialogs |

`view/snapshots.rs` renders key screens into a test backend and compares the whole buffer text, so a change that moves a row or a word fails a test. Other modules, such as `pacing.rs`, `redraw.rs`, `composer.rs`, `markdown.rs`, `diff.rs`, `edits.rs`, `queue.rs`, and `ui/`, own their domain and are not part of the split. Finished transcript items stay in the alternate screen. Moving them into terminal scrollback would change mouse scrolling, Ctrl+End following, and the stream-scroll check, so it needs its own design.

## Model selection and tool access

The client shows the [model picker](../rexy.md#choose-a-model). The server [loads catalogs and resolves the selection](../../terminal/rexy-server/src/models.rs) for each connection. A saved catalog can populate the picker while a refresh runs. A manual selection fixes the model for the session until the user changes it.

```mermaid
flowchart TD
    Request["New request"] --> Choice{"Session selection"}
    Choice -->|Fixed| Fixed["Selected model"]
    Choice -->|Auto| Classify["Classify the message without tools"]
    Classify --> Route["Resolve tier and initial tool profile"]
    Route --> Save["Save the selection for this request"]
    Fixed --> Worker["Worker"]
    Save --> Worker
    Worker --> Gateway["Check tool access and arguments"]
    Gateway -->|Knowledge| Notes["Check collection, path and revision"]
    Gateway -->|Command| Commands["Check mode and execution policy"]
```

[Routing](../../sdk/harness-runtime/src/model/routing.rs) selects a tier and an initial set of tools. Tool follow-ups reuse the saved selection. The server still enforces the workspace mode and grants. An uncertain classification uses the balanced tier. An unavailable classifier stops the request so the user can repair the connection or select a model.

[Knowledge tools](../../terminal/rexy-server/src/knowledge.rs) use explicitly registered Markdown directories. Search results identify a note and its revision. An outline lets the caller select a block. Reads check the current file before using a cached outline. Edits require Work mode, a writable collection and a matching revision. [Collection setup](../rexy.md#named-markdown-knowledge-directories)

## Workspace work and verification

| Work | Where to follow it |
|---|---|
| Read files, search, or inspect Git history | The server exposes scoped tools for the current workspace. [Workspace tools](../../terminal/rexy-server/src/workspace_tools.rs) · [Git tooling](../../terminal/rexy-server/src/workspace_git.rs) |
| Review edits or run commands | The [command handler](../../terminal/rexy-server/src/commands/tools.rs) selects the live host or a staged copy. The TUI shows the policy, pending reviews and results. [Execution paths](../rexy.md#where-commands-run) [Server edit handling](../../terminal/rexy-server/src/edits.rs) · [Sandbox implementations](../../terminal/rexy-server/src/sandbox.rs) |
| Complete a checkable task | Default Work finishes when the model replies. After `/verify-task on` (or an explicit gate or registry), the server qualifies proposed conditions, collects fresh observations, and invokes the checker pinned by the approved contract. `/task-result` opens the recorded attempts and checks. [Verification walkthrough](../verification-model.md#example-verify-a-tui-file-task) |
| Compare and export task guidance | TUI training runs matched cases and can export a passing profile for use on another machine. [Training guide](../rexy.md#train-a-portable-profile) |

Provider selection and workspace tools belong to the server. An offline run uses a deterministic provider and separate session storage. It still exercises the same terminal protocol and worker path. [Server assembly](../../terminal/rexy-server/src/main.rs) · [Framework integration](../integration.md)

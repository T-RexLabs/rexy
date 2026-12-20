# Durable execution and scheduling

The scheduler decides when a session runs. The worker decides how to use the model and tools during that run. The event store records what happened. A goal can outlive any one worker process. This separation permits interactive chat, timers, external events, and background work to share one path.

## Admission

When a request arrives, authenticate its actor and validate its input schema. In one database transaction, record its idempotency key, append an inbox item, and commit the goal or session association. After commit, create or publish an activation. A periodic reconciler finds inbox items whose activation was lost. A duplicate request with the same key and same payload returns the original ID. A duplicate key with different payload produces a conflict.

A new message to a busy session is appended to the inbox. The worker imports unconsumed inbox messages into its history at the next safe boundary, once per message ID. The inbox is the source of truth for delivery. The session history records the order in which the worker processed messages.

## Worker loop

```mermaid
sequenceDiagram
    participant H as Host
    participant S as Store
    participant W as Harness worker
    participant M as Model provider
    participant T as Tool gateway
    H->>S: Admit request and activate session
    W->>S: Claim lease and import pending messages
    W->>M: Send context projected from history
    M-->>W: Return a reply or tool proposals
    W->>S: Save model result
    opt Validated tool call
        W->>S: Save action intent
        W->>T: Dispatch using stable action ID
        T-->>W: Return observed outcome
        W->>S: Save tool result
    end
    W->>S: Continue, finish, or suspend the run
```

Persist complete event records before a dependent operation. Save a stable context projection reference for every model call. A summary can be part of that projection, while earlier raw events remain accessible for replay. The continuous worker compares the estimated input with the usable token window and the serialized request with the 1 MiB record limit. It uses the higher fraction to trigger compaction. At 60% it stubs the oldest tool results. If the serialized record still exceeds 60% after clearing, the worker checks the summary budget immediately to avoid repeated clearing. Otherwise at 85% it checks whether a summary can bring the request below 70% of both limits, including the full cost of retained tool calls and results. Only then does it make a summarization call with the saved request prefix plus an instruction and budget in the changing tail. A response that cannot make the required reduction is discarded and the worker uses excerpts. The result is saved as a `context_compacted` checkpoint whose `kind` is `clearing`, `excerpt` or `summary`; a `summary` checkpoint holds the model response and its usage, and an `excerpt` checkpoint holds the `fallback` reason and any discarded summary response. The usage report counts saved summary responses in either checkpoint. The summarization call has no `model_input` event and opens no model turn, so the one-open-turn rule holds; its request uses the saved prefix up to the checkpoint's `through` sequence plus the summary instruction and computed budget. Later requests append after the checkpoint, and an overflow or timeout retry forces compaction. The worker checks the final encoded request again after memory retrieval and on request replacement. If it is too large, it removes optional memory and tries bounded excerpts before opening a model turn. An input that cannot fit safely still stops with `projection_size_limit`. A model stop message closes a run only. A goal closes after the verification coordinator records a terminal result.

The continuous projection carries the originating model input sequence in tool-intent metadata. Native rendering closes each completed tool batch before starting another model turn, so appending a new tool does not reorder earlier calls and results. Saved checkpoints without that metadata use a new intent after a result as the boundary. Native call IDs remain derived from the original action IDs.

Use independent budgets for model calls, wall time, tool actions, and nested work. A budget limit yields a suspended run with a reason and an activation or review path. The scheduler can prioritize interactive wake-ups over background evaluation while preserving fairness. Track queue delay, run duration, and time to first response as separate measures.

The worker checks the tool versions pinned by runnable goals before it starts or resumes a model turn or invokes the finalizer. A missing version records `pinned_tool_unavailable` and suspends the session. Imported inbox records and saved proposals stay available for replay. Use `status --goal` to read the saved tool pins. Once the exact adapter is available, the session owner can use `resume` to continue.

A model adapter renders the stored neutral request as native provider messages and tool definitions, and maps the provider's tool calls back to the same response content. The stored request is unchanged, so replay uses the saved record, not the rendered messages.

The daemon runs a configurable number of workers in one process. Each worker opens its own SQLite connection and uses its own provider and tool gateway. A worker makes one model call at a time and runs tool calls in proposal order, with one exception: a contiguous run of calls to tools that declare themselves concurrent reads (workspace read, search, list and Git inspection, workspace history, and the built-in web tools) commits every intent first, executes on scoped threads, and then commits the results in proposal order. A call to any other tool, or a refused call, closes the run and keeps its place in the sequence. No store transaction is open while the reads execute, and the worker thread keeps the pause request current for them. The worker count bounds operations in flight in that daemon. SQLite leases preserve order within each session. The timer scheduler continues to enqueue due occurrences while all workers are busy.

Schema 10 saves the activation time in the run row when a worker claims its session. The claim transaction records the activation time before it removes the activation. Earlier runs have an unknown activation time. Evaluation reads the activation and claim times for queue delay and uses the inbox and event times for first reply.

Schema 11 appends `run_started` in the claim transaction and `run_ended` in the release transaction. If a lease expires, the next claim records the old run's end before recording the new start. The expiry event records both the time the scheduler observed it and the expired deadline. These events appear in the audit history. The model projection continues to select its explicit set of message and tool event types. Earlier history keeps its sequence numbers.

Schema 12 gives each activation an ID, wake-up reason, and ready time. Further wake-ups for a session share its pending activation and preserve the first reason and ready time. The claim transaction links the activation to a run and records its ID and reason in `run_started`. If a run already in progress handles the waiting work, release marks the pending activation as satisfied. Upgrades retain pending wake-ups with reason `legacy` and preserve the prior run history.

## Work roadmaps

The worker rebuilds the roadmap from handled, unsuppressed turns in the session ledger. A named switch persists even when the response contains only text. The owner message visible at the start of the first plan identifies the goal. The run IDs identify attempts. The worker resolves short continuations, unique objective names and explicit owner requests such as `Continue roadmap #42` before the next provider call. Other messages can select a goal through `goal_source` on a plan update. The model also sees short descriptions of up to 16 other recently updated goals. A status reply alone leaves the previous goal unchanged. A new task has its own request and authority.

A proposal saves the intended outcomes for discussion. A follow-up can revise the proposal without starting implementation. For a scope change the model quotes the current owner instruction and names stable task IDs. The worker checks that the quote occurs in the message, validates the referenced tasks and keeps the original records. Interpreting the instruction still depends on the model. A generic continuation cannot remove tasks. A deferred or removed task stays outside the active count until restored. Restoring unfinished work makes it pending. Scope changes never change independent acceptance requirements.

The first appearance of each acceptance outcome assigns its task ID. Match later updates by trimmed outcome text and occurrence. Review indexes refer to the current plan. A review with reordered outcomes updates the matching tasks. Omitting a task retains its previous state. A checked observation can describe a failure. A done task requires an explicit done status, a checked observation, a note and original successful tool results recorded after the goal source and before the review. A command requires a successful terminal state and exit code zero. A lookup can identify the original result but cannot replace it. Failed results can explain a blocker. Blocked tasks and decisions require notes.

The first premature reply gives the worker one repair attempt. In the same transaction that suppresses the reply, the store records the goal, the pending task IDs and the accepted completions. A further repair requires a new completion from that initial pending set or a bounded intermediate step. Both paths require the same goal and retain all previous completions. For an original task that is still pending, the store allows at most two intermediate retries per request. Each requires a new applied edit and a subsequent successful command with exit code zero since the prior rejection. A command receipt only justifies continuing work. It does not prove that the edit is correct or satisfy a completion rule. A repeated edit, status lookup, changed note or blocker alone cannot earn another attempt. An explicit resume after a review stop restores the follow-up on the last suppressed turn. It preserves the automatic retry count and the original tool results. Existing worker budgets still apply. Older rejections without a progress record keep their original limit.

If a review takes too much context, the worker removes duplicate plan details. A compact roadmap puts pending tasks first and reports how many entries it omitted. The inspector and the pre-reply check use the full list.

The store returns owned records and a cursor. The worker holds the derived state for one run and reads later updates incrementally. The server reuses one session projection across event pages and replaces it on a session change. It sends a compact display summary on the last page. An owner can request the latest goal or a specific source through `session.roadmap`. That read creates no worker activation. The roadmap grants no permissions and cannot change a qualified contract, attempt evidence or verifier verdict.

## Leases and side effects

One worker holds a session lease with a fencing token. Every append checks the token. On expiry, a new worker can claim the session. An old worker cannot write after a new claim. A host that owns the database exclusively, such as `rexy-server` under its workspace lock, calls `Store::expire_abandoned_leases` at startup. A session claimed by a process that crashed then resumes immediately instead of after the lease expires. The tool gateway must also check an action ID before it sends a side effect.

An external API may time out after committing an action. The harness cannot assume failure from a timeout. The gateway asks the external system for the result by action ID when supported. If there is no status query or idempotency guarantee, the action stays Unknown. A person or a domain-specific reconciler decides whether a retry is safe.

## Failure table

| Failure point | Durable record available | Recovery |
|---|---|---|
| Before inbox commit | No request accepted | Caller may retry with same idempotency key |
| After inbox commit, before wake-up | Inbox item exists | Reconciler activates session |
| After claim, before model call | Claim and history exist | Lease expires; next worker rebuilds context |
| After model request, before response stored | Call intent exists | Reconcile provider response if possible or record uncertain call and retry within budget |
| Provider rate limit, server error, dropped connection or broken stream | `model_retry` events; then a `run_suspended` event with reason `provider_retry_scheduled` and the provider's status and message | The worker repeats the call with exponential backoff (1 s doubling to a 30 s cap, with jitter, at least the provider's `Retry-After`) inside the run deadline and stops waiting on a pause or stop request. When the repeats run out it releases the lease and queues a delayed `worker_deferred` activation at 30, 60 and 120 s, bounded per model input. The last stop is a `run_suspended` event that carries the cause and asks for any message |
| Provider rejects the request (401, 403, 400, unavailable model) | `run_suspended` event with the reason code and a cropped, credential-free status and message | No retry. The operator corrects the cause and resumes |
| Model deadline | `run_suspended` with `provider_deadline_retry_scheduled` for the automatic retry or `provider_deadline` for a stop. Older runs used `provider_deadline` for both. | The interactive worker retries once. After three completed, unsuppressed model steps since the last deadline, another timeout can schedule a retry. Each delivery allows at most three automatic retries. Replacement inputs do not count as progress. A successful reduced retry saves a checkpoint with recent results. The worker resumes the unanswered model call without replaying tool dispatches. |
| After tool intent, before result stored | Action ID exists | Query tool status or mark Unknown |
| After observation, before verdict stored | Evidence digest exists | Re-run approved verifier on the same immutable evidence |
| After verdict, before user update | Verdict and notification exist | Client polls the outbox and acknowledges the stable ID |

A clean shutdown waits for each worker to reach its next model or tool boundary. The worker records its suspension, releases its claim and requeues the session in one transaction. A forced crash follows the table above. Every path must preserve the immutable event history and never silently claim completion.

## Owner retry

An owner can reopen a failed goal or one that needs review. The retry carries its own idempotency key and a reason. SQLite records a new attempt, a pending inbox item and a wake-up together. The original request, session, approved contract and tool pins stay attached to the goal. A session must finish earlier work before it can accept a retry. An owner can wake a suspended run to resume that work.

A prior uncertain action requires explicit owner confirmation that retry is safe. Reusing a prior action ID returns the recorded result. New work has new action IDs. The retry decision reaches the model as `goal_retry` in inbox order. Earlier tool results remain in the audit log. The worker reads current target state for the new attempt.

Schema 6 migrates each existing goal, action, and certificate into attempt one. New evidence and certificates are attributed to their own attempt in SQLite. The verifier protocol keeps its existing schema and pinned executable. `status` returns the current certificate and the retained attempts from one database snapshot. A rollback reader must support the migrated store before it can resume work.

## Data growth

Start with a local SQLite database and migrations. Use indexed tables for inbox, activation, current goal status, and latest run state. Use append-only event rows for audit and replay. Store large immutable payloads separately by digest. A projection can speed reads, but the projection must be rebuildable or have a validated migration path.

Schema changes name their old and new versions, migration method, rollback limits, and fixture that loads a prior database. Add a migration test before changing a persisted event shape. Per-session sequence numbers preserve local order. Child sessions carry parent and goal IDs, and a child result arrives through the parent's inbox.

## Child-session results

Schema 7 links a goal in a new child session to an existing parent goal and its current attempt. The actor must own the parent goal and session. An exact repeat of the submission preserves the link. Delivery uses the existing inbox order and wake-up so a parent can receive a result between model calls or after a restart.

The transaction that records the child's verdict, cancellation or uncertain effect also enqueues its result. A verified result references the immutable certificate. An uncertain result identifies the action that needs review. The result is attributed to its child attempt and to the parent attempt recorded at admission. The parent's outcome remains subject to its own contract.

## Recurring goal timers

The actor who owns the goal and session can register a recurring timer while work is queued, active, or awaiting evidence. Each tick uses the timer ID and due time as its occurrence ID. Inbox insertion, wake-up and schedule advancement commit together. Inbox delivery records the associated goal ID on the event.

Schema 8 stops a goal's timers in the transaction that records a verdict, closes for review or starts cancellation. Occurrences already in the inbox stay available for delivery. A later attempt can register a new timer. Existing session timers retain their schedules during migration.

## Requester notifications

The transaction that records a verdict, a final cancellation, or an uncertain effect that closes for review also writes a notification for the requester. The notification records the attempt and references the certificate or uncertain action when available. The client polls and acknowledges notifications by ID. A result stays available until its requester acknowledges receipt.

Schema 9 creates notifications for prior outcomes from stored certificates, final cancellation events, and recorded uncertain effects that closed an attempt for review. A retry records a new outcome under its own attempt. It preserves earlier notifications and acknowledgments.

## Limits of the first topology

One Rust process can hold a scheduler, workers, gateway, and local database while preserving these interfaces. Multi-host scheduling later requires a storage-backed claim and a shared event store. The first release tests crash and duplicate delivery with more than one worker instance in the same process and after a process restart. Its report must state the topology that was tested.

- [Lovable inbox, trajectory, activation, and reconciler](https://lovable.dev/blog/how-lovable-agents-work-together)
- [Anthropic session and worker separation](https://www.anthropic.com/research/managed-agents)

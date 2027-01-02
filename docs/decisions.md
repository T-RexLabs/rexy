# Assumptions and decisions to review

The user requested a Rust general-purpose harness that can extend itself, verify suitable goals with Bend or Lean, and improve through evaluation. The following implementation choices make a first release testable. They can be changed through a recorded design decision while preserving the accepted behavior.

| Choice | Why it was selected | Change procedure |
|---|---|---|
| SQLite in one process | Transactions and restart tests are easy to run locally | Preserve event, inbox, claim, and migration tests when replacing storage |
| One real HTTP model adapter plus fake model | Real operation and offline replay are both testable | Keep the model interface and offline acceptance suite stable |
| Bend for one formal contract | Exercises the intended proof path without requiring a law for every conversation | Review contract meaning and retain pass/fail fixtures |
| Lua plugin in a separate process | Provides one concrete extension path with bounded authority | Keep the manifest, gateway, and isolation tests |
| OpenEnv adapter after the native eval runner | Offline reset, step, and state can be established in Rust first | Reuse the same scenarios and verdicts through the adapter |
| Human approval for promoting self-changes | Prevents a candidate from selecting itself as the active judge | A later promotion policy must have its own approved evaluation |
| Deliver child results through the parent inbox | One transaction can record the result and wake the parent. The same lease rule and delivery order apply to messages and child results. | Schema 7 adds links for new child sessions. Existing sessions keep their current delivery history. |
| Stop recurring timers on a goal status change | One SQLite transaction updates the goal and stops its schedules, so a separate scheduler connection cannot enqueue another occurrence after closure. | Schema 8 adds optional goal links to timers and their inbox items. Saved session timers continue from their next due time. |
| Check rollback readers before release migration | Apply migrations to consistent SQLite copies and open them with the rollback executable before changing either live database. | Bind the database paths to the control record. If the original executable cannot read the new schema, review a compatibility build with its own revision. |
| Store requester notifications with the goal outcome | The client can retrieve a result after the worker exits. Separate acknowledgment permits repeated delivery by stable ID. | Schema 9 creates the outbox and reconstructs outcomes from existing certificates and audit events. |
| Run the operator-approved evaluator before accepting a candidate | The evaluator compares both executables on the same private inputs and retains separate evidence for each. | Staged candidates can acquire this evidence before acceptance. The active release and rollback records keep their existing format. |
| Keep verifier storage filenames distinct from runtime names | A registry can retain distinct compiled rules, and each verifier gets the file its interface expects in a private execution directory. | A manifest may set an artifact's `runtime_name`. Legacy manifests retain their prior digests and execution paths. |
| Keep Lua revisions available after rollback | Goals keep the Lua version they received at admission. The rollback executable still needs those revisions when it restores the previous default. | An explicit `null` default allows previously pinned versions to run while leaving Lua disabled for new goals. |

Use the [Code with intent procedure](intent-integration.md) for source organization. Domain vocabulary remains a project design decision. Keep the existing formatter and lint configuration.

## Workload boundary

The host owns request interpretation, goal classification, tool registration, model instructions, and observation collectors. The shared harness owns durable admission, scheduling, tool authority, and certificate persistence.

Schema 13 accepts host-defined goal identifiers while retaining the existing goal rows and their pins. The default CLI builds without workload adapters. The default OpenAI policy uses a new replay identity. A host that restores saved work must supply the provider and policy revision used to record it.

Exercise the boundary with a host that registers a tool, a collector, and a contract for a goal type it defines itself. Keep migration and pinned-artifact checks as regressions. [Integration guide](integration.md)

## Rexy local client and server

Rexy is a host application in the same Rust workspace. The TUI starts a local child process and communicates through versioned JSON-RPC frames on its standard input and output. The server assembles the model and worker. It projects the shared harness event history for display and uses the original sequence as the replay cursor. This keeps the client independent of the database and provider APIs.

Schema 14 adds a session pause record. The scheduler filters paused sessions and the active worker checks the record at model and tool boundaries. Resuming clears the pause and queues work in one transaction. Existing sessions start with no pause record. Model requests run outside database write transactions.

Schema 21 records a receipt after automatic memory capture commits. The receipt contains the source message sequence. Retries use the same memory identity and emit at most one receipt per source message in a session. The server derives tool outcomes and memory context counts from existing history and sends all activity in an optional field on each history page. Clients can use the same replay cursor with or without activity.

Schema 22 records the measured duration of the successful provider call with its response. The worker measures elapsed time with a monotonic clock outside the response write transaction. Earlier responses keep their original history and have no duration. Clients receive optional timing fields in the existing history protocol.

## Model budgets and recovery

The runtime uses the provider's local input estimate to check the run allowance and any known model context window before it stores and sends a request. It can replace old projected messages with excerpts from saved tool outcomes. These excerpts are session data; they do not grant authority or serve as completion evidence. The runtime records the exact projection for replay. It compacts without another provider call.

Schema 25 marks a response that exceeded its budget as audit-only and records that its work needs a fresh model call. The response payload, the decision to suppress its actions, and the pending work marker commit in the same transaction. Earlier events and turn states keep their recorded meaning.

## Tool authority for ordinary turns

Hosts can pin tool names and versions for an owned session. The worker advertises those tools in the exact saved model request. A tool proposal identifies a name. The worker derives the turn identity and owner from trusted state. The gateway commits the dispatch and releases its write transaction before calling the adapter.

Schema 15 adds session tool pins and lets the existing action ledger refer to a model input sequence. Existing goal actions retain their identity and attempt. Turn actions use the same lease and outcome audit events. The host can reconcile an interrupted action by its original ID. Legacy model requests keep their existing representation when the session has no turn tools.

## Linux command boundary

The server stages the workspace through the same directory handles and path policy as the read-only tools. The staging object owns the private directory until process execution and output collection finish. Its digest identifies the copied state for a later approval record.

The Linux backend uses Bubblewrap with isolated user, process, network, IPC, and UTS namespaces. It uses separate mounts for the staged workspace and scratch space. The launcher clears inherited environment variables before entering the sandbox. The server kills and reaps the launcher on cancellation or failure. A Linux host that cannot create the required namespaces reports commands unavailable.

## Command approval and recovery

Rexy keeps command requests in a separate SQLite ledger for each workspace and provider mode. The saved intent holds its session, tool action, argument vector, working directory, sandbox policy, and snapshot digest. The client sends the digest it reviewed with its decision. The server verifies session ownership and commits the decision before a runner can claim the request.

One runner holds an operating system file lock for the workspace ledger. It marks a claim running, releases the database operation, and then stages and checks the workspace. It records an output only after the sandbox exits. The next lock holder settles abandoned claims as interrupted. Approved requests that were never claimed remain eligible.

On macOS, the operator can opt into a separate Linux development image for automatic commands. Provision mise, the pinned Rust toolchain, and locked dependencies before execution. The guest receives a read-only project snapshot and a private build disk with a fixed capacity. The cache lease covers the launcher lifetime. The broker binds reuse to the workspace, snapshot, and image identity, and clears that binding before launch. The guest syncs the disk before it returns a result. An interrupted launch or changed binding starts from an empty disk. External inputs use disposable storage. Reviewed commands use the standard guest. Existing command rows retain their recorded standard policy. Development command rows record their image identity in the policy field.

## Bundled task verification

The default workspace task contract uses a separate model request for rule review, a typed observation collector, and a compiled Bend verdict checker. A new task pins the checker, review policy, and probe environment. The broker retains earlier installed contracts in local state. Operator registries keep their original approval and verifier path. New macOS task probes can use the provisioned Rust image with private, disposable build storage. The rules remain data. The host checks both the rule controls and the observed result.

## Improvement suggestions

The command runner records a suggestion with the third matching failed exit in the same workspace, working directory, and sandbox policy. It saves the three command IDs and the suggestion in the same transaction as the last command outcome. This rule uses the local command ledger and needs no evaluation suite or provider request. It reports the observed pattern as a possible guidance change. The operator can dismiss it or request a draft.

The command ledger adds a suggestion table and indexes when it opens. Existing command records retain their IDs and can supply prior failures when the runner records a new outcome. Older drafts remain available with no suggestion link. The local scheduler uses saved draft and trial state to advance suggestions. It can bind an unassigned approved replay by exact failure identity. It retries an interrupted stage once and records why a trial cannot start. Promotion still records the operator decision against a qualifying trial.

## Reviewed workspace edits

Rexy persists the exact starting file and proposed contents as one edit. The client fetches a derived diff and sends the stored digest with its decision. Approval checks the starting bytes again, moves the current file into a private recovery directory, checks the moved original, and publishes the proposed file only if the live name is free.

The file-operation lock covers approval, application, and recovery. On restart, Rexy restores a lifted original if its live name is free. If another process saved a file at that name, Rexy retains the original in the recovery directory and shows its path. It never replays an interrupted edit automatically.

An approved test command can bind the edit digest to its staged workspace digest. The runner applies the saved edit to the private copy and then starts the command with the normal sandbox policy.

## Working notes in interactive sessions

The model can include an objective, findings, and a next step with its tool proposals. The worker derives the next request's working notes from handled responses and checks that cited results exist in the same session. The notes stay available when the transcript is compacted. A response that asks for a missing prerequisite ends the turn and keeps the prerequisite for follow-up. An ordinary reply clears the previous working state.

The event log retains the original responses and tool outcomes. A worker that resumes an older unanswered request saves its updated projection before calling the provider. The store closes that write transaction before the model call. These notes provide context for planning, and goal verification continues to use the approved contract and observed evidence.

## macOS command boundary

A signed App Sandbox probe denied access to its host fixture. Direct Xcode Clang produced a sample binary which the helper could not execute. The probe also allowed a child to create a separate process session. Rexy uses Apple Virtualization for command execution on macOS.

The signed VM launcher owns one short-lived guest. It configures entropy and a Virtio console device with one raw output port. Rexy appends the approved workspace copy and command arguments to the guest boot input. The guest runs as an unprivileged user with a read-only project and bounded scratch. It reports bounded output through the console port. The host monitor owns the launcher and its lifetime pipe. If the monitor exits, EOF stops the launcher and the guest.

The built guest contains a Debian toolchain. This backend runs Linux commands inside the VM. [Apple Virtualization](https://developer.apple.com/documentation/virtualization/running-linux-in-a-virtual-machine)

## Windows command boundary

Rexy creates a new Less Privileged AppContainer for each approved Windows command. The launcher grants access to the staged project and a private scratch directory for that profile. It constructs the child's environment from the Windows system directory and scratch paths. It checks the child's token and Job Object membership before it resumes the initial thread. [Launch an AppContainer](https://learn.microsoft.com/en-us/windows/win32/secauthz/implementing-an-appcontainer)

The Job Object limits memory, process count, and CPU time. The Win32 launcher limits elapsed time and output. It owns the job handle and watches the broker's stdin pipe. Cancellation or EOF ends the job. The launcher removes the AppContainer profile after the job has no active processes. The Windows backend relies on AppContainer for file and network access. [Windows Job Objects](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)

## Workspace modes and one-time access

Rexy stores the selected mode as a host preference for the owned session. Work is the default. Plan hides edit tools and rejects live edits, including approval of a pending diff. Changing a mode requires an unleased session. The fork transaction copies the preference.

New model requests pass an explicit preview choice. Earlier edit and command intents keep their review behavior. A Work edit uses the existing edit lock, revision checks, ledger, and recovery journal. The event stream displays a bounded preview of the applied diff.

Automatic commands stay under the turn lease and use the native backend. On Linux, a command can declare a limited set of files to publish from its private writable copy. Publication checks each live preimage and uses the edit ledger for per-file recovery. A command failure or interruption does not start publication. The other native backends use read-only snapshots and private scratch.

An external access request belongs to one live action in one server and session. A decision consumes it once. The server checks the canonical path and file identity again before use. A restart loses pending access and reconciles the tool action as unknown. Linux and macOS commands can receive an approved filtered copy as read-only input.

The Linux HTTPS relay uses a private Unix socket mounted into the sandbox after approval. It accepts bounded GET requests to one TLS origin, discards caller headers, disables redirects, and excludes local and special-use addresses. The sandbox still has a separate network namespace. Startup probes command access to the socket before advertising the capability.

## Related findings and improvement replays

Schema 28 adds an advisory inbox record. The session lease still controls history writes. The activation queries use a view that excludes advisory records, so receipt alone does not start a turn. The worker can import them during an ordinary run. The dedicated event type distinguishes saved findings from user instructions and goal input. Existing events and payload identities remain valid through migration.

Workspace history joins committed local records under the current workspace and actor. The index is a bounded search projection. The source stores retain authority over the excerpt. Git and content identities accompany observations when available. An operator-managed scripted command fixture can establish whether improved guidance follows the expected recovery. The fixture and the candidate stay bound to the existing reviewed promotion path.

## Workspace Git inspection

The turn gateway registers a single Git capability with typed, read-only operations. The server locates a repository within the workspace and checks that its metadata and object store are local. Local external includes and alternate object stores are outside this capability. The Git adapter builds its own arguments and disables optional writes, external diff commands, and network protocols. Each child process has an elapsed time and output limit. The ordinary workspace path policy continues to protect raw Git metadata.

## Named Markdown knowledge authority

Knowledge has no implicit corpus or index. Trusted project Lua can opt in a workspace-relative directory only; user Lua alone can assign an absolute directory to workspaces or their component-wise ancestor scopes. A project may not shadow a user alias. `AGENTS.md` is guidance and cannot grant this authority. Returned text is reference evidence only.

The host resolves aliases, uses the regular file boundary and action controls, and exposes only reads to Code Mode. Saves require an explicitly writable collection, Work mode and create-or-replace revision semantics. Retired v1 `knowledge.search` and `knowledge.open` pins resolve to unavailable adapters without changing stored pins or reviving implicit access. Named search uses `knowledge.find` so it can be added to both existing and new sessions.

`/knowledge init` and the model tool `knowledge.init` share one Work-mode operation for an explicit opt-in. Unlike discovering a conventional folder or editing project Lua, it authorizes only a newly created `knowledge/` directory under the fixed `project` alias. Rexy records that directory's identity outside the checkout in private per-workspace state and checks it on open. An existing path, an ignored destination, or an overlapping configured collection does not grant access. If creation is interrupted before recording the opt-in, the leftover directory is not adopted. Existing configurations need no migration and keep their authority; an empty discovery result provides opt-in guidance. The model path is journaled and subject to normal tool hooks; the slash command is a direct owner RPC without inference.

## Autonomous task completion

The interactive host can admit a goal from the latest owned user message under the active session lease. The owner approves the task contract and the evaluator executable together. The evaluator checks intent and coverage. The task checker compares actual observations with the qualified rules. This keeps rule generation open to the working model and keeps the completion decision in the coordinator. The host requires typed file or CLI predicates so a generated rule cannot run an arbitrary checker on the host.

The admission transaction saves the qualified rules and a separate model brief. Repair reuses the brief and the original contract pin. The recorded verdict and the idempotent repair schedule use existing SQLite records. Recovery under a new lease can schedule a missing repair from a saved failure. Session pages add an optional task event projection. Existing file checks keep their contract and storage.

Bundled task policy v3 adds `file_contains` and `cli_status` predicates. Exact whole-file text could not describe a change inside a file over 4 KiB, and exact stdout could not describe a passing test suite, so ordinary coding requests had no admissible rule. The new predicates stay typed: the collector reports fragment presence or an exit status, and the checker still compares expected and observed values. The policy, checker, and Bend artifacts form a new contract revision. Goals admitted under v2 keep their pin.

When the task reviewer rejects the rules twice for the same request, the default gate now lets that request write without a task goal. The rejection events record the reason, the task projection reports Unverified, and the model is told to say the result is unverified. This trades the earlier hard block for visible, unverified progress. No verdict is recorded, so an unverified request cannot appear as verified. `REXY_TASK_GATE=strict` restores the hard block for a broker.

The macOS guests include Debian's Python 3. In a live session on a Python repository, every `cli_status` rule ran `python3` and exited 127 in the guest, so no Python change could be verified, and a failing test went unnoticed. The rule schema also tells the model to choose fragments it knows before writing, such as a signature or an option name, and to start a command in the sandbox before using it in a CLI rule. Predicted test bodies had caused false failures on correct changes. These are model instructions, not contract changes, so the policy revision is unchanged.

Bundled task policy v4 requires every `file_contains` fragment to appear verbatim in its rule's source, and tells the reviewer to name only commands, modules, and functions found in the sources or the request. In live sessions on a Python repository, the worker and the reviewer predicted test names, helper constants, and implementation lines, and the reviewer added hidden CLI probes that called functions the project does not have. Every such rule failed correct work, and because the fragments were hidden the model could not repair them, so no task reached Verified while the project's own tests passed. Admission narrows the worker's `file_contains` rules to their sourced fragments and drops a rule left empty; it rejects the proposal with `task_fragment_unsourced` only when no rule remains, and it rejects reviewer rules that contain an unsourced fragment. Because sourced fragments come from the user's own words or from existing files, the condition text now lists them, so a repair can see what is missing. Over the same four requests the verified count rose from none to two; the remaining failures were fragments copied from request prose and a test command without the project's import path. The policy text change forms a new contract revision; goals admitted under v3 keep their pin. This change needs owner review.

Bundled task policy v5 makes each rule an observable example of the requested behavior and checks it against the unchanged workspace. Every rule declares `baseline: fails` for the requested change or `baseline: passes` for behavior that must keep working, and at least one rule must fail. Before review, Rexy runs the worker's rules on the current workspace and rejects the proposal with `task_baseline_mismatch` when a result differs, returning the observed value and an output tail. A reviewer rule that misses its baseline is dropped, because the model cannot see or repair it. CLI rules may compare stderr and give input on stdin. A repeated proposal for an accepted task gets a `task_already_accepted` reminder instead of a verification, and no repair starts while a user message waits. In v4, rules predicted test names and output the model had not run, so correct work failed and an unrunnable rule looked identical to missing work.

The agreement suite in `evals/task-gate` compares Rexy's verdict on four requests to a pinned Python repository with hidden host checks. Before these changes (run 8), one verdict out of four agreed with the hidden checks, with two false failures and one dropped request. The first v5 run (run 9) agreed on none: rules read input from a file that did not exist or from stdin with nothing to read, so they could never pass, and the driver scored one task before it finished. With stdin input and a driver that waits for a final state (run 10), two out of four agreed, both verified on the first attempt, and the project's own tests passed. The remaining disagreements were a reviewer reply that could not be parsed twice, leaving the request unverified, and exact stdout for a formatting choice the request left open, which failed correct work three times. Exact output can only state examples; a requirement such as "a newline separates the blocks" needs a property over all inputs, which is the purpose of Bend laws and is not part of this revision. The policy text forms a new contract revision; goals admitted under v4 keep their pin. This change needs owner review.

Bundled task policy v6 adds a `cli_matches` predicate: a CLI rule whose stdout must match each of up to eight regular expressions. In run 10 the worker wrote exact stdout for a request that fixed only a property of the output, a line break between blocks, and left the separator around inline text open. The implementation printed `Again\n!` where the rule expected `Again !`, so correct work failed three times and the repair could not change the rule. The same output also fused `x` and `Para`, a real defect that the hidden check missed; a pattern for the stated property passes the first and still fails the second. The collector records the exit code and one match result per pattern, so the Bend checker still compares expected and observed values and its laws are unchanged. Patterns use the Rust `regex` engine, which runs in linear time, and admission rejects a pattern that does not compile within 256 KiB. The schema asks the worker whether the request determines every character of the output, and the reviewer policy replaces exact stdout that fixes an open formatting choice with patterns.

Three admission changes came from repeated runs of that one request. In the first v6 runs, proposals that left out a rule's `source_sequence` or a CLI rule's `exit_code` used up both attempts before any rule ran, so a missing source now refers to the request and a missing exit code expects 0; a rule with those defaults is no weaker than one written out in full and still has to pass its baseline and the review. When the reviewer turned the worker's exact stdout into patterns, the refined rule was private because its predicate differed from every proposed one, so a failure gave the worker nothing to repair and three attempts changed no code. A reviewer rule that runs the same command, input, directory, and build as a proposed rule, or reads the same file, is now visible; a rule with the reviewer's own command or input stays private. A `task_rule_controls_failed` rejection now names the rule and control at fault without values. Over single-request runs on `preserve blocks`, the first v6 text verified none of three, and the final version verified three of four; the fourth proposed fragments of tests the worker planned to write and ended unverified. The hidden check for that request then gained an inline-spacing check, because two failures it scored as false were real defects: `xPara` in run 10 and `<p>First<span> inner</span></p>` printing `Firstinner`. Under that check one of the three verified runs is a false verification: its output split `First` and `inner` across lines, and no rule tested text inside a paragraph. The full suite gave three of four agreeing verdicts before these changes (run 11) and three of four after (run 12), with different requests disagreeing each time, so four requests cannot separate the change from run-to-run variation. The policy text and checker inputs form a new contract revision; goals admitted under v5 keep their pin. The owner approved v6 on 2026-12-03 to see how it performs in use, accepting that the four-request suite cannot yet show an improvement.

Bundled task policy v7 includes bounded, ordered assistant reply context next to the existing user and workspace sources. The observed IRC task failed admission even after the user confirmed the proposed scope, and the reviewer received the confirmation without the assistant reply it referred to. The assistant reply is never a rule source and cannot grant authority on its own. The reviewer distinguishes insufficient coverage and unavailable probes from unresolved intent; the worker receives a specific retry diagnostic. Development instructions require ordinary tests and builds even when task admission ends unverified. These are admission and execution guidance changes, not changes to the Bend checker or evidence schema. New tasks pin the new policy artifact; existing tasks retain their recorded contract revision and evidence identity.

## Training sessions and seeded platform evaluation

The server owns training jobs and stores paired observations. The model generates prompts and proposed guidance. The host chooses the checker and gives each trial its own starting files. A portable profile names the case and contract identities. Import runs the same cases again before the profile can be used. The pinned revision belongs to the new session.

The platform owns its evaluation schedule. Each case uses disposable connection and workspace state. The host records the resulting API response and provider state before it invokes the checker. Reports use their own database and remain available after the fixture server stops.

## Lua runner process

Server-side Lua runs in `rexy-lua-runner`, a separate executable installed with the server. Each call starts a fresh process with an empty environment, an empty scratch directory as its working directory, and piped standard streams. Before reading input on Linux and macOS, the runner caps CPU time at 10 seconds, created file size and child processes at zero, and open descriptors at its three standard streams. Linux also caps the address space at 512 MiB. Before running any Lua, the process locks in the selected CPU budget (two seconds by default). Inherited lower limits remain in force. The Lua VM keeps its own allocator limit (8 MiB by default) and instruction budget and has no file, operating system, package, debug, or code-loading functions. Lua reaches the host only through `rexy.call(capability, argument)`, which the host answers for capabilities the operator granted and refuses for the rest. The host kills and reaps the process at its deadline, on cancellation, or when its output exceeds 1 MiB. Windows runs the same process without the resource limits and relies on the deadline and the VM limits.

Where the platform provides a sandbox launcher, the host also starts the runner inside it. On Linux, Bubblewrap gives it new user, process, network, IPC, and UTS namespaces, mounts only the system library directories and the runner itself read-only, and adds an empty `/tmp`. On macOS, a Seatbelt profile denies everything except starting the runner, reading system libraries and the loader cache, and reading file metadata. The server probes the sandbox at startup. When it cannot launch the isolated runner, model programs are unavailable. Plugin and hook execution can use the direct runner. The command sandbox's VM and AppContainer backends are not used here because each call starts a fresh process, and a VM boot per hook would dominate every tool call. The TUI's `ui.lua` continues to run in the client process, because it can only describe display changes and call host-mediated client actions.

## Model-written read programs

The terminal server hosts an ephemeral Lua interpreter through the shared worker's `ToolProgram` interface. A model can filter results and choose dependent reads without another provider request. Installed plugins retain their operator pins and grants. Generated code requires a working OS sandbox and never uses the direct launch fallback.

The worker checks the saved request and the adapter's explicit `program_source` before dispatch. One program can read from one source. This prevents a local read from becoming an argument to an external service in the same program. MCP calls retain their Work-mode restriction. Each read passes through the usual validation, policy and session pin checks. Only adapters that support concurrent reads can run in a batch.

Schema 37 adds the nullable `actions.program_parent` reference. Existing actions remain top-level actions. A child belongs to a dispatched parent in the same session, turn, run and actor. The store commits each intent before execution. The worker holds no write transaction while the runner or adapters execute. The model history excludes child calls and results so each provider call has exactly one matching result. The audit history retains the reads and the parent carries their result sequences on success.

An interrupted program has no saved interpreter state. Recovery accounts for each dispatched read and leaves the parent outcome unknown instead of restarting the script. Program output is model-authored and cannot certify a goal. Hosts must opt into both the interpreter and individual read adapters.

## Host hooks for turn actions

`Gateway::set_turn_policy` lets a host refuse a turn action after the gateway records its dispatch and before the adapter runs. The refusal is saved as the action's failed outcome, so it appears in history like any other tool failure. The policy receives the tool name and arguments and can only return a refusal code; it cannot grant a capability, alter arguments, or skip the record. Recovery of interrupted actions does not consult it, because recovery only observes an earlier dispatch.

Rexy uses it for `hooks.tool_call` in its configuration files. The hook runs in the Lua runner with no capabilities. Any error, timeout, or unrecognized result refuses the call, so a broken hook fails closed. `"review"` refuses a command that requested automatic execution and leaves reviewed commands to the existing approval flow. Configuration without hooks installs no policy, and earlier sessions keep their recorded outcomes.

## Host commands and command permissions

Approved by the owner on 2026-12-04 to make Rexy usable for daily programming. Commands in the native sandbox see a read-only copy of the project with no network, so the agent cannot run formatters, code generators, dependency installs, or the project's own toolchain on macOS. Rexy adds a host execution mode: a command runs on the operator's machine in the real workspace with the host toolchain.

A host command runs only after a permission check decides `allow`, or after the operator approves it. The check, in order:

1. Rexy splits the command into simple commands. An argument vector is one simple command. A `sh -c`, `bash -c`, or `zsh -c` script is parsed into its pipelines and lists. A script with command substitution, subshells, groups, control flow, here-documents, or process substitution cannot be analyzed and asks.
2. Wrappers such as `timeout`, `nice`, `nohup`, `time`, `command`, and leading variable assignments are removed before matching.
3. Operator rules from `init.lua` and `.rexy/config.lua`, plus approvals saved with "always allow", apply in the order deny, ask, allow, regardless of specificity. Any simple command that matches deny or ask decides the whole command. Allow requires every simple command to match. Deny and ask also match the program's file name, so `/usr/bin/curl` meets a `curl *` rule; allow matches only the written program, so `./cargo` does not meet `cargo *`.
4. Fixed high-risk patterns always ask, even when an allow rule matches: privilege escalation, recursive deletion, Git commands that discard work or reach a remote, piping a download into a shell, raw disk and permission tools, redirects outside the workspace, arguments naming credential files, and interpreters or wrappers that hide the command they run (`python -c`, `eval`, `xargs`, `find -exec`).
5. A small read-only set (`ls`, `cat`, `grep`, `rg`, read-only `git`, and similar, without write flags) is allowed without a rule.
6. Anything else asks. An optional model reviewer, added later and off by default, may decide some of these; it can only refuse or allow what reaches it, and it fails closed.
7. `hooks.tool_call` still runs and can refuse any call.

An approved or allowed host command runs inside an operating system profile: Seatbelt on macOS and Bubblewrap on Linux. Writes are limited to the workspace and private temporary directories, `.git` stays read-only except for [scoped Git writes](#scoped-git-writes), and secret-named environment variables (`*KEY*`, `*SECRET*`, `*TOKEN*`, `*PASSWORD*`) are removed. Network access follows `permissions.network`, on by default and enforced off by the same profile when the operator disables it. An approval covers one exact command in one exact environment; a failed run is never retried elsewhere without a new decision. A command that needs to write outside the workspace needs a separate approval to run without confinement. Every decision is recorded with the rule, risk pattern, or approval that produced it.

Hosts without Seatbelt or Bubblewrap keep the existing sandboxed commands and do not offer host execution. The native sandbox remains available for commands the operator wants isolated.

Rules in a workspace's `.rexy/config.lua` can only make commands safer: they may add ask and deny rules and turn the network or host commands off, but allow rules and turning either on belong to the operator's `init.lua`. Host commands run in Work mode; requests that need an isolated copy (reviewing a pending edit, publishing outputs, external inputs, HTTPS grants) keep using the native sandbox. The recorded policy includes the network setting, so changing it invalidates pending approvals. "Always allow" saves the check's suggested prefix rules in Rexy's state for that workspace only, never in a file the workspace can edit; the operator lists and removes them with `/permissions`. Background processes a command starts are stopped with it.

This changes the authority of generated code from "isolated" to "isolated unless the permission check or the operator allows it, and then confined to the workspace". Existing sessions keep their recorded command policies, and sandboxed commands keep their current meaning.

The default read-only set includes the exact inventory queries `mise --version`, `dotnet --list-sdks`, and `dotnet --list-runtimes`. These checks do not need project-specific configuration. Additional arguments, writes through redirection, and other invocations still need a permission decision. Operator ask and deny rules retain precedence. Pending reviews keep their recorded policy.

## Scoped Git writes

A permitted `git add` previously failed when Git tried to create `.git/index.lock`. Work mode now uses the existing host command ledger for Git changes. The separate `workspace.git` tool stays read-only. Only a recognized direct argument vector at the workspace repository root can request writable Git metadata. An allow rule for a shell or wrapper never extends this access to a nested command.

The permission check reserves broad staging, history integration, destructive forms and remote writes for explicit operator approval. Named staging, unstaging, a commit with an explicit message, branch creation and ordinary switching can use independent review. The host limits network access to approved pull and push commands within the configured policy. The system Git process starts with a clean environment. Repository config files and hooks remain protected, and Git hooks, credential helpers and interactive editors are disabled. The operator's Git identity and signing settings still apply.

The command snapshot binds the workspace, directory and arguments to HEAD, its current local branch ref, the index, packed refs and repository config files. The host repeats the metadata checks and digest before launch. A mismatch or missing binding makes the command stale. This checks for changes across a review delay. It provides no lock against concurrent Git activity and does not freeze working files, other loose refs or remote state. Existing command rows and protocol fields retain their format.

## Session modes and independent command review

Approved by the owner on 2026-12-05. Distinguish work authority from the purpose of a read-only conversation. Work is the default for new sessions. Read-only mode permits protected-path-filtered inspection, not command execution, edits, external file access, or automatic task verification. Plan mode shares those restrictions and instructs the model to propose an implementation plan instead of implementing it. Mode selection is a session preference, not a model tool. Pending commands cannot be approved outside Work; switching into a restricted mode requires a released worker lease and no approved or running command. Shift+Tab cycles the three modes through the existing Lua-remappable mode action.

Replace the last step of the host command decision with an independent reviewer for unresolved analyzable commands. The deterministic gate retains priority for explicit operator rules, direct protected paths, fixed risks and explicit previews. A separately prompted request uses the configured session connection and bounded saved context, with no tools or ability to change command arguments. It returns allow, deny, or ask and a short reason. A valid allow applies to the exact invocation under host confinement with network off; it does not update saved rules. Denial is recorded in the original tool outcome and does not execute. Invalid, unavailable, or uncertain review requires operator approval. Existing explicit allow rules and human approvals keep the configured network policy except for local Git writes, which always run offline. Offline mode retains deterministic command review. Native isolated commands retain their existing containment and explicit-review behavior. The reviewer does not provide a deterministic security guarantee for arbitrary program behavior; the isolated read-only modes do not expose the host command capability.

This follows the independent review approach described by [Claude Code](https://code.claude.com/docs/en/permission-modes), [Codex](https://learn.chatgpt.com/docs/sandboxing/auto-review) and [Hermes](https://hermesagent.com/docs/user-guide/security), rather than expanding command-name allowlists or relying on the work model to authorize itself. [Pi](https://docs.pi.dev/latest/security) and [OpenCode](https://opencode.ai/docs/permissions/) illustrate the independent importance of containment and explicit tool permissions.

Existing persisted Work and Plan values retain their names; Read-only adds a new value. Existing command decisions and goal contracts keep their identities. No completion rule changes.


## Task-specific instruction profiles

Select task guidance separately from execution modes and optional advisory triage. A workspace model proposes a typed profile for the current user message; the worker accepts one selection, records it through the existing model turn and supplies the host-owned instruction revision in subsequent saved requests. The profile grants no authority, tools or completion status. Direct replies and existing model responses remain compatible. A later user message may select a new profile; an accepted profile survives a repair for its original request.

Proposed bundled admission policy v8 strengthens coverage review for broad implementation work. The reviewer uses the authorized scope, not the worker's profile alone, to assess material behavior families. A few representative checks are not sufficient for a broad standard if other applicable requirements remain unchecked. Unavailable coverage remains an explicit limitation. This is an admission guidance revision, not a change to the checker, evidence schema, or verdict semantics. New tasks pin a distinct policy artifact and prior goals retain their original contract pin.


### Mapped broad-task admission (proposed policy v9)

The live IRC session selected the standards profile but both proposals were rejected as unavailable, without a specific missing capability or requirement. Its sources were fetched but not supplied as verified references to the reviewer, and compaction later discarded the unverified rejection from model context. Require a bounded requirement-to-rule mapping for broad profiles. Validate saved excerpts and rule positions; give the independent reviewer the authorized scope, validated reference context, verification environment and measured baseline status. The reviewer must return the same requirement identities with updated rule positions, or identify gaps without exposing private inputs. Recheck changed reviewer rules before acceptance rather than dropping a mapped requirement. Retain the unverified decision for the current request in host work state and do not admit another proposal for that request after terminal fallback. Mark web fetches at their requested character limit as incomplete.

The new policy is a separately pinned admission artifact. Checker logic, evidence schema, verdict meaning and existing goal pins do not change. A mapped plan still needs a successful independent review and complete observed verdict. The mapping does not prove that the model enumerated every normative requirement.


### Retain the draft across task admission retries

A live IRC proposal contained seven requirement families. A malformed regular expression caused local admission to reject it. The next stateless provider request contained the rejection but omitted the proposal; the revised proposal lost requirement families before review. Retain the latest rejected draft for the current request in work state, identify the malformed rule position and parser error, and prevent a revision from silently dropping provisional requirement identities. Store the draft in the existing durable model-response record and expose bounded exact reads when it cannot fit inline. Retire the draft on admission or terminal fallback. This changes proposal continuity, not the independent checker, contract revision, retry budget or authorization policy.


### Reconcile provisional requirement revisions by independent review

Live session `session-a698ca6a67` retained its exact rejected proposal. It then expanded two rules and five families into eight rules and eight families; all five original family descriptions changed. The host's exact-name guard rejected the revision before baseline collection or independent review. Separate stable requirement IDs from editable descriptions. Send the prior model-authored coverage, bounded prior rules, and rejection alongside the current proposal to the independent reviewer. Require a structural reconciliation of every prior family, including explicit reasons for justified splits, merges, or removal. IDs and reconciliation are not proof of semantic equivalence. The reviewer judges material coverage against the authorized request. Existing accepted goals retain their pins. The new reviewer policy is v10; retry limits, checker verdict semantics, and authorization policy are unchanged.


### Separate structural corrections from qualification revisions

In live session `session-85aac1c0d9`, the second CLI rule exceeded the existing 1600-byte argument bound (1708 bytes). Local validation returned a generic predicate error; its correction reached independent review, but the reviewer's coverage rejection exhausted the common retry limit. Distinguish a trusted host's local structural validation from measured qualification and reviewer failures. Both budgets allow one revision, and exhaustion of either retains the current strict or unverified outcome. Count immutable rejection records after the current user request, treating legacy unclassified records conservatively as qualification failures. Report both counts and exact public predicate diagnostics; do not disclose private reviewer checks. No change to rule bounds, checker contract, repair budget, or tool authority.


### Pipeline native task qualification and implementation

In live session `session-ed03e9f081`, qualification took 226 seconds and delayed the first edit until 418 seconds after the request. Three public checks used an identical build; all four reviewer checks changed, causing the build prerequisite to repeat. Three reviewer scripts contained literal carriage returns in Python string literals. The failed pre-change builds hid their invalid syntax. The same three status checks failed in all three repair attempts; the worker saw no public checks and a generic private failure message.

For bundled native CLI tasks in normal Work mode, capture and record the pre-change snapshot before permitting implementation. An isolated qualification job uses owned inputs and the same snapshot across reviewer phases and proposal revisions. The leased worker alone records and admits the result. At completion it waits for qualification and delivers the result before independent verification. Strict and external gates remain synchronous. If the process loses the snapshot, do not substitute a changed workspace; terminate this admission unverified. Bound retained qualification lanes and cancel obsolete work. Parse recognized inline interpreter scripts in the isolated guest without executing them before builds; distinguish invalid probe infrastructure from an application mismatch. Reuse only identical failed build preparation on the same baseline and environment. Preserve public proposal checks and report failed requirement families without private probe inputs. Policy v11 pins the revised reviewer guidance; existing verifier contracts and their recorded observations remain immutable.

### Make ordinary Work implementation-first

Live session `session-c09056b352` reached its first edit after 224 seconds. Asynchronous qualification removed the wait after the proposal, but the worker still spent the initial turns on task profiling, toolchain checks and proposal generation.

For the bundled evaluator, normal Work starts implementation directly. Capture the filtered baseline at the first potential mutation and start independent acceptance planning from the authorized user message, prior dialogue and bounded saved references. The marker identifies the actual triggering work response, not a fabricated proposal. The worker proceeds without approval of the verifier plan. Require a complete, sourced coverage mapping and measured baseline before admitting the goal. A malformed or contradictory private check permits one independent repair against the same baseline and requirement identities, not a new work-model proposal. If qualification cannot establish complete observations, record the task as unverified. Keep the existing permission decisions, strict gate, explicit registries, final checker and repair rules. Policy v12 pins the new evaluator guidance; prior contract and observation identities remain unchanged.

The job loop records a baseline, independent plan outcome and actual final verdict. The existing matched-trial evaluation and improvement workflow remains the separate learning loop, with explicit promotion; do not add a second autonomous promotion path. Compare the same request, starting state, model and checker policy when measuring improvements. Report first mutation latency separately from verified completion latency and distinguish product defects from probe or environment failures.

The matched macOS TUI fixture used the same empty Go workspace, user request, scripted provider, private check counterexample and bundled policy for both paths. Default Work saved its first edit after 42 ms, from its first model response, while qualification took 106.37 seconds after baseline capture. The legacy proposal path saved its first edit after 61 ms, after the profile and proposal responses, and qualification took 158.98 seconds. Both produced one Bend pass on the requested deliverable. These measurements isolate the harness path and native probes; they do not estimate live-provider generation latency. The default path repaired an invalid private probe internally without a second worker proposal and retained the original baseline. An independent loopback file fixture also exercised incomplete coverage (unverified) and an actual incorrect result (failed, then verified on attempt two with the same contract and a different observation identity).

The final candidate passed `mise exec -- make check build doctor` (602 passed, three ignored, no failures), the pinned Bend 2.0.40 proof script (eight suites), both matched native qualification fixtures, and the strict native Go/TCP development fixture. The strict fixture retained operator permission decisions and independently passed its held-out check. The owner of the background lane retains the filtered snapshot until admission or lane removal; the worker alone records the durable marker and goal, and a lost snapshot still produces an unverified result rather than recapture. No live model request, installed-client change, or CI run was part of these results.

### Make independent task verification opt-in for default Work

Measured default Work delays were dominated by verification, not by the requested change. Qualification took 106 to 226 seconds (106.37 seconds in the matched macOS fixture, 226 seconds in `session-ed03e9f081`), and first edits followed 224 to 418 seconds after the request. The worker also waited for the pending qualification at completion and could suspend with `task_qualification_pending` or `verification_time_limit`. The owner decided to take qualification off the default Work critical path.

An ordinary Work request now runs as plain work: no qualification job, no baseline capture, no wait at completion and no task profile turn, and the run finishes when the model replies. The conversation model receives ordinary validation duties but none of the verification state or prose (`task_rule_schema`, `task_rules_available`, `host_owned_verification`, `task_profile_source`, and the host-owned or proposal workflow guidance). Verification runs only when requested: `/verify-task on` sets a durable session preference through the new `session.verification` call, `REXY_TASK_GATE=strict` or `proposal` and an explicit `REXY_TASK_REGISTRY` retain their own gates, and `/verify-file` is unchanged. The preference is per session, so a request does not carry a hidden flag. The model's `progress.intent` remains an accepted response, but it starts nothing by itself.

When verification runs, its meaning is unchanged: the completion rule, the contract pins, the evaluator guidance and the certificates are the same, and a lost baseline still ends unverified. The change is only which requests enter that path. Counterexample: before the change, a default Work request whose work state carried `host_owned_verification` and `task_rules_available` reached the model, and its first mutation started a qualification job; the new loopback test failed on that state and passes with it absent, and the same fixture with the preference on still qualifies and verifies. The scripted macOS and native-guest fixtures were not rerun in this environment.

### Align ordinary work with the two-loop execution vision

The live .NET/mise IRC request `session-52afc7f032` on the policy v12 build inspected an empty workspace and host toolchain in 6.1 seconds. Its next response generated 5,116 output tokens in 103.2 seconds. The 17,560-byte patch exceeded the undisclosed 16,384-byte limit. Qualification began before rejection. The first applied edit arrived at 199.4 seconds; the request ended at 316.0 seconds with a successful host build and parser tests, an unverified task, and no observed TCP integration result. The configured private guest did not provide .NET. These are distinct execution, tool-contract, qualification and capability faults, not one verifier latency fault.

Keep the existing worker, authority gateway, durable goal and certificate paths. Advertise the actual UTF-8 patch and file limits, return a specific bounded recovery diagnostic, and validate the call before host verification preparation. Ask for small, applicable implementation steps rather than a whole application in one response. Carry advisory task type, constraints and intended observations in the normal work response; project the saved interpretation and approved profile guidance during subsequent work and repair, but never use that interpretation as user authority. Record the bundled guest profile and detected development inventory during the existing readiness check; no extra guest boot is required to discover this information. The evaluator guidance in policy v13 treats capability gaps separately from ambiguous scope and retains the existing independent completion rule.

The improvement path derives a compact assessment from the completed request's immutable event history. `/train` and explicit guidance drafts consume it without starting a new learning process on the critical path. Existing automatic improvement drafts and comparisons start only while no foreground session is leased or ready to run. A successful run is not a verified goal or a quality grade. Preserve the existing matched comparisons and operator promotion; a defect owned by a tool, checker or environment must not cause arbitrary new instructions. See the two operational loops in [the vision](vision.md).

An independent basic IRC check of a disposable copy of the original live artifact built with zero warnings and errors and passed seven local observations (listen, registration of two clients, ping/pong, join, channel and private delivery, part notification); a listener-only control failed. The original Rexy verdict remained unverified. Thus the earlier missing runtime was a verification capability gap, not proof of defective IRC behavior. This modest grader is retained for a matched live candidate trial and does not prove full IRC conformance.

Validation of the local candidate on main revision `0030bf6` plus this diff: `mise exec -- make check build doctor` returned zero (605 passed, three ignored, zero failures), and the pinned Bend 2.0.40 script passed all eight proof suites. The native macOS sandbox qualification passed all ten checks. The default Work TUI fixture used the actual native guest and a scripted local provider: persisted intent was available to the independent reviewer and subsequent work; the detected guest inventory contained Go, Rust, mise, Python and the C compiler; the verifier retained its original baseline through a private probe repair; the final independent Bend verdict passed and `/train` displayed the settled run and verified result. The fixture measured 38 ms to first applied edit, which is not a live-model latency result. The loopback file fixture reproduced the oversized patch rejection before qualification, preserved task intent across a product repair, and recorded the original rejection in the final assessment. Foreground scheduling and restricted-mode prompts retain separate regression checks. Static validation has no external effects; the gateway still enforces its authorization boundary at dispatch. The assessment reads committed records and cannot change the goal, verifier, stored history or active guidance. No live candidate trial, installation, commit, or CI run was performed.

### Run independent read-only tool calls concurrently

A model response that proposed three `web.fetch` calls spent about 2.1 seconds on them because the worker dispatched every turn-tool call one after another, although none of them has a side effect. A tool now opts in with `TurnTool::concurrent_read`, and only tools whose calls are side-effect free and need no store access while they run do so: workspace read, search, list and Git inspection, workspace history search and read, and the built-in web tools on their default endpoint. Edits, commands, Lua, `external.*`, MCP tools, `session.tool_result` (it reads the store) and anything that needs approval stay sequential.

The durable protocol is unchanged in meaning: every intent in a contiguous run of such calls is committed in proposal order before any of them executes, the results are committed in proposal order afterwards, and a non-concurrent or refused call closes the run first. Interrupted batches leave intents without results, which the existing reconcile path settles. Counterexample: three fixture reads that each sleep 300 ms finished in under 750 ms, where the same calls without the capability take at least 900 ms; the same tests check event order, the barrier, a stop request and a pause during the batch.

### Use native tool calling for model providers

The OpenAI Chat adapter sent the whole saved request as one JSON user message and forced `json_object` output, so the model answered with a JSON envelope (`{"finish":"turn_tools","calls":[...]}`). Nothing in a request stayed stable, so the provider could not cache any of it. The model had to escape JSON inside JSON, and reply text streamed only after the envelope's `"text":"` prefix. The owner decided to move providers to native tool calling.

The adapter now renders the same neutral request as a stable system prompt, a sorted list of native tools (turn tools, goal tools and the control tools `update_plan`, `request_user_input`, `propose_goal`, `select_task_profile` and `propose_task`), and a conversation of native messages. Saved tool intents and results become native calls and results paired by action ID. A pair with a missing half stays visible as tagged text. The per-turn `work_state` record and other volatile notes come last, so the system prompt, the tools and the earlier conversation form an identical prefix on consecutive turns, and the request carries a `prompt_cache_key` derived from a hash of the session ID. Text streams to the draft from the first delta, tool-call fragments accumulate by index, and `reasoning_effort` is sent when the connection sets it. The worker, store, gateway and verification path keep their contracts: the model still returns the same `Content` values. The provider revision is `openai-chat-v4`.

The Anthropic Messages adapter (`anthropic-messages-v2`) and the OpenAI Responses adapter, which serves ChatGPT sign-in and the platform (`chatgpt-responses-v2`, `openai-responses-v2`), now use the same renderer, so every adapter uses native tool calling and the JSON envelope instructions, `json_object` mode and the reply-prefix draft parser were removed. Anthropic sends `tools` with `input_schema`, pairs `tool_use` and `tool_result` blocks by call ID, merges consecutive user content to keep roles alternating, and marks the last tool, the system block and the last stable conversation block with `cache_control` (three of the four allowed breakpoints). It reads `input_json_delta` fragments per content block and `cache_read_input_tokens` as cached input. Responses sends function tools, `function_call` and `function_call_output` items paired by `call_id`, `prompt_cache_key` and `parallel_tool_calls`, keeps `store: false`, and reads `response.function_call_arguments.delta` fragments, falling back to the streamed items when the ChatGPT plan endpoint completes with an empty output list. `reasoning_effort` also reaches Responses as `reasoning.effort`; Anthropic ignores it by rejecting the setting, since extended thinking would require storing and replaying reasoning blocks. The triage classifier keeps its plain-text label contract through the same adapters.

Compatibility: a saved request recorded under the previous revision follows the existing provider-revision path (`provider_selection_changed`, `retry_with_selected_model`). The saved neutral request remains valid input to the new renderer, so existing sessions continue. The owner accepts that sessions recorded under the envelope format may become read-only if a later change makes them incompatible. Counterexamples are unit and fixture tests: a request with turn tools sends native `tools` and no `response_format`; paired and broken histories render as described; a streamed tool call becomes `TurnTools` or `Work` with the original tool names for every adapter; control tools become `Waiting`, `GoalRequest`, `TaskProfile` and `TaskRequest`; the rendered prefix is byte-identical across two turns; and a forged tool name is rejected.

A live tool-heavy session exposed another native rendering defect: the continuous projection omits non-reply model outputs, and the renderer grouped all adjacent tool records into one assistant batch. Appending the next action inserted its call before prior results, changing the stable wire prefix and misrepresenting causality. Of 47 ordinary responses, 44 reported the same 2,816 cached input tokens despite growing history. Replaying the saved ordering identified 22 rewritten prefixes among 23 append-only transitions in the neutral projection.

The chronological projection now includes the recorded model input sequence in each tool intent. Native rendering keeps actions from that turn together and closes its batch before a later turn. Older checkpoints without the sequence use the intent-after-result boundary, retaining legacy parallel batches and avoiding retroactive regrouping. The original events, action identities, provider selection and verification contracts stay unchanged. Incomplete pairs still render as tagged observations rather than fabricated native calls. A native unit counterexample and an isolated real TUI and server fixture failed against the previous implementation: the latter rewrote request 3. The candidate passed eight requests, nine tool results, all seven stable-prefix transitions and a session restart from a fresh Git-initialized workspace. A loopback Responses adapter check exercises the same ordering with the plan wire format. These checks do not establish live cache hits or latency.

### Compact long sessions with a model-written summary

The worker compacted at seven eighths of the usable window by replacing older records with 100 to 190 character excerpts in a summary capped at 2,400 bytes, and it removed records from the front of the request. With catalog windows of 400,000 to 1,000,000 tokens and 32 KiB per record, the model lost the reasons and findings of earlier work at its first compaction, and each compaction rewrote the start of the request, so the provider's prompt cache missed.

Compaction now has two stages that change what the model sees. At 60% of the usable window the oldest tool results become stubs that name the tool and sequence (`session.tool_result` retrieves them), down to about 40%, except the most recent results, the current turn and every user message. At 85% the model writes the summary in one call that reuses the request prefix, and the summary replaces the summarized records while the newest records stay verbatim. A failed summary falls back to the former excerpts, and a provider overflow forces compaction. The checkpoint stores the stubs and the summary, so later requests only append. The event log keeps every record, the completion rule is untouched, and no contract version changes.

Counterexamples are `sdk/harness-runtime/tests/compaction.rs` and a checkpoint unit test. With both stages disabled, all four tests failed: no stub reached a request, no summarization call was made and no `summary` checkpoint was saved. With them enabled, a 24-call session sends stubs for the old results and whole recent ones, consecutive requests between clearings share an identical prefix, a 30-call session in a 9,000-token window makes exactly one summarization call, a failing call leaves an `excerpt` checkpoint with its `fallback` code and the run finishes, and a restart reuses the saved summary without a second call. A checkpoint saved before `kind` existed still loads as an excerpt. The summarization call is recorded in the checkpoint rather than as a model turn, so a crash between the call and the checkpoint repeats the call. Live-provider quality of the summaries was not measured.

A subsequent live development run with an unknown-model 32,768-token window exposed an unbounded summary cost. Before the operator paused the run, it saved 47 ordinary responses and 12 summary responses. The intervals from the preceding event to the saved summary checkpoints totaled 713 seconds of a 1,226-second run. Summaries used 206,561 input and 34,745 output tokens; the latter exceeded the 13,372 ordinary output tokens. The usage report omitted summary responses. The retained tool-result budget also counted a result before adding its potentially large call arguments.

The worker now budgets each complete retained call/result pair, limits a summary to one sixteenth of the usable window (at most 8,192 tokens), and requires the projected result to save at least 10% of the usable window and leave it at or below 70%. It checks this before requesting a summary and again before using the response. If the response ignores its limit or fails to free the required space, it keeps the old projection until deterministic excerpt compaction replaces it. The checkpoint retains the discarded response and measured usage; the session report counts all saved summary responses. In a matched 40-step local fixture with a 32,768-token window, realistic fixed request overhead and substantial tool-call arguments, the baseline requested seven summaries with an 8,192-token allowance each. The candidate requested four with a 1,536-token allowance each and continued all 40 steps. Separate fixtures reject an oversized response and avoid a summary call when there is insufficient headroom. These fixtures establish the compaction policy and accounting, not a measured live-provider speedup. The approved goal and verification contracts are unchanged.

### Discover extension tools and skills on demand

The worker sent every pinned turn tool on every request and cut the list silently at 64 definitions. Pins sort by name, so with enough MCP, plugin or skill tools the names `lua.`, `mcp.` and `skill.` filled the list and `session.tool_result` and `workspace.*` were the tools that fell off. Each Agent Skill was also its own tool, so skills used tool slots and their descriptions lived only in tool schemas. Selection accuracy drops past 30 to 50 tools, and Anthropic's tool search, Claude Code's deferred MCP tools and the Agent Skills specification's progressive disclosure all keep descriptions or names visible and load the rest on demand.

Built-in tools are now always offered and never cut. Extension tools (MCP and Lua plugins) are offered directly while a session has at most eight of them and their definitions stay under 16 KiB. Above that they are deferred: the request lists them by name and version only, the model sees a built-in `tool_search` tool, and `work_state.tool_discovery` records how many tools are deferred and how to find them. `tool_search` takes `query` and an optional `limit` (default 5), ranks extension tools by BM25 over their names, descriptions and argument names, returns each match with its description and argument schema, and loads up to 24 tools per session. Its saved result lists the tools it loaded, so a restart derives the same loaded set from the event history without new storage. A loaded tool follows the stable tool list in load order. The catalog renders turn tools in request order, so the earlier tools keep their bytes and the provider's cache of them stays valid. The worker still validates and authorizes every call as before; a call to a deferred tool that no search loaded is rejected with `tool_not_loaded` and a hint to use `tool_search`, and nothing runs. Pins are unchanged, so tool versions stay pinned per session.

Skills are an index plus one loader. The `skill.load` tool lists each pinned skill with a description of at most 160 characters and its location in its own description, which is fixed for the session and so sits in the stable prefix. `skill.load {name, offset?}` returns up to 16 KiB of `SKILL.md` and names the bundled files. The per-skill `skill.<name>.<revision>` pins remain: they carry the content revision, `skill.load` reads only the revision the session pinned, and trust gating is unchanged because a skill still has to be loaded by the operator's configuration or an approved guidance revision. A session whose pins lack `skill.load` still sees the per-skill tools, so older sessions continue.

Counterexamples are fixture tests. With 70 extension tools the request offers every built-in and `tool_search` and reports 70 deferred tools; before the change the first 64 pins by name were sent and the built-ins were cut. With 20 MCP-style tools none is offered, a search for a keyword finds one, and the next request appends it after the unchanged earlier tools. A call to an unloaded tool is rejected and executes nothing. A restart keeps the loaded tool. Skills appear in the index, `skill.load` returns the body, a skill the session did not pin is refused, and a session pinned only to a per-skill tool still reads it.

## Shared storage for model requests and checkpoints

Long sessions save much of the same history on each turn. Schema 38 stores reusable parts of new model inputs and context checkpoints of at least 16 KiB in an immutable table. It groups messages by their serialized boundaries and separates tool definitions so a changed prefix can reuse the remainder. Each snapshot contains an ordered list of chunk IDs. Reading one snapshot does not require replaying earlier turns.

The event digest still covers the original bytes. The `payloads` view returns those bytes to the store and SQL readers. Chunks, the snapshot and the event commit in the same transaction. The migration keeps existing payloads inline, so it avoids rewriting history and does not reclaim space in an existing database. Older workers that support only earlier schema versions cannot open the upgraded store for writing.

## Local computation in read programs

Hosts may declare a deterministic argument-only operation as `ProgramAccess::Pure`.
For example, a checksum can process a build record without taking ownership of
its data source. Such a call neither sets nor clears the source selected by the
first read. The host must enforce purity in its own implementation. Never infer
it from a remote read-only hint. Calls still require ordinary screening, budgets
and audit records. The default derives read access from the existing source
declaration and denies tools without a source.

## Discovery inside a program

A host can allow a pinned extension to run inside a program without loading
its full definition into future model requests. The saved request and live
adapter must both permit deferred access. Discovery checks the same version,
availability, exposure and source restrictions as dispatch. The gateway still
screens arguments and records each read. A fixture with ten deferred tools
allows just one. Lua can find and call it, a guessed second name fails before
execution, and all ten remain deferred on the next model request.

## Pattern matching inside a Lua program

The runner owns the regex cache for one execution. It accepts strings already
available to the program and needs no gateway grant. Rust allocations and
matching work are outside Lua's instruction hook, so all operations share
bounded input, compilation, call and extraction allowances. The process CPU
limit and host deadline still apply. An empty pattern can produce 1,000 results
from 999 ASCII characters. A subsequent capture in the same program fails
before allocation, even though no matching text has been copied.

## User budgets for model programs

Only the operator can grant extra CPU, elapsed time, instructions or Lua heap
space. Replacing extension declarations in a workspace preserves user budgets.
A versioned request carries explicit VM and CPU limits from the host to the
child. The child validates these values again before constructing the VM.
A loop that exceeds the default instruction budget succeeds with 500,000
instructions. It stops again in a fresh default runner. A zero memory limit
would disable the allocator guard, so both sides reject it.

## Product ownership and SDK distribution

The SDK and Terminal share one Cargo workspace so an execution change and its local protocol and presentation can be reviewed together. Independent release tags let a Rust host pin its own revision. The Platform host owns its application state, HTTP surface, grants, workflow contracts and release process in a separate repository. It consumes the same SDK and optional workspace checker through pinned Git dependencies.

The split changes source ownership only. Each host continues to choose its contracts, observations and tools. Existing evidence and certificates retain their original identities. Preserve the previous executable and state backup when upgrading a host. Restore the matching pair if an upgrade cannot read old state. The original source remains in Git history.

## Session command permissions

A workspace permission rule previously had to cover repeated development commands across sessions, or each invocation needed another decision. A command could pass review and then fail when a tool opened protected user state. A pending review also continued to look like a blocker after later work had finished.

Keep command policy in the terminal server. Session preferences select Restricted, Standard or Trusted. Existing sessions without a preference retain Restricted. The server sets Standard on new sessions. The workspace mode and the operator's explicit rules remain authoritative. Routine local commands run under host confinement with networking disabled. The verifier still uses its own snapshot and toolchain. An unavailable guest prerequisite does not change the required evidence.

A session grant references an immutable command in the workspace ledger. An additive SQLite table records eligibility and approval. The ledger commits a grant with the approval and removes a wake-up with withdrawal. An earlier review remains inspectable until explicitly resolved. Protocol 7 adds an optional profile in event pages, optional permission metadata, a session policy method and review decisions. The original workspace rule methods remain available.

Use private tool state for local commands. Require separate approval for host network requests. For authenticated operations, bind a named service to its method, fixed endpoint, credential source and result fields. The server reads a bearer token at dispatch and never includes it in command arguments. A changed binding invalidates pending approval. This limits the destination and avoids placing a token in a project process. An interrupted remote request has an unknown outcome and must be reconciled before retry.

A pending command has no execution authority. Changing a profile leaves the request pending and retains the reviewed scope. The server checks the current profile before accepting approval. Active turns and already authorized commands keep their execution boundary. Changing a profile cannot turn an old network request into account access.

A private CLI configuration let a version check pass but could not establish account access. A GitHub adapter handled two operations and left the same problem for other CLIs. The server now treats user configuration and network access as separate resources for a direct command. The model cannot select an arbitrary file or supply the executable path. The server binds a one-time decision to the arguments, working directory, installed executable, configuration directory and network scope. A changed installation or directory identity makes the approval stale. Older service approvals cannot authorize a general command.

The host runner executes the original argument vector under the existing OS sandbox. The same process group, cancellation, timeout, temporary state and output limits apply. The selected configuration directory stays read-only. The process and its children can use saved credentials, and output enters the command ledger. The review makes this risk explicit. Named services remain available for operations that require fixed endpoints and filtered fields.

### Repeated commands and isolated checks

A successful account operation did not help a later status check. F2 now offers a session grant for eligible direct CLI requests. Reuse requires the exact reviewed binding, including network scope. A general allow rule cannot supply this authority. Older pending requests keep their original choices. A change to an argument still requires review. Only the operator can map a CLI to a custom installation, configuration directory or token name. Token use and disposable writable copies always require a separate decision. Changes in a temporary copy must not replace the operator's login.

An unconfigured mise shim hid an installed interpreter. A confined lookup before launch can select the next system executable when no version is selected. Retrying after a failure could duplicate side effects.

A verbose preflight closed the test process's pipe, and a shell workaround needed a decision the operator could not give. Review now binds the isolated request to its staged snapshot and guest policy. The macOS development guest drains both streams and retains bounded tails for command preflights. Task verification continues to collect evidence directly under its approved policy.

The offline session decision keeps its original meaning. Clients must receive the separate configuration offer and send the corresponding decision. Older clients can still approve once. A task proposal can end a model turn while its goal remains queued. Command review can use the original bounded owner instructions only for that delivered, runnable task. A settled or cancelled task supplies no additional authority.

### Session prefixes for configured commands

Two log checks used different run IDs and flags. Exact approval required a second review. A failed cache write then led to a third request through a separate API command. Configured CLIs now receive a private XDG cache for the lifetime of the process group.

F2 offers a separate prefix decision for a literal program and two plain words. Confirmation permits variable trailing arguments with the same executable identity, configuration directory, working directory and network scope. These arguments can change remote effects. The server checks each new invocation against operator rules and fixed risks. The server records prefix selection and approval in the same transaction. An earlier client, a one-time decision or an exact session grant cannot activate the prefix. Revocation removes the parent grant. The prefix alone supplies no authority.

### Confined commands and explicit tool trust

A new executable named `./new-tool check` waited for approval because it had no allow rule. A list of familiar tool names could not cover project scripts. Standard now runs eligible commands offline under the host sandbox. Trusted follows the operator network setting. Restricted keeps independent review. The same decision controls the preflight of an isolated check. The verifier still uses its own snapshot and policy.

The native macOS counterexample now writes a workspace log and fails to write `.git/config`. Restricted leaves the same request pending without a reviewer. An explicit preview, file removal and a recognized publish request still wait. Command analysis cannot identify all effects of project code. Host confinement permits reads outside the workspace and access to local Unix sockets.

A separate confirmation grants one installed CLI access to a read-only configuration directory across working directories and future Trusted sessions in this workspace. The server stores approval and grant selection in one transaction. Each use checks current rules, installation identity, directory identity and network scope. A new decision is required after replacement. User configuration can explicitly trust a program by name across workspaces. Only the operator can set that policy. Session, workspace and user grants have separate revocation controls.

### Explicit read methods and replies during approval

A live model retrieved the same job log with `gh api PATH` and `gh api --method GET PATH`. The latter requested approval despite matching workspace trust. The scanner now checks the method value for API commands and curl. A single GET or HEAD keeps the ordinary policy. Other flags and operator rules still apply. The original counterexample now reuses the grant. A POST to the same target still waits for review.

In a second counterexample the operator decided a command while the provider was composing its approval request. The client received an obsolete request followed by the command result. Rexy now checks the session, action and command ID of the latest resumable approval. The runtime holds that draft and checks again before recording a reply or a waiting message. A decision supersedes that response. The store saves the raw response and its usage with the existing suppression flag and closes that turn without a retry. The command ledger retains responsibility for delivering the outcome. A pending request still shows its reply. A newer delivery or a tool call proceeds normally.

## Authorize terminal commands with embedded Cedar policies

A command previously passed through separate profile, reviewer and resource checks. The same operation could acquire different permissions depending on the path through those checks. The terminal server now derives facts from the scanner, the operator settings and the requested resources. It validates the embedded policy set against its schema once per process. Cedar controls direct execution, eligibility to ask or delegate review, automatic network access and eligibility to use session and tool grants. A denial of execution alone never authorizes escalation. Any evaluation error blocks admission.

The server checks ownership and Work mode before authorization. The policy sees only the current session and command with server-derived attributes. The workspace ledger still checks the exact executable, configuration, working directory and network bindings required for each type of grant. The operator must select an offered scope. Rexy checks the current policy again at approval and the recorded binding before launch. The operating system enforces confinement. Command inspection cannot establish what arbitrary project code does.

Embedding Cedar adds a dependency and increases binary size. It keeps authorization local and lets the same rules govern interactive and agent requests. The Lua settings, protocol version, saved decisions, session grants and verification contracts keep their existing formats. A blocking approval now ends the current activation before the next provider call. The existing durable completion message wakes the session. Older tool results retain their previous reply handling.

## Inspect shell commands in Trusted sessions

A version check waited for approval because the shell stored the result of `command -v` in a variable. Repeated formatting checks hit the same limit. The ordinary scanner still handles simple commands. For supported shell substitutions and control flow, the server uses the Tree-sitter Bash grammar and checks each branch, including nested commands. It inspects computed values as data and limits executable lookups to direct inventory queries. A literal `xargs gofmt` target with known options can also receive this classification. The runner receives the original arguments.

The extra parser adds a native dependency. It lets the server distinguish a recognized command from unsupported syntax without running a shell to inspect it. Cedar only permits automatic execution of this class under Trusted with the default reviewer and host confinement. An operator ask or deny pattern disables that automatic path because computed arguments can change a match. Fixed risks and explicit previews retain review. The classification cannot authorize an escalation or a saved grant. Standard and Restricted retain review. No protocol or storage migration is needed.

## Keep work goals across owner requests

A nine-outcome review lost its last outcome in the next model input. A later note without a plan could also hide unfinished work. The worker now derives session roadmaps from the original handled work records. This keeps the complete task list available after compaction and restart without adding a second writable copy or migrating goal contracts.

Keep the roadmap advisory. The owner can inspect it without starting work and select a specific goal for continuation. A new request retains its own tool and verification limits. Offer direct goal admission only when the host implements it.

A plan can be saved for discussion before work begins. Short continuations and exact goal names select saved work without a separate classifier call. The model handles other wording and identifies the user instruction for task changes. Keep deferred and removed tasks visible in the history. Use the existing event stream for the goal below the session title and the task counts beside the current activity. Both open the same roadmap without an additional polling loop.

## Preserve both schema 40 layouts

The first schema 40 build recorded the owner message on model turns. A later build also recorded it on goals. Both stored the same database version. Replaying the whole migration would duplicate a column and fail. Schema 41 checks for the goal column inside the migration transaction and adds it only when missing. Existing goal links and evidence stay intact. Historical records without a link remain unassigned.

An ordinary user request can open its recorded edits without a verification event. The client uses its message sequence in the current session. The server still checks ownership and exact action links. The view does not create a verification result.

## Preserve evidence during ordinary work

The roadmap records outcomes and observations. It cannot force a tool call, remove an authorized tool or shorten the conversation. A newer ambiguous step clears the previous step. The worker checks for repeated actions independently of the roadmap. It checks outcome coverage when the model offers a final reply. This lets a long investigation continue while it produces new results. It also lets a model attempt an early reply, so the review must run before the terminal publishes that reply.

## Separate terminal advice from verification

The operator can enable a bounded pool of sub-agent workers. Each worker has its own store connection. Separate claim scopes keep advisory sessions tool-free and limit Explorers to approved read tools. The interactive worker excludes all child sessions. The server joins the worker threads on shutdown.

An Explorer request records the directory identity, model selection, optional profile and provider generation when required. Reopening the same path can yield a different directory. Each read checks the directory identity and the saved policy. If the binding cannot be confirmed after restart, the operator can still cancel the request. Existing advisory sessions retain their original contract.

An ordinary parent message has no verification contract. The store uses the owner source of a saved root turn to create a non-runnable parent record for review. This keeps the existing child and attempt relationship without adding another user request to the inbox. Recording advice and queuing its delivery share a transaction. The parent retains its own answer and verification requirements.

## Release the parent lease while a sub-agent runs

Schema 42 adds an empty `child_waits` table. Each new wait binds a parent model input to one delegated attempt and an absolute deadline. An exact replay preserves the deadline. The parent releases its lease and schedules a wake in one transaction. This avoids polling the model while the sub-agent works. A matching result or a new owner message can wake the parent early. The deadline bounds the wait if the sub-agent cannot finish. Existing model inputs acquire no waits during upgrade.

## Update work by task ID

A worker recorded four progress notes and changed tasks without updating the task list. The tool required the model to repeat the original plan and match review entries by position. The worker also checked that copy separately when the model replied.

Use one roadmap reconstructed from handled turns. The model creates outcomes once. It reports changes with `update_plan.updates`, using each saved task ID, status, note and supporting result sequences. An update can accompany the next tool call. Omitted tasks retain their state. The terminal, the next model input and the reply check read the same tasks. A successful command can support a reported result. It cannot decide which task is complete. An independent contract still requires its own verdict.

The reader resolves old positional reviews when replaying their original plans. No history rewrite is needed. A retry reuses an unanswered request when its input is unchanged. If a new delivery has arrived, the worker retires the unanswered input under its lease and builds the next request from the event stream. A stored response must still be handled before any new call.

## Separate web discovery from direct page reads

In a research session, three of six page reads failed because the shared search service throttled them. A URL already identifies the site to contact. Sending it through discovery also shares the URL with a third party.

The terminal server now queries a public search index for discovery and reads pages directly. It parses responses locally. The HTTP client filters the socket addresses returned by DNS, checks redirect targets, rejects HTTPS downgrades and uses no proxy or account state. The destination can see the caller's network address. Search can be disabled independently. The command sandbox retains its own network policy.

The built-in version 1 tools retain their public lookup arguments, session permissions and saved result format. Custom endpoint pins do not match these tools. Remove the former endpoint setting before startup. No session pin, saved observation, goal or verifier is rewritten.

## Keep image snapshots with the original prompt

A pasted image path can change or disappear before a retry. The client takes a snapshot when the user pastes the image. Only the composer can attach local images. Typing a path, replaying model output or recalling text cannot cause a file read.

Schema 45 binds the ordered image set to the inbox entry in the same transaction as the text. Reusing the message ID with different image data fails. Text-only history and saved model checkpoints keep their existing format. On dispatch, the worker loads images for the selected user events, keeping the newest complete sets within 16 MiB of encoded data. It marks omitted older sets in the provider input. The read ends before the network call. No goal contract or evidence identity changes.

The terminal uses a distinct protocol 7 method, `session.send_images`. An older server can reject it without silently accepting the prompt as text. Upgrade the server and client together. Older servers cannot open the upgraded database.

## Review one command outside host confinement

A native test that starts Seatbelt can fail under a second Seatbelt policy. Granting loopback access does not solve this. Rexy accepts an explicit request and a reason through `workspace.command`. The server records the scope on the immutable command row. The existing worker selects the launcher from that scope. Environment filtering, process group cleanup, time limits, output capture and resumption use the same path.

The embedded Cedar policy keeps ordinary approvals and reusable grants confined. It blocks escalation in Restricted and when the host cannot grant unrestricted network access. Existing automatic review assumes offline execution. Only the operator can opt into independent review of eligible escalations in Trusted. The reviewer receives the actual file and network scope. A decision covers one invocation in the live workspace. It does not bind the contents of scripts or dependencies. The independent verifier and its evidence rules are unchanged.

## Index saved sessions and workspace history

Schema 46 adds SQLite indexes without rewriting session records. The catalog needs the largest timestamp even if a later record has an earlier timestamp. Preview and title queries need the first delivered prompts in inbox order. Recovery uses a separate sequence limit for the visible page, the latest delivery and the saved reply. Only inherited events require a lookup in the source session.

The workspace search index orders eligible events by time. The query still checks ownership, suppression and nonempty text before applying the record limit. A persistent full-text index would duplicate searchable content and require synchronization when replies are suppressed. The full-text projection stays in memory.

The indexes increase storage, write work and archive verification time. The [measurements](acceptance.md#session-recovery-and-catalog-indexes) cover these costs. The existing migration transaction creates the indexes and checks references before commit. Older servers require a pre-upgrade archive.

## Limit verification history indexes to verification events

A search for a rare verification event can inspect every newer message before it reaches the first match. Schema 47 indexes only events whose kind is `verification`. The workspace lookup uses time order. The session lookup first selects the session, then uses time order. Both use the implicit rowid for ties. A single time index still left SQLite scanning unrelated event kinds for scoped searches.

Direct kind filters allow SQLite to select these indexes. The existing time index still serves unrestricted searches, including the terminal's `/search-history` command. The new indexes do not include verification errors or change verdicts, evidence, ownership checks, suppression or result limits. The [measurements](acceptance.md#sparse-verification-history) include write and storage costs.

## Set delegation policy once and admit one group per user message

Rexy can identify independent work while it plans. A user should be able to describe the result without selecting worker flags. Starting extra model calls can consume quota and expose workspace content. A launch prompt for every request interrupted explicitly delegated work. Auto now permits eligible proposals by default. Ask restores group review, Manual requires an instruction and Off blocks new assignments. A saved session preference overrides the user configuration. The workspace cannot change the user default or worker count.

The server shares five workers across sessions by default. The separate admission limit remains four assignments per message. The first model input explains how a plan enables delegation. This keeps full tool schemas out of ordinary initial requests and gives the model the information it needs before it reports a missing capability. The model judges the benefit. The server checks the saved request, plan, assignments and file scopes before it admits any child.

The decision applies to a single saved model response. An earlier dispatch for the same owner message blocks another group, including after a decline or restart. This can leave part of a group unstarted after an interruption. A new request can propose work again. Ordinary startup excludes earlier child jobs, even when a new group activates the workers. Resuming queued work requires an explicit server option.

The existing session preferences, turn records and action history supply the decision inputs. No schema or verification contract changes are needed. Child runs use bounded workers. The parent remains responsible for checking the result.

## Keep the original workspace for concurrent implementation

The parent can change unrelated files while a child prepares a private patch. Rebuilding the child's input from the live directory made the first parent edit invalidate all further reads. The server now retains the original filtered tree before admission can start the child. Each tool uses a fresh copy checked against the saved digest. Checks can change their disposable copy without changing the saved input.

The server holds at most 16 original trees across sessions to limit temporary storage. The registry lock protects only the map. A reader keeps its tree alive until it releases its reference. Failed admissions release the original immediately. A completed, cancelled or suspended run without a lease or pending activation releases it after settlement. Recovery without the temporary tree still requires the original filtered contents and directory identity.

For new assignments, the parent checks the directory identity, protected paths and all target files under the edit lock. It compares contents, executable flags and absence for additions. A conflict blocks the complete patch before the first write. The decision binds the exact proposal digest. Older assignments retain the full workspace check. A successful child check covers only the private input and patch. The parent remains responsible for integration and verification.

## Keep an answer on the original request

An answer to a pending question supplies a decision for an existing request. Sending it as a new prompt can replace the task. Rendering it as an advisory finding can cause a second request for the same decision.

The session owner answers a specific open question. The store checks the owner and question and reserves the answer ID in the same transaction. The existing inbox delivers it once at a worker boundary. Model context presents that record as `user_answer` with the question sequence. A finding with the same JSON stays advisory. An answer cannot approve access, commands, edits or delegation.

The stored event kind and schema are unchanged. Existing answers use the new label in newly assembled context. Saved model inputs retain their original contents for replay.

## Preserve the request when a delegated result arrives

The first explorer result could leave the parent without an owner source. The next wait for a sibling then failed. Taking the latest user message unconditionally could associate an old report with a different request.

The store traces an imported result through its consumed inbox entry and the current child and parent attempts. It uses the original delegation source only when it matches the owner message at the delivery boundary. Mixed deliveries still fail closed. The report text supplies no authority. The wait still checks the lease, actor and assignment. This uses the existing schema and leaves saved turns unchanged.

## Apply delegated changes under the parent’s edit authority

A parent with permission to edit recreated a frontend while a private patch for the same files waited for approval. This made the proposal obsolete. Work mode now reserves the assigned paths during the request and lets the parent apply a completed patch before its next model call. Children still write only to private copies. If a child stops without submitting a proposal, the parent can take over.

The parent worker acts on newly imported results under its session lease after the inbox transaction commits. The assignment and the current user configuration must both allow automatic application. Older assignments default to manual review. The parent checks the request, attempts, provider selection, workspace and current edit permission. The edit ledger distinguishes automatic decisions from operator decisions. Both use the same lock, target checks and recovery path. Reading history cannot apply a patch. An interruption after import can leave a proposal for manual review.

The user can require review with `delegation.review_patches = true`. A project cannot grant this authority. Command approvals and the verification contract are unchanged. The displayed patch state describes the workspace edit and does not change the child goal verdict.

A large successful private patch could also exhaust the next request budget because the model output repeated the recorded tool arguments. For a single successful large patch, the implementation worker keeps the tool intent and result in context and omits the duplicate model output. The original events, limits and evidence stay intact.

## Keep failed drafts private and make automatic edits reversible

A successful private patch is useful for further tests. It can become obsolete when a replacement fails. The implementation worker checks the final requested patch against the saved tool outcome before delivering a proposal. A failed or rejected replacement withholds the earlier draft. A failed check blocks delivery for its exact patch until that check succeeds. The parent receives the reason and can take over. This decision uses recorded calls and results. The wording of the child reply grants no authority.

An automatically applied patch changes the workspace under the parent’s edit permission. The owning session can inspect and reverse it through the ordinary edit history. Pending proposals and operator decisions keep their separate review path. The reverse edit needs its own approval and the workspace must still match every file in the patch. No change to goal verification, contract identity or the database schema is required.

## Share one deadline across waits in a model turn

A parent can request two independent results in the same response. Schema 47 treated the second goal as a conflicting replay. Schema 48 keeps one wait per model input and child goal. The store still checks the owner message, parent attempt and child attempt. Each additional call uses the first wait’s deadline. Replaying a call cannot change its target attempt or extend the wait.

The worker imports available results before it checks the outstanding waits. It releases its lease and schedules the next wake in one transaction. If any requested result arrived after inbox import, the worker wakes immediately to collect it. The model resumes when all requested results have been imported, the deadline expires or a new owner message interrupts the wait. This uses the existing tool arguments and does not change the number of agents allowed to start.

## Desktop edit review

Desktop uses a private session directory and bundled server. A new project starts in Plan (Read only). An explicit file access choice sets the default for new chats in that folder, bound to its directory identity. Each existing chat retains its server permission across restarts. Standalone chats cannot request file access. Moving a conversation starts a new session without inheriting edit authority.

The desktop operator can switch an idle project chat between Plan, Review (Ask before editing) and EditFiles (Edit files). The store checks for leased, paused, queued and unfinished work in the transaction that changes the preference. The terminal Review restriction remains in force. Command execution, publication and implementation require Work. The gateway restricts desktop project access in both edit modes to workspace list, read, search and three edit tools at selection and dispatch.

Review stages every edit. EditFiles permits immediate writes through the same ledger, protected paths, checkout and revision checks when preview is false. A preview or any file deletion keeps the whole patch pending. Switching access or replaying an action never authorizes an existing proposal. Plan permits inspection and rejection only.

Only the owning operator can decide a staged edit through edit.decide. The client binds the decision to the displayed session, edit ID and digest. The server serializes decisions with its existing edit lock, checks the original content, and records the result for replay. A stale base or interrupted apply is shown separately from success. An accepted decision is never treated as a verification verdict. No verification contracts, actor identities, tool pins or evidence rules change.

Desktop compares the stored before and after images of applied edits in resolution order. A gap in a file’s history or a different checkout prevents a combined reversal. The client sends the selected edit or file, its digest and an optional block index. The server reconstructs the inverse from the ledger, checks the current files and checkout under the edit lock, and records the inverse as another edit. The original decision remains immutable. An inverse that deletes a file requires approval. The terminal’s reviewed reverse-edit workflow is unchanged.

Several conversations can share one Git worktree. Before a branch switch, Desktop uses the bundled server’s read-only `desktop-pending` command to check the local histories for that worktree across providers. The command returns the project path, offline flag, connection name and conversation ID for each conversation with pending edits or an apply in progress. This lets the operator open the correct review even when the sidebar shows a different provider. Titles, messages and edit contents stay in the owning history. Desktop blocks the switch if the check fails. A change of provider uses the existing setup and draft confirmation steps. Opening a proposal does not authorize it.

Two branches can have identical file contents. The edit ledger therefore stores the observed repository, worktree, branch and commit with each Review proposal in one transaction. This record is separate from the Git history recorded at apply time. On approval, the server compares the current checkout with the proposal under the edit lock. If they differ, the server marks the proposal stale and leaves the files intact. Older proposals without a recorded checkout need a new review in a Git project. Projects outside Git retain the file revision checks.


## Desktop conversation scope

A user can start with or without a project and can change that choice. A standalone conversation uses a private directory for server identity. The desktop sets `REXY_CHAT_ONLY=1` on that server. Its gateway allows only the configured built-in public web tools in Plan at discovery and dispatch. Project servers remove the flag. Changing the visible folder alone cannot grant file access to a running session.

Moving a chat opens a new session with the same connection in the destination. Desktop saves earlier user and assistant text locally, with a bounded excerpt visible before the next ordinary send. The source ledger retains tool calls, file revisions, edit IDs and decisions. Older proposals can only be reviewed against the original project and connection. The source remains available if opening the destination fails. The source session retains its permission and verification contract.

## Deleting desktop conversations

Only an explicit local deletion can remove an entire idle conversation. The desktop asks for confirmation, then supplies its project and earlier visits on the same connection to a dedicated helper. The helper checks the registered workspace, owner and desktop mode. It stages each visit with its edit ledger before committing. A refusal during staging rolls back all visits. Separate project databases cannot guarantee atomic recovery from a crash between commits.

Schema 49 keeps ordinary history operations append-only. A single deletion statement consumes its input and releases records used only by the selected conversation. Shared payloads and snapshot chunks remain. A goal, a fork, running work or unresolved tool execution prevents deletion. Approval and verification rules for goals stay unchanged. Deletion grants no model capability and never edits project files.

## Read-only programs in Desktop

Allow Code Mode in desktop chats with or without a project. The installed runner must pass its confinement check. The desktop tool filter still applies to every child action. Separate project, public web and Library reads into distinct program sources. The public web adapters opt in for desktop only. A program can query an active Library grant sequentially. The bridge checks the owner message, selected pages and current access again. Keep writes, commands and window control outside Lua. The provider receives the selected output and read references. Store each underlying result for the activity history.

## Public web research in Desktop

A question about current information can start in any chat. The desktop server permits the existing `web.search` and `web.fetch` capabilities independently of project file access. Registration still requires an online connection and respects the configured web settings. The public reader enforces its existing URL, redirect and response limits. Standalone chats do not gain access to workspace tools, commands, other extensions or browser cookies. Terminal modes are unchanged.

Only a user action can start the desktop image helper. It uses the public reader with HTTPS, same-origin redirects and a 2 MiB limit. It does not expose a new model tool or send the image to the model.

## Read registered notes from a desktop project

The local desktop session database is separate from the terminal database. A user can still consult the same registered Markdown notes through `knowledge.browse` on a private desktop project connection. The server requires an owner session in Plan, Review or Edit Files mode and rejects delegated sessions. The only operations are discovery, listing, literal search, outline and read. The server checks its configured roots and reopens the default terminal registration for this workspace on each request. It reuses the knowledge reader’s path, directory identity and revision checks. Neither the session database nor a project-supplied path can grant a registration. There is no new model tool, write permission or trust in project configuration. Attaching a passage creates an ordinary draft copy after a final revision check.

## Review writes to registered Markdown notes

A user can turn a reply into a durable project decision without giving the model write access to the knowledge system. Desktop now offers a separate owner action, `knowledge.apply`, on a private project connection. The browse interface remains read-only. Discovery returns an opaque directory identity for writable collections when the session permits review or file edits. An idle, non-delegated owner must have one of those modes at apply time. The server reopens the registration, checks the writable flag and compares the reviewed directory identity to the opened directory used for the patch.

Only explicit creation and replacement are supported. The desktop reviews the complete text being written, including a selected Markdown range when applicable. The existing Rust writer validates the path, preimage, size and revision. A stale selection needs a new review. An uncertain save must be inspected before retrying. This adds a local protocol method without changing existing model tools, terminal Work mode, storage schemas or verification contracts.

## Keep desktop facts in the existing scoped memory store

The private desktop server resolves the authenticated actor, workspace and memory policy. Personal facts belong to the standalone chats workspace for the current connection. Project facts belong to the current project on that connection. A grant from another workspace allows reading only. Desktop creates no new grants. The model receives reference data and has no new write tool.

A fact edit or removal compares the complete reviewed row inside the same immediate SQLite transaction as the write. This catches a stale revision and a key recreated with different content or provenance. Forgetting removes the owned row and its grants. Saved model inputs remain historical records. A draft preview uses the worker's matching loop with capture disabled. The last-request view reads the recorded input because the context budget can trim matches before dispatch.

## Manual desktop note saves

The desktop editor uses a separate owner action for a manual save. Chat mode controls agent writes. A direct save also works in a Plan chat within a desktop project. It checks the current registration, writable directory identity, owner, idle session and expected revision. It gives the model no new tool. The existing reviewed write still requires Review or Edit Files.

### Portable Library authority

Desktop owns portable files and applies the same page query to Library and model calls. The private server binds each tool to the sending owner message and routes requests over the existing connection. It receives no filesystem handle. Each message starts with excerpt access alone. Page search and mutation require separate, explicit choices. Never infer these grants from project file access or the terminal knowledge directory registration.

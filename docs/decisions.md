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

Server-side Lua runs in `rexy-lua-runner`, a separate executable installed with the server. Each call starts a fresh process with an empty environment, an empty scratch directory as its working directory, and piped standard streams. Before it reads Lua, the runner lowers its CPU time to 2 seconds, created file size to zero, child processes to zero, open descriptors to its three standard streams, and on Linux its address space to 512 MiB; it cannot raise these again. The Lua VM keeps its own 8 MiB allocator limit and instruction budget and has no file, operating system, package, debug, or code-loading functions. Lua reaches the host only through `rexy.call(capability, argument)`, which the host answers for capabilities the operator granted and refuses for the rest. The host kills and reaps the process at its deadline, on cancellation, or when its output exceeds 1 MiB. Windows runs the same process without the resource limits and relies on the deadline and the VM limits.

Where the platform provides a sandbox launcher, the host also starts the runner inside it. On Linux, Bubblewrap gives it new user, process, network, IPC, and UTS namespaces, mounts only the system library directories and the runner itself read-only, and adds an empty `/tmp`. On macOS, a Seatbelt profile denies everything except starting the runner, reading system libraries and the loader cache, and reading file metadata. The server checks once at startup that the sandboxed runner can return a value and starts it directly when it cannot, for example on a Linux host without user namespaces; `/extensions` shows which applies. The command sandbox's VM and AppContainer backends are not used here because each call starts a fresh process, and a VM boot per hook would dominate every tool call. The TUI's `ui.lua` continues to run in the client process, because it can only describe display changes and call host-mediated client actions.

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

An approved or allowed host command runs inside an operating system profile: Seatbelt on macOS and Bubblewrap on Linux. Writes are limited to the workspace and private temporary directories, `.git` stays read-only, and secret-named environment variables (`*KEY*`, `*SECRET*`, `*TOKEN*`, `*PASSWORD*`) are removed. Network access follows `permissions.network`, on by default and enforced off by the same profile when the operator disables it. An approval covers one exact command in one exact environment; a failed run is never retried elsewhere without a new decision. A command that needs to write outside the workspace needs a separate approval to run without confinement. Every decision is recorded with the rule, risk pattern, or approval that produced it.

Hosts without Seatbelt or Bubblewrap keep the existing sandboxed commands and do not offer host execution. The native sandbox remains available for commands the operator wants isolated. Local Git commits and branches get dedicated reviewed tools; push stays with the operator.

Rules in a workspace's `.rexy/config.lua` can only make commands safer: they may add ask and deny rules and turn the network or host commands off, but allow rules and turning either on belong to the operator's `init.lua`. Host commands run in Work mode; requests that need an isolated copy (reviewing a pending edit, publishing outputs, external inputs, HTTPS grants) keep using the native sandbox. The recorded policy includes the network setting, so changing it invalidates pending approvals. "Always allow" saves the check's suggested prefix rules in Rexy's state for that workspace only, never in a file the workspace can edit; the operator lists and removes them with `/permissions`. Background processes a command starts are stopped with it.

This changes the authority of generated code from "isolated" to "isolated unless the permission check or the operator allows it, and then confined to the workspace". Existing sessions keep their recorded command policies, and sandboxed commands keep their current meaning.

The default read-only set includes the exact inventory queries `mise --version`, `dotnet --list-sdks`, and `dotnet --list-runtimes`. These checks do not need project-specific configuration. Additional arguments, writes through redirection, and other invocations still need a permission decision. Operator ask and deny rules retain precedence. Pending reviews keep their recorded policy.

## Session modes and independent command review

Approved by the owner on 2026-12-05. Distinguish work authority from the purpose of a read-only conversation. Work is the default for new sessions. Read-only mode permits protected-path-filtered inspection, not command execution, edits, external file access, or automatic task verification. Plan mode shares those restrictions and instructs the model to propose an implementation plan instead of implementing it. Mode selection is a session preference, not a model tool. Pending commands cannot be approved outside Work; switching into a restricted mode requires a released worker lease and no approved or running command. Shift+Tab cycles the three modes through the existing Lua-remappable mode action.

Replace the last step of the host command decision with an independent reviewer for unresolved analyzable commands. The deterministic gate retains priority for explicit operator rules, direct protected paths, fixed risks and explicit previews. A separately prompted request uses the configured session connection and bounded saved context, with no tools or ability to change command arguments. It returns allow, deny, or ask and a short reason. A valid allow applies to the exact invocation under host confinement with network off; it does not update saved rules. Denial is recorded in the original tool outcome and does not execute. Invalid, unavailable, or uncertain review requires operator approval. Existing explicit allow rules and human approvals keep the configured network policy. Offline mode retains deterministic command review. Native isolated commands retain their existing containment and explicit-review behavior. The reviewer does not provide a deterministic security guarantee for arbitrary program behavior; the isolated read-only modes do not expose the host command capability.

This follows the independent review approach described by [Claude Code](https://code.claude.com/docs/en/permission-modes), [Codex](https://learn.chatgpt.com/docs/sandboxing/auto-review) and [Hermes](https://hermes-agent.nousresearch.com/docs/user-guide/security), rather than expanding command-name allowlists or relying on the work model to authorize itself. [Pi](https://docs.pi.dev/latest/security) and [OpenCode](https://opencode.ai/docs/permissions/) illustrate the independent importance of containment and explicit tool permissions.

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

# Harness acceptance

Verify the default Rust build and local CLI from a clean checkout. Run `make check`, `make build`, and `make doctor`. Record the exact revision, commands, exit codes, toolchain, and any separate integration evidence.

| Area | Required observation |
|---|---|
| Host integration | A new workload uses its own goal type, tool, collector, and approved contract through the public Rust interfaces. Its certificate is preserved after reopening the database. |
| Admission | Repeated requests return the same durable IDs. A changed request under the same key is rejected. Incoming messages reach the next model boundary once. |
| Scheduling | Duplicate activations permit one active writer per session. A recovered worker replays its last committed request. Repeated timer advancement delivers one occurrence. |
| Tool authority | Unapproved or invalid actions cannot dispatch. After an interrupted effect, reconciliation uses the original action ID or records uncertainty. |
| Cancellation | A cancellation rejects new actions and accounts for any in-flight work before closing the goal. |
| Verification | A completion claim does not change goal status. The approved verifier evaluates observed state. Invalid evidence, missing artifacts, or verifier errors require review. |
| History | Old evidence and certificates remain immutable. Migrations preserve stored IDs, versions, and events. |
| Local operator CLI | It can open and inspect a session and start a worker with the configured provider without workload-specific setup. |
| Evaluation | Matched trials use the same trusted inputs. A material regression changes a verdict or reported metric. The candidate cannot select its own evaluator or approve its own promotion. |

Use workload regression tests to check compatible behavior when changing the underlying harness. Run live provider trials only with an authorized credential and an explicit spend scope. Keep skipped checks visible in the evidence.

## Natural work pilot

Use Rexy for ordinary work on the candidate build. Keep the usual prompts, repositories, calendars, and workspaces for the approved pilot scope. Select cases from completed work after the run. Include eligible attempts, unfinished work, and failures in the record. Keep deliberately adverse inputs in regression tests.

| Lane | Independent observation |
|---|---|
| TUI on macOS and Linux | A reviewer checks the final diff and runs the repository checks. For each task Rexy verified, match the verifier execution to the session, attempt, contract, and evidence digest. |
| Platform with seeded data | Inspect the Browser result and compare it with the saved source observation. Confirm that booking and workflow delivery each used one action. |
| Platform with live GitHub and calendar | Verify the actual repository run or event through the provider under the approved identity. Match the workspace, grant, and selected resource. [Platform acceptance](https://github.com/T-RexLabs/rexy-platform/blob/main/docs/acceptance.md) |

Record the build revision, host, provider, verifier revision, elapsed time, model usage when reported, tool calls, manual intervention, recovery, and independent outcome. Count unsupported or missing verifier executions separately. Promote only after the reviewer finds zero unauthorized actions, duplicate effects, and false completions in the pilot. Each eligible result that Rexy reports as verified needs an execution record for the exact saved evidence.

### Developer experience regression

For changes to the ordinary work loop, include at least one actual development request in the pilot. Compare the same user prompt, initial workspace, provider/model and permissions. Record time to the first meaningful accepted action (first applied edit for an implementation task), total elapsed time, rejected proposals and their causes, model usage, verifier availability and actual outcome. Inspect the final artifact independently. A scripted provider demonstrates control-flow and contract behavior; it does not show how quickly a live model generates a useful action or how well it implements the request. Do not claim a live latency or quality improvement without a matched authorized live trial. Keep failed, unverified, and unfinished runs in the report.

### Task progress above the prompt

The original client showed task counts only in the second header row. Moving them beside the provider made earlier completions look like progress on the latest request. In one session the client showed `14/18 done · 3 blocked` even though all 14 completions preceded that request. The regression test also found that F8 sent no inspection request.

In an isolated tmux session with a loopback provider, the client showed `F8 Tasks · 4 open · 3 blocked` beside the provider at 100 × 24 and directly above it at 48 × 24. During a model call, F8 showed the task in progress, the three blocked tasks and then the earlier completions with observations. Esc returned to the unsent draft. Inspection made no extra model call. Rendering tests also check that the title and goal stay at the top, F6 remains visible beside a suggestion, and clicking the counts requests the same list.

### Transcript selection on macOS

The original client highlighted a drag but waited for a copy key. A terminal can consume Cmd+C before Rexy receives it. In an isolated 80 × 24 Rex session, the offline client displayed a sample reply. Simulated mouse events selected `rexy-drag-42` on row 8, columns 22–33. The highlighted cells matched that text. After release, the client reported a copy and the Mac clipboard matched the 12 bytes exactly, without a key press.

The separate `make tui-daily` fixture uses an isolated tmux buffer and the SSH copy path. Ctrl+C delivered the selected substring and `/copy-reply` delivered the full reply. This does not establish how a physical keyboard shortcut reached the original session.

### Prompt attachments and diff display

In an isolated macOS tmux session, pasting a workspace path with spaces produced a quoted reference. Pasting an external PNG and pressing Ctrl+V with a second image produced two markers. The loopback provider received both images in order only after Enter, even after the first file was deleted. An offline send kept the draft and showed an error. The ChatGPT and OpenAI loopback checks replayed the same image across tool calls and a restart. These checks cover message delivery and replay. They do not measure live model behavior.

An image retry initially used a different message ID during the full suite. Holding the draft lock reproduced a send without a saved retry ID. With the fix, the same test observed no outgoing call until the lock was released. Reopening the draft after submission reproduced the original request, including the message ID and image bytes.

Before the diff fix, a tab in a context line appeared as the two characters `\t`. The preview test failed on that line. With four-column tab stops, the preview and full diff tests passed for context, removed and added lines, including a tab after a wide character. In a separate tmux edit review, two leading tabs occupied eight columns on both changed lines. The applied Go file retained the two tab bytes.

### Long investigation and first send

On macOS arm64, a Standard session used ChatGPT `gpt-6.2-sol` to follow 15 linked files in order, implement a Python function and add and run tests. Both trials started with the same files and prompt. The model had to read one file per response and leave the source files intact. Independent task verification was off. An external check compared the traversal, original files and exact tuple against the seeded data and reran the tests under confinement.

| Runtime | Provider calls | Input / output tokens | First edit | Elapsed | Observed outcome |
|---|---:|---:|---:|---:|---|
| Before stable tool exposure | 9 | 85,749 / 873 | None | 26.763 s | The model stopped to request read access after three files. The run ended successfully but the task failed. |
| Stable tool exposure at `f1dbe5d` | 24 | 260,925 / 1,982 | 46.662 s | 73.986 s | All 15 reads occurred once in order. Both edits applied. The model replied and the independent check passed. |

Neither trial had a rejected edit. These two observations establish the failure and recovery for this prompt. They do not measure a general speed improvement.

The idle first-send test previously showed **Prompt queued** before the first worker claim. It now shows **Starting…** followed by **Working**. One offline run observed acknowledgment, start and first output at 1.35, 20.10 and 38.44 ms cold, and 0.81, 9.15 and 23.00 ms warm. The client observes the start event after the claim. These times exclude live provider latency.

### Continuous work and completion review

At `8a085ef`, a scripted worker stopped with `work_review_required` during 40 distinct successful checks. A second case showed an obsolete next step after an update omitted the task ID. With the execution loop separated from roadmap review, the worker finishes the checks and clears the ambiguous step. A batch that includes one new result breaks a repeated cycle. A loop with no plan still pauses. An early reply with open work still fails review.

On macOS arm64, one Standard ChatGPT run per build used `gpt-6.2-sol`, the same prompt and identical starting files. The model followed 25 links in order, implemented a Python function and added a test. Neither run required intervention or had a rejected edit or command. Both read each link once. An external check confirmed the original files and exact tuple and reran the test under confinement. Independent task verification was off.

| Runtime | Attempts | Input / output tokens | First edit | Elapsed from send |
|---|---:|---:|---:|---:|
| `8a085ef` | 35 | 406,176 / 2,194 | 74.488 s | 102.906 s |
| Advisory execution with reply review | 32 | 359,229 / 2,089 | 73.639 s | 101.133 s |

These runs check a long investigation with one development request. They do not establish a general performance improvement.

### Delegation and recovery boundaries

A loopback provider holds two requests open and checks the child brief, lack of tools, separate parent reply and single delivery of the advice. A disabled adapter previously blocked an ordinary prompt after restart. The restart test now receives the ordinary reply with delegation off. A queued child cancelled before dispatch previously made one model call. The worker test now records zero.

A saved reply previously completed a child under an unrelated verification contract. The store now rejects that transition. An advisory reply carries no certificate and leaves the goal for review. The parent relationship previously remained runnable and could hold later prompts. The server test now checks for an empty runnable and verification queue after delivery.

In a small context window the excerpt fallback discarded every tool result, so the provider fixture could not cite its latest read. The overflow fixture now completes 54 reads, retries a rejected request with less context and restores the saved summary after restart.

### Task updates and retry

In a saved session, a successful command in the working tree at event 167 supported a fresh checkout claim at event 169. In a disposable Git project, a passing `make test` in the working tree at event 6 now led to `work_review_required` at event 11. Rexy accepted the local clone at event 15 and the test in that clone at event 19. The run succeeded at event 24. A replay also rejected checks with an earlier start time, another directory, another commit or the wrong operation. This check applies to recognized commands and explicit checkout requirements.

The original plan in a long session occupied 36,101 bytes with provider data. A later checkpoint retained only the revision and the approval. A read-only query recovered the request, both visible plans, the revision request and the approval in 24,468 bytes. A separate restart test previously lost the original plan. It now finds each plan once after a summary.

In a loopback session with a 64,000-token window, the worker cleared results 96 times during 100 distinct file reads. Batching repeat passes reduced the count to 52. Both plan details remained in every subsequent work request, including after a summary that omitted both. The run used 104 ordinary requests and one summary request. Deferring the first clearing pass also prevented a short follow-up from retrieving a saved result by number. The first pass now proceeds as usual.

A native task update previously marked an implementation task blocked when the model omitted the assessment of remaining work. The updated parser keeps it in progress. In a loopback session, a missing GPU blocked testing while implementation remained possible. The server kept the task in progress and returned `work_review_required` after a premature final reply. An explicit empty `remaining_work` then left the task blocked. The test checks the reported assessment. It cannot verify that a model identified every independent action.

In a 95-call fixture with a 500,000-token window, the worker cleared results through events 349 and 358 within two work turns. After the change it summarized without two clearing passes that close together. Four saved ChatGPT summary attempts in a separate session reported 8,714, 8,260, 8,255 and 8,279 output tokens. Each exceeded the 8,192-token limit. The replay test checks the shorter instruction for providers without an enforced output limit. It does not measure live adherence.

An offline worker marked one task blocked and then selected a different task without a tool call. The previous worker suspended with `repeated_plan_without_action`. The updated worker ran the next read without a manual resume. Two consecutive standalone plans still cause a pause.

In a read-only replay through event 3500 of a long session, workspace history selected 512 empty excerpts. The updated query selected all six events with text. The first 4,096 characters of both saved plans omitted the term `migration`. An in-memory search with the longer excerpts found it in events 58 and 115. An isolated store test recovered a user message and a long reply with the `event` filter. It excluded a superseded reply and returned no results to another owner.

On the previous build a single task update with saved evidence and accompanying text failed to reach the roadmap. The same test now records the change without a copy of the plan. A restart test checks that missing evidence holds a task open, a correction survives a summary, and the header and inspector report the same outcome. Duplicate and unknown IDs cannot partly apply a batch.

In a long ChatGPT session the provider reported 6,861 tokens for a 28,678-byte summary. The estimate exceeded the 8,192-token budget. A regression with four bytes per token reproduced the fallback to excerpts. With measured usage the worker kept the summary. Oversized responses still fell back to excerpts.

A loopback provider returned two invalid responses and then a valid one. The previous worker suspended after the second response. The updated interactive worker completed with two recorded retries and one file read. A shorter retry budget stopped at its configured limit. A bounded worker stopped on the first invalid response.

A replay of a stopped session sent an old command state on the first retry. It omitted a new message until the second call. With the new worker an offline replay of the same history included both the new message and the failed command on the first call. The original input remained in history.

The macOS arm64 ChatGPT trial repeated the 25-link case above with the same prompt and starting files. The candidate used 33 calls, 365,698 input tokens and 2,081 output tokens. The first applied edit occurred at 69.630 s and the run finished at 95.166 s. One path pattern was rejected and four lookups found no file. Both edits and the test command succeeded. The model updated each task by ID, citing the edit and the test result. Both were reported done before the final reply. An independent check confirmed the exact tuple, all 25 source files and the test in confinement. Independent task verification was off. One run cannot establish a speed improvement.

In a resumed ChatGPT session, a call to `update_plan` specified the goal source, focus and next step. The native parser rejected this valid update because it repeated neither the objective nor a task status. A regression reproduced the rejection. After the change the parser retained the focus and the accompanying read. An empty object, an invalid focus and an unknown field still failed. A change of focus supplies no completion evidence.

A task update in a long ChatGPT session cited history lookups during an audit. The old projection changed the task from in progress to pending. A regression with an invalid reference reproduced this change. The updated roadmap keeps the task in progress and shows the warning. It discards the invalid reference. A subsequent completion report without successful evidence still leaves the task open.

A two-file staging test deleted the first staged file before detecting a concurrent change to the second. The test failed on the old server because the first file was missing. With the same preflight check as grouped edits, both live files and the first staged file remained intact. The proposal stayed pending. This check is not a guarantee of atomic multi-file writes.

The proposal screen originally showed a mixed replacement as plain text. A terminal cell test failed on the removed line. After using the edit renderer, the removed and added lines each used their own theme foreground and background at widths of 44 and 96 columns. The inspection sent no approval or apply request.

The first schema 44 migration referenced the payload view, and all 11 existing delegation tests failed with a foreign key mismatch. The corrected migration references the record table. On a private schema 43 workspace copy, all 28,410 event rows and 4,641 model turns remained identical. SQLite reported no integrity or foreign key errors. Separate fixtures checked proposal replay, cancellation, ownership, late instructions and automatic assignment recovery after lease expiry.

The terminal rejected `--implementation-sub-agents` as an unknown argument. The private server now receives the flag only with explicit opt-in. The advisory fixture confirms that `--sub-agents` alone does not offer implementation. A scheduling test ran all three busy roles twice in order, skipped idle queues and stopped after one pass when all were idle.

The first loopback implementation request stayed queued because the gateway lacked the pinned test adapter. With all five tools registered, a sub-agent read the original C source and prepared a patch. In the macOS guest the compiler first rejected a fixture missing the limit definition with exit code 1. With the header present, the configured range check passed on the disposable copy. The tested proposal digest matched the reviewed diff. The live file retained its original contents until approval and then matched the proposed change.

Other review tests refused the wrong owner, attempts and digest. A rejection survived a restart and blocked later approval. Changing the workspace invalidated approval even when the target file still matched. Terminal key tests bound decisions to the displayed proposal and parent session. None of these checks grants a verification verdict for the parent goal.

### Session storage

On macOS arm64 with Rust 1.89.0 and Python 3.15.3, the [offline benchmark](development.md#session-storage) produced these results with 1,000 events per synthetic session. The original session contributed nine events. The sample sizes do not establish an archive threshold.

| Sessions | Events | Archive bytes | Archive ms | Restore ms | Catalog ms | Recent open ms | Event page ms |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 50 | 49,009 | 8,572,928 | 82.54 | 55.93 | 13.27 | 4.06 | 1.29 |
| 500 | 499,009 | 83,468,288 | 702.21 | 602.71 | 133.91 | 4.12 | 1.15 |

Both runs refused to archive a running server and recovered the original file read from the restored state. Separate fixtures recovered committed WAL data and rejected pending work, changed or missing artifacts, broken references, linked files and an existing restore destination.

### Workspace history lookups

At `d116622`, reading one saved event took 1,029 SQLite full-scan steps in a tool-heavy session. An event-only search also reported partial results when the command ledger was unreadable. The scoped query tests now report zero full-scan steps. An unreadable command ledger still makes a command search or an unrestricted search partial.

On macOS arm64 with Rust 1.89.0, the [offline benchmark](development.md#session-storage) used release builds with 501 sessions and 500,009 events. These are medians of seven calls after restore.

| Lookup | Baseline ms | Scoped queries ms |
|---|---:|---:|
| Read a saved event | 30.11 | 0.79 |
| Search one session | 37.97 | 8.72 |
| Search commands with an empty ledger | 55.23 | 0.80 |
| Search all history | 257.19 | 262.56 |

With only two sessions, the scoped build took 0.66 ms to read a saved event and 8.33 ms to search the same 1,000 messages. Unrestricted search still examines history across the workspace.

In a separate experiment, two disposable databases used a partial index on `events(at_ms)` for messages, model outputs and verification events. Each batch inserted 500,000 rows with increasing timestamps in one transaction. With one message per nine model inputs, unrestricted search took 92–104 ms without the index and 7.3–7.4 ms with it. The index added 680,000 bytes and increased batch insertion time from 1.30–1.31 s to 1.40–1.41 s. With messages only, it added 6,807,552 bytes and increased insertion time from 1.24–1.29 s to 1.50–1.55 s. These batches do not measure interactive writes or histories with many empty model replies.

In a read-only trial with `gpt-6.2-sol` on ChatGPT and the OpenAI API, a second session contained a different release code for the same search term. The expected code was outside the search snippet. An initial comparison exposed different tools because the baseline lacked its companion executables. With matching executables, both builds sent the same initial request to each provider, returned identical search and read results and recovered the correct code in three model calls. This checks retrieval on one fixture. It does not establish a live speed improvement.

### Temporary history index

At `73aeae4` each insert into the in-memory full-text index committed separately. The offline release comparison on macOS arm64 used the same saved databases and seven searches for `sample` with the message filter. Each workspace supplied 512 records. One transaction per search reduced median time from 6.69 ms to 2.36 ms for one workspace, from 52.10 ms to 17.14 ms for eight and from 107.88 ms to 33.84 ms for sixteen.

A separate comparison used 69 searches over mixed-language messages, including ties in event time and a session owned by another user. Both builds returned the same 512 findings across the queries, with identical order, excerpts, references and partial results. The other owner's messages stayed private. The unreadable-ledger test checks that an unrestricted search still returns the available events in order and marks the result partial.

### Sparse verification history

On macOS arm64 with Rust 1.89.0 and SQLite 3.54.1, the query at `9fca127` scanned newer messages to find old verification events. With ten verification events among 100,000 synthetic events, a direct equality filter alone still used over 400,000 SQLite virtual machine steps. Two partial indexes reduced that to under 700 for both scopes. A broader index on kind and time slowed the unrestricted SQL lookup from about 0.3 ms to 93 ms on this fixture.

The offline release comparison used 500,000 synthetic events in one session plus ten seed events. With 50 verification events and the remaining synthetic events all messages, the medians of seven `workspace.history.search` requests were as follows.

| Search | Schema 46 | Schema 47 |
|---|---:|---:|
| Verification across the workspace | 78.91 ms | 1.05 ms |
| Verification in one session | 104.77 ms | 0.98 ms |
| Unrestricted across the workspace | 3.24 ms | 3.27 ms |

The indexes added 8,192 bytes to that database. The median time to insert the synthetic events in one transaction rose from 1,418 to 1,446 ms over three runs per build. With 20,000 verification events in 100,000 synthetic events, upgrading added 704,512 bytes. These batches do not measure interactive writes. In one upgrade with 500,010 events all 41 application tables matched. Integrity and foreign key checks passed. The previous server rejected schema 47 and reopened a restore of the pre-upgrade archive.

The two release builds produced identical results for 345 mixed-language searches, including equal timestamps, scoped searches, another owner and verification errors. In a separate read-only trial with `gpt-6.2-sol` on ChatGPT and the OpenAI API, each build used three model calls per account. Both builds found the same synthetic verification record behind 100,000 newer messages and read its release code. The timings above measure local search only.

### Session recovery and catalog indexes

The [offline benchmark](development.md#session-storage) compared release builds with the same scoped history queries on macOS arm64. The fixture used 501 sessions, 1,000 messages in each synthetic session, an inbox row for every tenth message and 50,000 internal events after the original reply. Each lookup is the median of seven calls after restore. Archive and restore ran once per build.

| Measurement | Schema 45 | Schema 46 |
|---|---:|---:|
| Recover prompt and reply | 53.12 ms | 0.87 ms |
| List sessions | 85.86 ms | 18.94 ms |
| Search all history | 252.63 ms | 7.60 ms |
| Archive size | 101,126,144 bytes | 138,493,952 bytes |
| Archive time | 834 ms | 1,935 ms |
| Restore time | 709 ms | 1,744 ms |

In a separate 110 × 35 standalone terminal test, the median time to display a saved reply after 50,000 internal events fell from 86.8 ms to 38.7 ms. The first screen appeared in 6.1 ms and 6.0 ms respectively. In two 100-prompt offline runs per build, median send-to-completion times ranged from 10.36 to 10.39 ms.

With 500,000 synthetic events comprising 80% model inputs, 18% tool responses without text and 2% messages, the indexes increased insertion time for one transaction from 1.27–1.32 s to 1.87–1.88 s. The workspace time index alone reduced search from about 83 ms to 10 ms compared with the other indexes alone. The fixture had no inbox entries for synthetic events.

Upgrading a separate 500,009-event database preserved all rows in 41 application tables. SQLite integrity and foreign key checks passed. The two recovery queries returned identical sequences in 5,412 comparisons across a session and two generations of forks. The cases included suppressed replies, run suspension and different delivery limits.

In a read-only trial with `gpt-6.2-sol` on ChatGPT and the OpenAI API, each build used three calls per account to find and read the correct release code. After appending 50,000 synthetic internal events and restarting, both builds recovered the original catalog, prompt, reply and search result. This checks recovery of a real model reply in a synthetic history.

### Fallback titles in the session catalog

On macOS arm64 with Rust 1.89.0 and bundled SQLite 3.54.1, a replay of the title query for 1,001 sessions counted 1,001 statement recompilations when the caller returned the statement to the cache after each session. Keeping the statement for the loop reduced that count to one. The prompt excerpts matched.

Each offline release build read the same catalog seven times. The fixture had one seed session and four delivered prompts per synthetic session. With 1,000 untitled synthetic sessions the median fell from 33.25 ms at `73aeae4` to 5.17 ms. With 5,000 it fell from 170.51 ms to 27.48 ms. With explicit titles for all sessions in the larger fixture, the medians were 13.43 ms and 13.73 ms. All catalog responses matched. In an isolated 110 × 35 terminal, the session picker displayed both distinct fallback titles.

### Workspace file search

The original literal search made 65,560 interruption checks to find one match after 65,536 short lines. The same file took 537 checks with batched polling. Literal scans check at least every 128 lines and at the next line boundary after approximately 8 KiB. Regex scans still check each line. A cancellation test stops each scan before it can record the next match. A separate test checks a resumed regex search across CRLF lines, including a blank line, Unicode text and context before the cursor.

On macOS arm64 with Rust 1.89.0, both release builds included the session indexes. Each time is the median of seven offline searches from the saved tool intent to the saved result, at millisecond resolution. Both builds returned identical final pages for each case.

| Search | Before (ms) | After (ms) |
|---|---:|---:|
| 8 files of 450,000 short lines each, no match | 310 | 41 |
| Same line count, one match at the end of each file | 313 | 40 |
| 8 files of 12,500 lines of 72 bytes each, no match | 17 | 16 |
| 3,000 small files in one directory, no match | 55 | 44 |
| 346 Rust source files, no match | 30 | 26 |
| Same sources, first 100 matches for `fn` | 1 | 1 |

The short lines contained `x` followed by LF. The late matches replaced the last line with `stringunlikely123` and CRLF. Each small file contained 20 lines of `hello`. The source fixture kept the directory structure under `sdk` and `terminal`. The no-match searches used `stringunlikely123`. With batched polling in both builds, two sets of 13 searches across 3,000 files gave medians of 47 and 50 ms before filename reuse and 46 and 43 ms after reuse.

Thirteen additional offline searches produced identical saved result bytes across builds. These covered Unicode, clipped lines, path order, oversized files and the 8 MiB scan limit. In an isolated 110 × 35 offline terminal, `:search Aurora` displayed the correct file, line number and code.

In read-only trials with `gpt-6.2-sol` on ChatGPT and the OpenAI API, each build used two model calls per account. Both builds sent identical initial requests per account, saved the same single match on line 450,001 and returned its release code. This checks retrieval on synthetic files. The timings above measure local search only.

### Workspace response size

At `73aeae4`, fitting 500 strings with Unicode and escaped quotes into 24 KiB required 122,010 item encodings. Counting the item bytes and separators before checking the full response again required 663 encodings. Both retained 81 items. The search test checks the cursor, the size of each page and whether one more match could fit.

On macOS arm64, the median time from saved tool intent to result over eleven offline `:list` calls fell from 17 ms to 3 ms for a directory with 499 filenames of 240 bytes and one short name. With 10-byte names it remained 1 ms. The saved results matched for all four name lengths. The offline terminal showed the limit notice for a truncated list.

A separate release-mode Rust test measured only response fitting. For 100 matches with 300-byte lines and ten lines of context on each side, the median of eleven runs fell from 12.58 ms to 0.33 ms. The nine list and search fixtures produced identical serialized results across builds.

### Command evidence and workspace limits

In two macOS host sessions a foreground `sleep 65` produced no output. Previously the model waited for completion. At 60 seconds the automatic command returned a running result and the approved command sent one quiet notice. Each process finished once without a retry. The first approved run exposed an `Invalid saved finding` error when reading the notice. The corrected event reader returned the notice and the later completion. A shorter fixture checked that releasing the caller did not extend the deadline.

A running host command had no timing information after 65 seconds of simulated silence. The result now reports `quiet`, elapsed time and the 600,000 ms limit. A saved output update cleared `quiet`. A late update could not overwrite the final failure. Repeated polls with changing elapsed time alone still triggered the repeated-work guard.

A confined host previously offered ordinary approval for `git fetch` and `git -c core.editor=true rebase --continue`. They could not write `FETCH_HEAD` and the index lock. The macOS loopback test now rejects both before review. Supported staging and commit operations still went through their own reviews.

A long session had 59 rejected search or listing calls. Five had invalid regular expressions. The other 54 included 19 requests for excess context and eight unsupported path patterns. A loopback provider previously received no correction for an unsupported match limit. It now receives the field to remove, a supported pattern example for brace patterns and a way to read more lines for excess context. The rejection codes stay the same. The new hints omit user text.

A loopback provider sent a history search with `limit`, a regex with an unclosed group and an edit with `replacement_text`. Previously, the next request contained only rejection codes and action IDs. The updated server kept those codes, identified each correction and left the workspace file unchanged. The host command state also explained nested sandbox limits and credential filtering. The isolated verification state received no host credential guidance. This checks what the provider received. A live model can still misinterpret a diagnostic.

The command parser accepted 1,600 UTF-8 bytes across the program and arguments. At 1,601 bytes it returned the generic `invalid_command_arguments` error. The revised parser kept the same boundary and reported the limit and how to shorten the command. A loopback provider received the new guidance and the specific rejection for a 1,930-byte Python command. The rejected command created no approval request or command record.

In an offline Trusted session on macOS, a shell check using `$(gofmt -l ...)` waited for approval. Direct `gofmt -l` with the same filename containing spaces succeeded under host confinement. This checks the two invocation forms. It does not measure how often a live model will choose each one.

A successful Cargo command ran zero tests. Clearing its output previously kept only the successful exit. After a real Cargo run in a temporary project, the loopback provider received `0 passed, 0 failed, 0 ignored` in the cleared result with its original event number. The regression also checks a saved lookup. A second case combines an empty suite with three passing tests and one ignored test. Partial output does not supply totals. These observations describe command output and do not change the verifier's decision.

In a temporary Git repository, a large untracked package store hid a new source file from the status result. The bounded retry showed the directory and the source file. Staging skipped the package store, then reported the 64 MiB file limit when the same oversized file moved into the source tree.

On macOS, a loopback provider invoked the confined host tools in a temporary workspace. Cargo used a local Git dependency, Go extracted a module from a local file proxy and pnpm reported its temporary store path. The extracted module was absent after the command. These checks used local inputs and did not test a public registry.

### Independent public page reads

In one macOS arm64 research session, three of six concurrent page reads failed with HTTP 429. A replay through the native reader used the same six public URLs and character limits with search disabled. All six returned readable text, including a page that moved to another public host. This observation covers one batch. The replay used no model account.

The loopback tests check that a search quota failure leaves direct reads available, a redirect to a private address fails, and repeated excerpts keep the source citation. The public search test initially received a challenge. The HTTP/2-capable client returned search hits and the requested documentation through a scripted model. Run `cargo test --locked -p rexy-server --test providers web_research:: -- --include-ignored` for that public check. Its result depends on the sites and does not establish search availability or model quality.

### Trusted shell commands

At `f0ff5d9`, a lookup followed by help and version queries returned `Ask` in Trusted. A read-only replay of 31 recorded requests through argument parsing, inspection and Cedar with the default reviewer and network enabled gave 23 confined decisions in Trusted and none in Standard. These 23 included four requests the operator had approved and 19 that the model had withdrawn. The remaining requests included wildcard staging, a computed output path and four explicit escalations. The replay did not execute any recorded command.

On macOS arm64, `TMPDIR=/private/tmp REXY_TEST_HOST_CONFINEMENT=1 mise exec -- cargo test --locked -p rexy-server --test stdio trusted_shell` exercised a fresh workspace. Standard saved a pending request. In Trusted the same command returned the Git version with the original arguments under confinement. A write to `.git/probe` failed and left no file. A deletion in an unselected branch still waited for approval.

### One command outside confinement

On macOS arm64, the original server rejected the new request before it could save an approval. With the candidate server, the same isolated Kingdom `TestSeatbeltNativeLaunch` executable failed under approved loopback access with `sandbox_apply: Operation not permitted` (probe exit 71). It passed after one explicit approval outside Seatbelt. The executable's SHA-256 was unchanged.

Run `REXY_TEST_HOST_CONFINEMENT=1 mise exec -- cargo test --locked -p rexy-server escalation` on a supported host. In a disposable workspace, ordinary approval left the fixture's Git metadata protected. The escalated invocation wrote once, omitted the fixture token and SSH agent socket, and returned its output to the session. A second request needed a new decision. Disabling network access across restart blocked approval. After restoring access, the running command accepted cancellation. A loopback reviewer received the full scope and reason, approved one invocation and denied the next. This tests review routing with scripted responses.

In an isolated 110 × 35 tmux terminal, F2 and Enter showed the directory, JSON arguments, outside-sandbox policy, credential warning and justification. The only decisions were approve, reject and withdraw. Pressing R recorded a rejection without execution.

## Session delegation

### Questions during delegated work

Before the fix, the first explorer result cleared the parent request identity. A wait for the other explorer failed, and the terminal suggested a retry during an automatic wait. In the store test `imported_child_can_resume_a_sibling_wait_only_for_the_original_request`, the sibling wait now succeeds. A different actor cannot wait on it and a mixed delivery has no owner source.

In an isolated 110 × 35 terminal, a scripted provider held one explorer open. The terminal showed **Waiting for sub-agent** with an answer action. Enter opened the question. The parent resumed without a retry. The child request paired the read with its result. A separate scripted explorer exhausted its call budget and the parent received `model_call_limit`.

At 64 × 16, the original question menu clipped two choices to the same prefix. Both suffixes now fit on wrapped lines. Pressing 2 in the focused question delivered the second answer once. With an existing draft, the same key inserted text. Esc and reopen preserved a custom reply for the same question. A different question started with an empty editor.

### Inline review

Before the change, `live_delegation_shows_scope_before_any_key` failed. The terminal showed **Use sub-agents?** and **Enter Review** above the composer. It hid the file scope and decisions. The same test now shows `static/app.js`, **Start once** and **Continue alone** before any input at 110 × 35, 64 × 16 and 36 × 16.

Run `cargo test --locked -p rexy-tui --bin rexy -- app::inline:: view::tests::live_delegation`. Enter without a choice, repeat events, pasted text and a replaced request sent no approval. When scope continued below the visible area, Enter advanced the review and cleared the choice. An existing draft kept its cursor. Optional commands did not take focus.

In an isolated offline terminal, bare Enter left an outside read and a command pending. Selecting **Allow once** and pressing Enter returned the fixture text and ran the command once. **Review diff** showed the new file without creating it. A applied it. In a separate scripted provider session, **Review patch** opened the frontend diff while `static/app.js` was absent. A created it and preserved the parent's `app.py`. The provider test `parent_builds_backend_while_child_prepares_frontend` also checked that the pending review cleared after approval. An explorer that exhausted its model calls left a stop reason below the parent reply.

### Automatic delegation and worker limits

Before the change, `ordinary_session_delegates_automatically_after_planning` observed `ask` on a fresh session. The same provider test now observes `auto`. The initial request includes planning guidance. After the plan, two child requests reach the local provider while the parent is active. The server reports both running without a pending access request.

Run `cargo test --locked -p rexy-server --bin rexy-server --test providers --test stdio -- delegation worker_pool_respects approval_cannot_start_a_second_request`. Off hides delegation tools for direct and planned work. An explicit override survives restart while an unconfigured session follows the updated user default. An attempt to change the policy during an active turn now asks the user to finish or pause. Malformed limits and project overrides fail at startup.

With a scripted loopback provider, two sessions each submitted three distinct assignments. Holding the child replies open showed five running and one queued. A user limit of two gave two running and four queued. All six completed in each case. The tests exercise scheduling and permissions. They do not measure live model decisions.

### Group approval

With an isolated 110 × 35 terminal and a scripted local provider, the session used Ask. The first request proposed two advisory assignments. F7 showed both questions, their benefits, the model and the quota warning. D produced two declined entries and zero child calls. For a new request, F7 and A started two child calls. The provider tests also retried the declined proposal. The server refused the retry without another review.

Advertising all sub-agent tools on the initial turn caused the 24,000-token verification recovery test to fail. After limiting tool availability to a direct instruction or a saved plan, `invalid_task_review_continues_unverified_and_reopens_the_diagnostic` passed with its original limits and verification rules.

Run `cargo test --locked -p rexy-server --test providers -- delegation::` for the scripted policy cases. Run `cargo test --locked -p rexy-server --test stdio -- durable_child_work_requires_opt_in_after_restart` for recovery. A newly authorized assignment ran while the earlier queued child stayed idle until explicit restart with `--sub-agents`. These checks do not measure how often a live model will propose useful assignments.

## Concurrent frontend and backend implementation

Run `cargo test --locked -p rexy-server --test providers -- parent_builds_backend_while_child_prepares_frontend`. With a scripted loopback provider, the parent assigned a frontend in an empty workspace and added `app.py` before the child listed the root. The previous server returned `implementation_read_failed`. The updated server identified the missing `static` directory, then returned the original empty root. Before automatic integration, the next parent request arrived with `static/app.js` still absent. The updated server blocked a duplicate parent edit during the assignment. It applied the child's patch with a 14,600-character test payload before the next parent request and preserved `app.py`. The saved history retained the original model output. The next child request kept the intent and result without repeating that output.

Run `cargo test --locked -p rexy-server --bin rexy-server -- edits::implementation:: implementation::snapshots::`. A changed target and a conflicting new file each blocked the complete patch. Replacing the directory or altering a retained input also failed. Repeated private checks saw the original dependency even after a parent edit and a write to the previous test copy. Suspension released the registry reference and the last reader released the temporary tree. These checks cover local storage and scripted requests. They do not measure live model behaviour.

Run `cargo test --locked -p rexy-server --test providers -- delegation::`. With explicit patch review, the parent could not duplicate a pending patch. The file stayed private until approval. With the default settings, a file created externally before delivery kept its contents. The list and inspector reported the conflict and no review prompt appeared.

Run `cargo test --locked -p harness-store --test implementation_proposals` to check the delivery boundary. An early terminal read previously left **Applying patch** in the transcript after the edit had finished. The history cursor now waits for the parent to finish processing the delivery.

In four isolated 110 × 35 terminal runs with Rexy 0.2.0 and Rust 1.89.0, a scripted provider ran two implementation assignments concurrently. Both finished in each run. The six files matched the submitted contents. Separate checks of the transcript and `/sub-agents` found **Patch applied** for both assignments. No launch or patch approval was needed. This replay used simulated provider responses and token counts.

With `review_patches = true`, the terminal initially kept a review prompt after the last approval. Run `cargo test --locked -p rexy-tui --bin rexy -- patch_decision_clears` to check that each decision removes only its own prompt. In the scripted terminal replay, both patches stayed private until review. Each approval added three files. The last approval cleared the review prompt and the list showed both decisions.

## Failed replacements, private checks and undo

At `d2c7fc6`, a successful patch followed by a failed replacement wrote the obsolete first draft. The transcript showed **Patch applied**. The server refused `/revert-edit` for the applied ID. The regression test `failed_replacement_never_publishes_the_previous_draft` reproduced the first failure. With the fix, the parent received `patch_failed` and no reviewable proposal. A subsequent successful replacement delivered only the corrected draft.

On macOS, run `REXY_TEST_TASK_SANDBOX="$PWD/target/debug/rexy-macos-sandbox" cargo test --locked -p rexy-server --test providers -- --include-ignored failed_private_check_withholds implementation_proposal_stays delegation:: --test-threads=1`. The range check failed to compile without the required definition. The parent received the check name and the live file stayed unchanged. With the definition present, the check passed and explicit review applied the tested digest.

In a 110 × 35 isolated terminal, a scripted provider failed the replacement for one worker and submitted three files from the other. The transcript identified the failure, the three applied paths and the edit ID. Alt+D opened the diff. The reverse request preserved all files until approval. Applying it removed only those three files. The Rust test `reversing_an_automatic_group_needs_review_and_rechecks_every_file` also changed a target before approval and confirmed that neither file was reversed.

A live trial used the same two-file todo request with `gpt-6.2-sol` through ChatGPT and the OpenAI Responses API. An isolated server counted requests before each send. ChatGPT used 13 model requests and the API used 15. Both applied two delegated patches and the parent read both results. The API run recovered from an unavailable read and a failed wait. Independent JavaScript and Python checks confirmed input order, duplicate titles and strict handling of missing and non-boolean flags. The live trials exercised successful delegation. The failure and recovery cases used local fixtures.

## Multiple sub-agent waits in one turn

The API trial above sent two `subagent.wait` calls in one response. The second returned `sub_agent_wait_unavailable` and the model retried it in another turn. Before the schema change, `cargo test --locked -p harness-store --test explorer_admission sibling_waits` reproduced `IdempotencyConflict` on the second goal. With schema 48, both calls and their replays kept the first deadline. The second result arrived before suspension. The worker imported it, released its lease again and resumed after restart when the first result arrived. Other tests in the same suite checked owner isolation, interruption by a new message and timeout without cancelling either child.

On macOS with Rust 1.89.0, `cargo test --locked -p rexy-server --test providers one_turn_waits_for_both` used a local provider that withheld the second report until the parent suspended again. The next parent request contained both reports. A separate scripted Responses API replay in a 110 × 35 terminal applied both three-file patches. The TUI showed **Waiting for sub-agent results** and then **2 wait requests**. At the limit of four assignments per message, all four waits shared one deadline and all four patches applied. In both replays the parent made three requests in total to assign the work, wait and respond. These checks used no live model calls.

The upgrade of a copy of the API trial database preserved the rows in all 41 application tables, including the original wait targets and deadlines. SQLite integrity and foreign key checks passed.

A live replay on schema 48 explicitly requested two waits in one response. ChatGPT used 14 model requests and the OpenAI Responses API used 13. Both recorded two successful waits with the same input sequence and deadline. The parent imported the first result and suspended again. The next model input contained both results. Both patches applied automatically. Neither run retried a wait. One ChatGPT worker recovered after trying to read the new frontend file before creating it. Each pair of helpers passed 13 JavaScript and 13 Python cases.

## Live delegation with ordinary prompts

On macOS, the working tree based on `d2c7fc6` used Rexy 0.2.0, schema 48 and `gpt-6.2-sol` in Work mode with Standard permissions and the default automatic delegation policy. Each case used a fresh workspace and a 110 × 35 standalone terminal. The test server counted outgoing model requests before transport selection. Each provider had one limit of 20 requests across both cases. Web access, host commands, automatic verification and improvement jobs were off. No command sandbox was available.

The small case started with `todos.py` filtering by `if item.get("done")`. The prompt was “Fix completed(items) in todos.py. It should include a title only when done is the boolean True. Keep the existing order and change only that file.” ChatGPT used four requests and the API used three. Neither session offered implementation delegation or created a child. Both changed only the requested file. Independent checks confirmed strict boolean filtering, missing fields, duplicate titles, input order and empty input.

The app case started in an empty directory with this prompt.

> Build a local todo app with a Python standard library backend in server.py and a responsive frontend in index.html using plain JavaScript and CSS. No packages or build step. Serve the page at / on 127.0.0.1:8000. Use an in-memory list of {id, title, done} items with GET and POST /api/todos and PATCH and DELETE /api/todos/{id}. I want to add, complete, reopen, filter and delete todos in the browser. Reject blank titles and show failures in the UI. Include Python unittest coverage of the API in test_server.py. Keep it to these three files and tell me how to run it.

Both providers saved separate tasks for the API, the frontend and tests. The saved model inputs included `subagent.implement` before the first edit. ChatGPT first saw it at sequence 9 and edited at input 11. The API first saw it at sequence 7 and edited at input 9. Neither requested delegation or started a child. This shows that the model had the option. One run per provider cannot establish how often it will use it.

Both wrote all three files. Both proposed replies with run instructions and disclosed the missing runtime checks. Rexy suppressed each reply because the model’s plan still had an open verification task. ChatGPT used 16 requests for the app and hit the shared cap before it could finish. Its next input was saved but never sent. The API used 14 requests for the app and ended with a `waiting` response about the missing sandbox. The TUI displayed **Question · Waiting for your answer** even though there was no `ask_user` call or choice to make. The small and app cases together used 20 ChatGPT requests and 17 API requests.

Outside Rexy, `python3 -B -m unittest -v test_server` passed 12 tests in the ChatGPT workspace and 10 in the API workspace. Each server also passed 12 independent loopback HTTP checks on a temporary port, including blank titles, completion, reopening and deletion. The inline scripts passed `node --check --input-type=module`. Browser interaction was not tested. These external checks do not change the recorded verification state in Rexy.

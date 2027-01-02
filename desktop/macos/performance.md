# Performance diagnostics in Rexy Desktop

LLMs keep getting desktop UX performance wrong. A feature can pass its tests and still make the app feel slow. We want measurements from the app that people actually use. A local OpenTelemetry collector lets us investigate a specific interaction without sending a conversation to a model or sharing it with the Rexy team.

Reading view is one example. Showing the first few paragraphs sooner can hide a sequence of expensive updates. A faster first layout can also come with worse scrolling or a jump to the wrong heading. Compare the first layout, the complete layout, input responsiveness and the final scroll position on the same workload.

## Enable tracing locally

Development builds start with an **empty destination** and **tracing off**. Rexy supplies no collector and sends no telemetry to T-Rex Labs. Both settings are required.

1. In **Settings → Advanced → OpenTelemetry**, enter the collector URL and choose **Apply**.
2. Turn on **Send performance traces**.

Advanced shows the HTTP status of the last export or a connection failure. A successful response does not guarantee storage.

The settings are local to the app. They apply across projects. Applying a different destination resets the saved switch. Turning tracing off discards queued spans and cancels in-flight requests. Data already received by a collector stays under its operator's control.

For a temporary local collector, run [Jaeger](https://www.jaegertracing.io/) with Docker. Both ports listen only on this Mac. The collector stores traces in memory.

~~~sh
docker run -d --name rexy-jaeger \
  -p 127.0.0.1:4318:4318 -p 127.0.0.1:16686:16686 \
  jaegertracing/jaeger:2.15.0
~~~

Open [Jaeger Search](http://127.0.0.1:16686/search?service=rexy-desktop) to inspect spans. Use `docker stop rexy-jaeger` to stop the collector and discard its traces. Use `docker start rexy-jaeger` to restart it.

For a single launch, quit the previous instance and run the development executable from the repository root.

~~~sh
REXY_DESKTOP_OTEL_ENDPOINT=http://127.0.0.1:4318 \
REXY_DESKTOP_OTEL_ENABLED=true \
  ./build/Rexy.app/Contents/MacOS/RexyDesktop
~~~

Each environment variable overrides its own macOS preference at launch. The preference keys are `desktop.otel.endpoint` (string) and `desktop.otel.enabled` (Boolean). An empty destination overrides a saved one. Only the value `true` enables the environment switch, ignoring case and surrounding whitespace. An empty, false or invalid switch turns it off. Remove the overrides and relaunch to use the saved preferences. Generic OTEL settings from other tools cannot enable Rexy.

Use a collector that accepts [OTLP/HTTP JSON traces](https://opentelemetry.io/docs/specs/otlp/#otlphttp). A base URL uses `/v1/traces`. A non-root path is used as supplied. Use HTTPS for a remote destination. Plain HTTP is limited to localhost, 127.0.0.1 and [::1]. Credentials, query strings, fragments and redirects are unsupported.

## Investigate a slowdown

Filter the collector by `service.name = rexy-desktop`. Keep the build configuration, document, window size, font size and display refresh rate the same across runs. Repeat both cold and warm opens. Record the version and revision separately.

| Span | What it measures |
| --- | --- |
| `desktop.startup` | App initialization to the first workspace appearance. Excludes process launch and later history replay. |
| `chat.history`, `chat.replay` | Local history loading or initial server replay, with a row count. |
| `reply.prepare` | A cache miss while preparing a reply, with block and heading counts. |
| `reading.open` | Time until every passage reports its actual content layout, including offscreen work. |
| `reading.geometry` | Time until all passages have a measured height. Check `rexy.cancelled` and `rexy.reused` first. The latter counts blocks with a previously measured layout at this width. Their views can load on approach. |
| `reading.first_layout` | Geometry for the passage containing the requested block. The count is for that passage alone. This callback does not guarantee that pixels reached the display. |
| `reading.expand`, `reading.restore_split` | Time from the workspace focus command until the reader reports a width change. |
| `reading.scroll`, `chat.scroll` | A scroll gesture on macOS 15 or later. Compare display-link callback count, time to the first callback and maximum gap in microseconds, and gaps over 33 ms. These are main-loop callbacks, not a frame-rate measurement. |
| `ui.main_thread_delay` | Foreground scheduling delay over 32 ms beyond a 50 ms probe interval. Shorter stalls can escape detection. |

On a repeat open, use `reading.geometry` to check when the scroll range is ready. Rexy can reuse measured heights for passages outside the viewport. In that case, `reading.open` can end with `rexy.cancelled=1` when you close the tab without visiting all passages. Exclude cancelled spans from full layout comparisons.

Run one pass without input until the whole page is ready. During scroll gestures on macOS 15 and later, Rexy pauses offscreen layout. The full span includes this wait. Measure scroll responsiveness separately.

Open a long reply, immediately jump to a later section, scroll down and back, expand the reader and restore split view. Compare the first and final layout spans in the same trace. Check concurrent delays and long callback gaps. Verify the heading and scroll position visually. Run again with tracing off to check observer overhead.

## Trace a workflow

Use an isolated project for measurements. Repeat without capturing screenshots or running other tests. Capturing a window can itself block the main thread.

| Workflow | Operations | What to check |
| --- | --- | --- |
| Navigation | `sidebar.scroll`, `project.open`, `project.remove`, `chat.search` | Compare opening a project with resuming a chat. Compare `search.open` and `search.close` with `chat.search_candidates` for local filtering. Message search excludes the typing delay. Check `search.preview` for a visible result’s local read and `search.scroll` for scrolling the results. Neither includes the phrase or excerpt. |
| Conversation | `chat.jump_latest`, `chat.restore_anchor`, `reply.diagram`, `reply.chart`, `reply.preview`, `reply.pdf_page` | Separate restoring a position from drawing a diagram, displaying a chart, resolving a file and rendering a PDF page. |
| Workspace | `workspace.open`, `workspace.close_tab`, `reading.close`, `terminal.start`, `terminal.exit`, `attachments.index`, `attachments.scroll` | Compare the explicit workspace with opening a tool directly. Terminal start ends at launch, before the prompt is ready. |
| Knowledge | `library.scroll`, `library.graph`, `library.page_save` | Compare scrolling, looking up adjacent pages and saving an edit. |

The interaction spans for search open and close, workspace open, tab and reader close, project removal, jump to latest, chart appearance and terminal exit end on the next main queue callback. They measure scheduling delay. They cannot establish frame rate or when pixels arrived on screen. Compare them with nearby `ui.main_thread_delay` spans. A PDF page timing includes background rendering. The `reply.load_media` span measures image decoding or checking whether a movie can play. Office previews use Quick Look and report file resolution only.

### Isolate work inside a transition

Use a fresh process for each cold visit. Separate cancelled operations and failures from latency samples. A missing count means that the operation did not report it. Child spans can overlap. Do not add them to the parent duration.

| Parent or entry point | Measurements | Interpretation |
| --- | --- | --- |
| `project.open`, `chat.switch` | `chat.prepare`, `chat.activate` | Server session and model preparation, then synchronous state installation. The same-project switch ends before asynchronous replay. Preparation and activation can also occur independently during recovery. |
| `chat.replay` | `chat.apply_events`, `chat.refresh_sessions`, `sidebar.update_history` | Event application is a child during replay and independent for later pages with events. Refresh times the server session list request. Sidebar updates time the local merge. Empty polls produce no event application spans. |
| Workspace | `workspace.select_tab`, `workspace.read_file`, `workspace.highlight` | Selection to next main queue callback, file read through symbol indexing, then syntax parsing. Row counts on the file spans are line counts. |
| `library.load` | `library.catalog_wait`, `library.origins`, `library.build_index` | Remaining wait for saved content, eligible history indexing, then publication of the catalog. A prepared catalog may be ready at entry. `library.discover_links` times the separate scan across conversations, including callers in Search and Context. |
| Context picker | `context.open`, `context.close`, `context.scan`, `context.filter`, `context.preview` | The presentation flag to SwiftUI appearance or dismissal, the project index scan, Library filtering after debounce, and preparation of the selected item. Check for delays after appearance and before the first result. |
| `attachments.import`, `context.add` | `attachments.read`, `attachments.commit` | File imports time individual reads. Commit checks the destination and shared prompt budget, then updates the draft. A file that needs manual selection can have a successful read without a commit. |
| `reply.prepare_selection` | `reply.encode_selection`, `attachments.commit`, `library.save_copy` | The first span includes background extraction. Add includes a commit. Save ends preparation when the copy is ready for review. A separate save span starts on confirmation and excludes deliberation. |

Scroll spans also count callback intervals over 16 ms. Both gap counters include the start and end of the gesture. A gap over 33 ms contributes to both counts. The display link runs on the main loop, so check the refresh rate before comparing displays.

`ui.responsiveness` summarizes the existing 50 ms foreground probe over complete windows of at least five seconds. Compare `rexy.samples`, `rexy.delays_over_16ms` and `rexy.max_delay_us`. These count late wakeups relative to the due time. A long block can delay a single wakeup by hundreds of milliseconds. Short stalls between samples can escape detection. Losing focus discards the partial window. The separate `ui.main_thread_delay` spans still locate individual delays over 32 ms.

The first record of a full batch can carry `rexy.dropped`. It counts local queue overflows for the batch, regardless of which operation carries the count. Network failures and shutdown losses remain unmeasured.

### Cold Search opens

Open a chat with a draft selected, then press Command-K. Repeat three times with Escape between visits. Run the same sequence after each fresh app launch. Keep the active chat, history, window size and build type fixed. A cold visit here means the first Search in a process with the chat already open. It does not imply a cold disk cache.

- `search.field_focus` ends when SwiftUI reports focus on the field. AppKit can assign the field editor later.
- `search.first_preview` ends on the first successful local sample delivered to a row. It includes the delay before loading. A draft or a message match can already show an excerpt without a preview read.
- Exclude spans marked `cancelled` when comparing successful visits. Leaving without a sample also cancels the preview span. Compare empty queries separately from searches that scan messages.

The table shows medians in milliseconds from local Jaeger traces for two native debug builds. Each build used five fresh processes, 27 offline conversations and a two-message chat. The test driver sent native key events and timed the first responder separately. It checked the field editor and draft selection on return. The preview measurement uses the end of the first `search.preview` read relative to `search.open` in both builds.

| Interval | Cold before | Cold after | Repeat before | Repeat after |
| --- | ---: | ---: | ---: | ---: |
| Search open to next main queue callback | 84.7 | 56.4 | 60.9 | 45.7 |
| Key event to AppKit field editor | 118.4 | 96.1 | 81.5 | 63.8 |
| Search open to first completed preview read | 247.9 | 107.3 | 223.7 | 97.4 |
| Close to next main queue callback | 43.5 | 29.1 | 62.3 | 47.4 |

Cold candidate passes fell from four to two. The first pass took less than a millisecond in this fixture. Moving the history scan alone would have missed the window layout and focus costs. Search now keeps the chat mounted, limits observation to affected views, measures one set of filter controls and waits 45 ms before reading visible samples. Message matching keeps its separate 180 ms delay. These timings do not measure display refresh or provider latency.

A separate launch added 1,000 synthetic conversations in ten projects to 28 local conversations. Search obtained the AppKit field editor in 97.7 ms. Candidate passes took 3.2 to 4.2 ms. This checks navigation with a large sidebar. The synthetic rows had no message history, so it does not measure a full-text scan of 1,028 transcripts.

### Trace a desktop message

Use the same two settings with a debug app and its matching debug server.
In Jaeger select `rexy-desktop` and operation `chat.message`. Start with the
root duration and counts. Then check which intervals overlap. Adding the
durations of parallel reads, a program and its own reads, or a worker and
its caller's wait will overstate the elapsed time.

| Span | What it measures |
| --- | --- |
| `chat.prepare_message`, `chat.register_trace`, `harness.admission` | Desktop preparation, observer registration and sending through server receipt. |
| `harness.route`, `harness.inbox` | Worker setup and routing, then message import. When available, `queue_ms` is the age of the last imported message at import start. |
| `harness.catalog`, `harness.context`, `harness.memory` | Tool selection, prompt preparation including compaction, and memory work. |
| `harness.classify`, `harness.summary`, `harness.model` | Classification, compaction and main loop provider attempts. Routing can include classification. |
| `harness.persist` | Recording a model request or response. |
| `harness.policy`, `harness.permission` | Dispatch checks and time waiting for an operator decision. A wait can overlap a tool span. |
| `harness.tool`, `harness.parallel_read`, `harness.program` | Adapter execution, individual batched reads and Code Mode programs. A batch can have one read. |
| `harness.retry_wait`, `harness.requeue`, `harness.retry_delay` | In-worker backoff, scheduling a later activation with `scheduled_ms`, and the observed interval from suspension to restart. |
| `harness.child`, `harness.child_wait` | A linked worker activation and the parent's wait for a worker. Its calls carry `delegated=1`. Independent scheduled work is outside this trace. |
| `chat.answer_delivery` | Recorded answer to desktop receipt. Server event times have millisecond resolution. The root ends at receipt or a terminal suspension. |
| `chat.answer_appear` | Foreground receipt to SwiftUI row appearance. This can extend past the root. A five-second timeout marks cancellation. It does not measure screen refresh. |

Jaeger prefixes the following numeric attributes with `rexy.`.

- Compare `model_calls` (including classification and summaries), `tools_requested`
  and `tool_calls`. Executions include the program and its `nested_calls`.
  `child_calls` counts linked worker activations. `tool_failures` can be positive
  on a successful message. `retries` counts attempts with `retry_index` above
  zero within an activation. Check `requeues` separately for deferred retries.
- Compare `argument_bytes` (JSON input), `result_bytes` (adapter result) and
  `saved_bytes` (payload passed to storage after limits). `dispatch_us` measures
  time from dispatch checks to execution, including scheduling. Compare reads
  within the same `batch_size`.
- On each model span check `context_tool_bytes` and `truncated_results`.
  These describe all projected tool results in that prompt, including history.
  `wire_bytes` measures the encoded Responses request body. A repeated result
  can appear in several prompts. Missing fields mean the measurement was unavailable.
- Compare `first_event_ms` with `first_delta_ms` for Responses streams. The
  first nonempty text or tool argument delta can precede visible prose.
  `tokens_per_second` uses output tokens and the whole attempt duration.
  Compare `input_tokens` against `context_window` per request. Cached input
  and reasoning output are subsets of the corresponding token counts.
- On live Responses attempts, `cache_read_reports=1` means the provider
  supplied a count, including an explicit zero. A missing count gives
  `cache_read_reports=0` and no `cached_tokens` attribute. The message
  totals sum reported counts. Check coverage before computing a hit rate.
- `input_items` counts the reconstructed request items. When there is a
  previous response on this connection with the same cache key, compare
  `matching_items` with `previous_items` (prior input plus native output).
  `same_configuration=1` means the other request fields match. These
  comparisons measure local continuity. Only provider usage establishes a
  reported hit. OTEL receives no item contents, digests or cache keys.

`provider_kind` values are 1 offline, 2 ChatGPT, 3 OpenAI Responses and 4
Anthropic. `model_family` uses 1 for Claude and 4, 5 or 6 for GPT major versions.
`tool_kind` values are 1 read, 2 list, 3 search, 4 Git, 5 edit, 6 command,
7 web search, 8 web fetch, 9 Library query, 10 Library write, 11 knowledge
lookup, 12 knowledge write, 13 stored tool result, 14 ask user, 15 program,
16 delegate, 17 manage worker, 18 external read and 19 external replace.
Zero means other in each category.

The private debug server retains up to 128 samples per observed conversation
and 32 conversations. Check `samples_dropped` for server overflow and `dropped`
for desktop export queue loss. These are best-effort diagnostics. Do not use
them for billing. The desktop assigns each sample to the latest contributing
input when steering combines messages. Only the desktop exporter contacts
the collector. Dynamic names, arguments, outputs, prompt IDs and session keys
stay local. Turning tracing off discards pending exports and releases observations.

For a counterexample, ask for a missing file and then a valid one if the
first read fails. Counting only failed messages misses the recovery cost.
In the native ChatGPT and OpenAI API runs, each successful reply used three
model calls and two reads with one failure. Projected tool bytes increased
from 0 to 37 to 206. In a separate parallel test, two 169-byte reads added
338 bytes to the next prompt on both providers.

A native offline CSS proposal initially took 632 ms until the trace closed.
Delivery alone took 430 ms. Waking the event reader on admission and checking
early for fast replies reduced observed delivery to 23 ms on the repeat run.
The repeat trace covered three model attempts, a read and a proposal tool.
The new root excludes the time to collect diagnostic samples after receipt.
A missing-file check marked the read as failed and the final reply as successful.

For a live check, ask each provider to read a unique value from a temporary
file. Verify the answer and check that admission, two model calls, the read
and answer delivery share one message trace. The idle poll interval left a
completed OpenAI reply waiting 548 ms. Checking every 125 ms during active
generation reduced observed delivery to 168 ms. ChatGPT delivery went from
68 to 47 ms. These are single samples per provider and build. Local IPC and
main-thread work can add to the interval. Paused and idle chats keep the
500 ms interval.

### Repeated project questions

Use a new read-only desktop conversation for each run. In `limits.py` set
`DEFAULT_LIMIT = 12` and `MAX_LIMIT = 80`. In `pages.py`, import the default
and return `total // limit` from `page_count(total, limit=DEFAULT_LIMIT)`.
Ask Rexy to inspect both files and explain the error for 25 items. Then ask
for the actual and expected counts for 49 items and finally the current
limits. The answers should be 2 instead of 3, 4 instead of 5, and 12 and 80.

These are sums of three `chat.message` spans per run in local Jaeger.
Each provider used `gpt-6.3-astra` in the native debug app. Tool counts include
nested Code Mode calls. Input includes cached tokens. This is one comparison
per provider. Network latency and model choices can vary.

| Provider | Build | Model calls | Tool calls | Input tokens | Elapsed |
| --- | --- | ---: | ---: | ---: | ---: |
| ChatGPT | 7d3c4e6 | 5 | 6 | 24,482 | 15.30 s |
| ChatGPT | Verified reads | 4 | 2 | 17,426 | 10.14 s |
| OpenAI API | 7d3c4e6 | 6 | 7 | 29,671 | 11.98 s |
| OpenAI API | Verified reads | 4 | 3 | 16,850 | 6.11 s |

Both providers repeated the two-file lookup on the second question at
baseline. With revision checks, each follow-up took one model call and no
tools. The server checks up to 64 recent reads across at most 12 files
within a 100 ms budget. Only matching read IDs qualify for reuse. A Code
Mode answer requires a match for every underlying file read.

Also request an explicit reread, then change the limits to 17 and 93 while
preserving file size and modification time. Both providers honored the
explicit request and read the changed file again. An initial implementation
expanded old duplicate reads after the edit. Keeping one full copy of each
distinct result reduced `context_tool_bytes` from 1,007 to 850 for ChatGPT
and 899 to 742 for the API on reopening. Both returned 17 and 93 without
another tool call. This compaction affects the model input only.

### Long conversations with large file reads

The desktop project harness shortens older, complete `workspace.read` text
results of at least 2 KiB in the model input. It keeps the latest two
completed replies and ongoing work intact. It normally advances the cutoff
in groups of three replies, with the cache adjustment described below. It skips
this step during roadmap continuation. Failed, partial and paginated results
do not qualify. The normal context window and checkpoint limits still apply.

To reproduce the native comparison, use a fresh read-only project chat with
`gpt-6.3-astra` for each provider and build. Use six CSV files, each with a
header and 103 data rows. Put verified totals of 17, 24, 31, 38, 45 and 52
in the last rows. Request two full files per turn with direct reads and ask
for only the totals. Without tools, ask five separate questions about the
sum, lowest batch number, range, sorted totals and median. Compare the
`harness.model` spans on turns 6–8 with the earlier requests.

On baseline `2e12f50`, even the median question carried all six files.
The first five inputs matched on both builds. Turn six reduced projected tool
history from 26,985 to 990 bytes. Turn eight used 4,828 input tokens instead
of 16,758. Each eight-turn run used 11 model calls and six reads. Both
providers returned the same correct answers.

| Provider | Total input tokens, before → after | Uncached input tokens, before → after | Elapsed, turns 6–8 |
| --- | ---: | ---: | ---: |
| ChatGPT | 145,569 → 109,779 | 143,649 → 107,859 | 10.21 → 7.91 s |
| OpenAI API | 145,569 → 109,779 | 17,499 → 18,171 | 5.21 → 4.29 s |

These are single runs. The API reused 3,997 of 4,759 input tokens on the
first shortened request and 4,703 of 4,789 on the next. Count cache misses
separately when comparing costs.

For a recovery check, change one unseen reference in the first file without
changing its size or timestamp. Ask for the original reference by filename.
Both providers recovered it without tools. Asking for the current value
caused one fresh read on each. On the next unrelated question, tool history
fell back to 1,209 bytes, including the new 219-byte read. Naming a file
or citing a result such as `#7` keeps matching observations in the input if
they are still available in the conversation projection. This does not verify
the current file revision.

### Web results, Code Mode and repeated tool definitions

The desktop harness applies the same 2 KiB threshold and batching
schedule to older web and Code Mode results in project and standalone
chats. Search keeps all hit titles and URLs. Fetch keeps the title, URL,
opening excerpt and source truncation flag. Code Mode keeps the result
shape and child read IDs. Failed calls, clipped event records, unrecognized
web formats and program envelopes with extra fields such as pending pages
stay intact. Cite a result by sequence or name a fetched URL to include
the original observation while it remains in the projected history.

For a native check, start a read-only project chat on each provider with
web access enabled. Fetch RFC 8259 with an 8,000-character limit, return
the lines of a 104-line CSV with Code Mode, search for the RFC with eight
hits and return a 120-string array from Lua. Ask five follow-up questions
without tools, ending with recall of entries 2 and 119 from the earlier
reply. Compare the first and last `harness.model` spans in Jaeger.

On baseline `d03cbca`, the first request used 4,411 input tokens. Both
providers used 3,841 after the change with the same six offered tools. First-request
`wire_bytes` fell by 2,791 on both paths. The shorter tool descriptions
account for 2,199 bytes and the Code Mode instructions for 592 bytes.
Each request still includes the tool schemas.

To isolate the effect on **identical saved results**, reopen each baseline
chat in the new build and repeat the final question. The second measurement
includes one more exchange. Each recall used one model call and no tools.

| Provider | Tool history bytes, turn 9 → 10 | Input tokens, turn 9 → 10 |
| --- | ---: | ---: |
| ChatGPT | 14,931 → 1,973 | 9,372 → 5,137 |
| OpenAI API | 14,928 → 1,970 | 9,407 → 5,172 |

Both returned the correct entries. Naming the original RFC URL restored
7,635 bytes on each path. Both identified RFC 7159 without another fetch.

With the old CSV instructions ChatGPT aggregated the lines and the API
provider declined the explicit Lua body. The baseline API run
needed a rephrased request in place of one follow-up. Both new runs returned
the requested 4,055-byte result and correctly reported 104 lines and 24
units in the final row. On turns 5, 6 and 9 the new runs carried 18,951,
5,323 and 2,101 tool bytes, respectively. Both ended at 5,011 input tokens.

Each nine-turn run used 13 model calls. Total input fell from 103,942
(ChatGPT) and 102,140 (API) to 93,774 on each. API uncached input **rose**
from 10,184 to 14,348 tokens. The API reused only 3,785 tokens on turns
6 and 9 when the prefix changed. These single runs include different CSV
outputs and cache states. They do not establish lower cost or latency.

### Prompt cache reuse after a sequence of large results

On `a276e2b`, four consecutive large results followed by short questions
changed the start of the API prompt twice. Turn 6 shortened the first three
results. Turn 9 shortened the fourth. Only 3,785 input tokens came from
the cache on each of those two turns.

The desktop harness now checks the reported cache use for the reply at
the batch boundary. If the preceding exchange had a large result and this
one did not, the next reply will make that result eligible. The harness
waits one more completed reply to shorten the group only when the provider
served more than half the input from cache and the group would defer at
most 24 KiB of large results. With low or missing cache use, it keeps the
first cutoff. It then shortens the last large result as soon as two
completed exchanges without large results follow it. Replaying a chat
uses the usage recorded at each decision, so later misses cannot undo it.

Repeat the nine-turn web and Code Mode check above in a fresh read-only
project chat with `gpt-6.3-astra`. Sum `input_tokens` and `cached_tokens`
over the 13 `harness.model` spans per run. Subtract the second sum from
the first for uncached input. Divide the second by the first for reuse.
Do not also add the parent message totals.

| Live provider | Total input, before → after | Uncached input, before → after | Cache reuse |
| --- | ---: | ---: | ---: |
| ChatGPT | 93,774 → 91,699 | 93,774 → 91,699 | 0% → 0% |
| OpenAI API | 93,774 → 95,954 | 14,348 → 12,187 | 84.7% → 87.3% |

Both new API runs gave the same counts. Uncached input on turns 6–9
fell from 3,584 to 1,423 tokens. Rexy sent the API 2,180 more input tokens
overall because turn 6 kept the cached history. ChatGPT reported zero
cache reads and writes. It shortened the fourth result on turn 7, two
turns earlier. Both providers retained the RFC number, year, line count
and exact Lua entries. Each follow-up used one model call and no tools.

These are input measurements. API turn 7 took 7.59 s in the first run,
including 7.44 s in the model span, and 1.28 s in the repeat. The runs
do not establish a latency or billing improvement.

### ChatGPT zero cache reports

In a fresh read-only desktop project chat with `gpt-6.3-astra`, request
one direct `web.fetch` of `https://www.rfc-editor.org/rfc/rfc8259.txt`
with `max_characters=8000`. Ask for the RFC number and year. In four
separate follow-ups without tools, request the number, year, sum, then
both numbers. Sum the six Jaeger `harness.model` spans for these five
turns. The initial fetch uses two model calls.

With the request order from `265629a`, none of the five subsequent ChatGPT
requests preserved the full preceding input and output. A synthetic host
note moved on every request. Putting static desktop capabilities first
preserved all five prefixes with unchanged settings. Both runs still gave
six explicit zero read counts and zero writes. Separate probes returned
HTTP 400 for both `prompt_cache_breakpoint` and `prompt_cache_options`
on this signed-in model. A WebSocket trial failed to complete. The shipped
plan path keeps HTTP without either control. These observations do not
establish how the service caches internally.

When two completed replies after a large result have no large results,
both report zero cache writes and neither shows a hit, Rexy can shorten
that result before the first full batch. Missing write counts retain the
normal schedule. Current checks and continuation state stay at the end.

| Live desktop run | Input tokens | Cached tokens | Uncached tokens |
| --- | ---: | ---: | ---: |
| ChatGPT, original or reordered alone | 35,356 | 0 | 35,356 |
| ChatGPT, reordered and shortened | 30,972 | 0 | 30,972 |
| OpenAI API, before and after the cutoff change | 35,356 | 28,708 | 6,648 |

On turns 4 and 5, ChatGPT tool history fell from 8,297 to 662 bytes per
call. The expected prefix change on turn 4 was followed by a full match
on turn 5. On a separate sixth turn, citing the URL restored all 8,297
bytes. Both providers identified RFC 7159 without another fetch. These
runs measure input reduction and reported reuse, not billing or latency.

### Search artefacts

Time scope button presses with `search.switch_artefacts` and
`search.switch_conversations`. Both end at the next main queue callback.
`library.open_artefact` starts on result selection and ends at the next main
queue callback after the document view appears. Exclude cancelled opens.
This measures presentation of the document view. Large images or diagrams
can finish rendering later. The initial store read starts during the transition,
so `library.load` alone excludes part of that work.

For Back, compare `search.open`, `search.field_focus` and
`search.artefacts.restore`. Restoration ends at the main queue callback after
the previous item matches and the list requests a scroll to it. Exclude
cancelled restores. A fallback row does not count as a restored selection.

Compare `search.artefacts.saved` and `search.artefacts.linked` separately.
The saved span starts when the read is requested, which can overlap the
scope transition. It includes the wait for the origin index and the main
actor. The linked span includes all eligible chat reads. `search.artefacts.filter` covers
one in-memory query, including the return to the main actor. Check cancellation
when changing scopes. Conversation-only open must emit none of these spans.

On the same 27-chat fixture, compare five fresh native launches per build
and three repeat visits per launch. The baseline was `b23b8cc`. Timings
below are medians in milliseconds with local tracing enabled. The keyboard
probe checked the AppKit field editor. The first callback does not measure paint.

| Conversation Search | Cold before | Cold after | Repeat before | Repeat after |
| --- | ---: | ---: | ---: | ---: |
| First main queue callback | 55.8 | 54.8 | 51.3 | 38.4 |
| Keyboard focus | 94.5 | 94.0 | 65.3 | 65.0 |
| First preview | 106.7 | 105.8 | 101.5 | 89.5 |
| Close | 37.7 | 34.3 | 46.0 | 46.6 |

All 40 visits restored the draft selection. No artefact scan ran during
conversation search. A separate single-chat run measured 7.0 ms for saved
items and 7.4 ms for linked discovery.

With 31 to 34 chats, four runs loaded 18 saved items in 23–26 ms. Each
visit scanned links once in 183–219 ms. Four query changes per visit reused
the results. All 28 completed filters took less than 6 ms. These measurements
do not establish a bound for larger histories. Three runs recorded a 43–53 ms
main-thread delay at the scope switch before discovery began. Two recorded
46–49 ms at the transition into Library. Check these transitions separately
from the background read times.

### Scope and document transitions

Repeat with an isolated 37-chat offline fixture in a 1400 × 840 window.
Open Search with Command-K. Switch to Artefacts and back three times with
the query empty, then select Artefacts again. Search for text in a shared
file, press Return, go Back, clear the query, filter to Saved and open the
first item. Leave time for discovery to finish between switches. Use five
fresh launches per build. Compare the same action and completion points.
The baseline used temporary timing probes at the matching view boundaries.

| Median duration in ms | Before (1107b49) | After |
| --- | ---: | ---: |
| Cold Search callback | 70.1 | 69.6 |
| First preview | 119.3 | 118.5 |
| Switch to Artefacts | 35.9 | 27.2 |
| Switch to Conversations | 49.1 | 33.0 |
| Open linked document | 109.3 | 85.5 |
| Back to Search callback | 96.3 | 75.4 |
| Open saved item | 108.8 | 79.2 |

The local debug runs recorded 26 and 19 main-thread delays respectively
from the first switch through the final document visit. The longest observed
delay fell from 94.6 to 77.0 ms. Delays remain possible. No conversation
preview or message search started behind the artefact list. These results
do not establish a frame rate or a limit for other machines and datasets.

### Returning from a Library item

A direct Back now skips the intermediate Library catalogue and leaves focus
with Search. Opening a linked item still checks the original conversation.
Back always reads saved items again. `rexy.reused = 1` on
`search.artefacts.saved` means Search could reuse the completed linked scan.
It must match the connection, Library revision, project histories and recent
folders. An interrupted or incomplete scan starts over. Reuse is limited to
1,024 linked items and 8 MiB of linked text. A switch to Conversations keeps
the completed scan for this visit. A new user or assistant message invalidates
it even if the chat was already unread. Leaving Search clears the scan.

To reproduce the invalidation check, select the second result with Control-N.
Press Return, go Back, then press Return again. Verify the same document ID.
Change the Library revision before the next Back and confirm a fresh
`search.artefacts.linked` span. Add a saved note during a visit and confirm
it is searchable on return. Exit Search, reopen it and verify a new scan.

On this Mac, alternate five fresh debug launches of d2c66fc and the
candidate. Use the same 37-chat fixture and 1400 × 840 window as above.
The baseline includes the restoration probe at the same boundaries.
Repeat any interrupted run that loses the active window. Compare medians
within this run because absolute times varied between batches.

| Duration in ms | d2c66fc | Candidate |
| --- | ---: | ---: |
| Back to Search callback | 75.8 | 42.7 |
| Back to field focus | 85.0 | 54.5 |
| Back to selected result | 115.7 | 91.7 |
| Open linked item | 92.8 | 82.7 |
| Open saved item | 81.5 | 73.9 |
| Switch to Artefacts | 31.5 | 29.5 |
| Switch to Conversations | 33.8 | 25.2 |
| Cold Search callback | 87.9 | 71.8 |
| Cold field focus | 92.5 | 94.9 |
| First preview | 140.4 | 122.9 |

There were 14 main-thread delay samples above 32 ms on each build from the
first scope switch through the final document visit. The maximum fell from
79.0 to 47.1 ms. The foreground probe samples at 50 ms intervals and can
miss shorter interruptions. The candidate skipped the repeat linked scan on
all five returns. No preview reads or message searches started behind the
artefact list.

### Cold focus and main-thread delays

Repeat the 37-chat route above with a 1400 × 840 window. Start with the
composer focused. Send Command-K through AppKit. For a separate focus
check, poll the window's first responder every 2 ms until the editor or
its delegate changes. The composer and Search can share the same native
text view. Checking only its class can report success before Search owns
the keyboard. The native measurement includes key dispatch and time spent
waiting for the next poll on the main thread.

On this Mac, alternate five fresh debug launches of each build with a
separate copy of the same offline history. Collect OTEL traces with local
Jaeger. Report medians in milliseconds. Use a separate run to type at the
first observed handoff so typing does not cancel the first preview.

| Operation | 87cf74a | Focus before results |
| --- | ---: | ---: |
| Cold Search callback | 69.7 | 43.4 |
| Cold field focus | 91.7 | 61.4 |
| Native editor handoff | 101.8 | 74.0 |
| First preview | 118.9 | 99.1 |
| Switch to Artefacts | 29.9 | 30.2 |
| Switch to Conversations | 34.7 | 35.6 |
| Open linked item | 87.9 | 71.0 |
| Back to Search callback | 42.4 | 19.5 |
| Back to field focus | 55.0 | 28.0 |
| Back to selected result | 87.0 | 53.5 |
| Open saved item | 85.8 | 72.1 |

Count foreground delay samples that overlap the route from the first
Search open through the final document visit. There were 17 samples over
32 ms before and 9 after. The maximum fell from 87.2 to 56.2 ms. The
remaining samples coincided with cold opening (2), switching scope (4)
and opening documents (3). The two scope medians increased by less than
1 ms. The 50 ms probe cannot establish a frame rate or exclude shorter
stalls. All five returns restored the selected item, checked saved items
again and reused the completed link scan.

### Repeated scope switches

Use the native debug app with the 37-chat fixture at 1400 × 840. Alternate
five fresh launches per build. Open Search with Command-K. Visit Artefacts
four times, switching back to Conversations between visits. Search for a
linked document, open it, go Back and open a saved item. Keep the fixture
and trace settings identical. The baseline repeated the full linked scan
on every switch, even when nothing had changed.

These local medians use OTEL spans collected in Jaeger. Measure from
the start of the switch span to the end of the first and last successful
filter before the next input. The first filter can show saved matches
while linked discovery continues. The callback and filter boundaries
measure different work. Neither measures screen paint.

| Duration in ms | 3b01a34 | With reuse |
| --- | ---: | ---: |
| First visit to first filter | 60.9 | 35.8 |
| First visit to last filter | 285.5 | 264.3 |
| Repeat visit to first filter | 50.2 | 35.1 |
| Repeat visit to last filter | 268.5 | 35.1 |
| Artefacts callback, 20 switches | 30.1 | 31.4 |
| Conversations callback, 15 switches | 31.8 | 22.2 |
| Cold field editor handoff, AppKit probe | 76.7 | 70.6 |
| Open linked item | 86.2 | 86.5 |
| Back to selected result | 89.4 | 67.9 |
| Open saved item | 76.0 | 80.2 |

The number of linked scans fell from 20 to 5. Both builds checked saved
items 25 times, restored all five selections and read seven conversation
previews per launch. No preview reads started behind Artefacts. Removing
the inactive list in a separate experiment made the return to Conversations
slower even with cached previews, so the recent list stays mounted.

Both builds recorded 14 foreground delays over 32 ms from Search open
through the final document visit. The median fell from 41.4 to 36.6 ms
and the maximum from 63.0 to 59.1 ms. Three baseline and five candidate
delay samples started within 50 ms before to 240 ms after a scope click.
The Artefacts callback and saved document medians also increased slightly.
This run shows faster repeat results, with main-thread stalls still present.

In a separate native check, the saved count rose from 18 to 19 and Return
opened the new note. After a revision change, switching away interrupted
discovery at eight items. The next visit started over and found all nine.
Closing Search and reopening it also produced a fresh nine-item scan.

### Desktop measurement with the expanded probes

Compared signed debug builds of `fd74a6c` and the expanded probes on the
same Mac with a local Jaeger collector. A temporary native driver used
a fresh profile and a 1400 × 840 window for each launch. Both builds
had tracing on. Times below are medians in milliseconds for completed
operations. These small samples identify leads for investigation.
They cannot establish a frame rate or rule out instrumentation overhead.

| Operation | Baseline | Expanded | Samples per build |
| --- | ---: | ---: | ---: |
| Search first focus | 52.8 | 53.3 | 3 |
| Switch to artefacts | 24.7 | 23.3 | 12 |
| Switch to conversations | 38.2 | 34.5 | 9 |
| Open saved item | 76.4 | 76.4 | 3 |
| Return to Search | 71.3 | 73.3 | 3 |
| Reading first layout, cold | 49.0 | 41.7 | 7 |
| Reading full geometry, cold | 291.2 | 303.5 | 7 |
| Reading full geometry, second visit | 78.2 | 70.2 | 7 |
| Reading close, first visit | 58.9 | 57.8 | 7 |

- The workspace runs used 37 chats and 18 notes. Switching chats took
  33.6 ms, importing two files took 22.7 ms and switching workspace tabs
  took 75.1 ms. The background search for linked items took 213.4 ms.
  This elapsed time can overlap UI work.
- Opening and closing Context coincided with six main queue delays of
  262–296 ms. Similar delays occurred on the baseline. Each visit had
  a cancelled scan and a completed scan (median 0.6 ms). A separate
  run with export disabled produced zero spans. A native stack sample
  showed AppKit opening and closing the sheet during those transitions.
  Check the animation and focus changes before optimizing the scan.
- Reading used a local replay of a 123-block reply with 16 headings.
  Cold geometry was slower with the new probes. Repeat with the same
  workload before attributing the difference to the exporter. In a separate
  interactive run the two Reading scrolls had peak callback gaps of 16.7
  and 16.6 ms. The two chat scrolls reached 91.9 and 41.7 ms.
- The separate native scroll benchmark passed at 16 turns. At 48 turns
  with sections, both builds failed the position and height checks.
  The maximum position error was 37,698 points on both. With the new
  code, 107 of 360 steps exceeded 16.67 ms and the three pass p95s were
  28.0, 27.0 and 29.2 ms. Reopening took 2.11 s. Reproduce with
  `REXY_SCROLL_BENCHMARK=1 REXY_SCROLL_LONG=1 REXY_SCROLL_SECTIONS=1 swift test --filter TranscriptScrollTests`
  from this directory after setting `REXY_TEST_SERVER` and
  `REXY_TEST_HIGHLIGHT` to the absolute paths of the debug app's server
  and highlight helpers. Keep the original one-point tolerance.
- Two synthetic live requests each produced one trace with admission,
  two model calls, a parallel read and answer delivery. ChatGPT took
  4.62 s and OpenAI API took 5.09 s. One turn per provider checks the
  trace structure only. Native inspection timed out after the API reply.
  The API run includes idle probe samples while waiting for inspection.
- A separate native test host invoked the selection and save callbacks
  with a generated image. Offline, the attachment failed after encoding
  succeeded and the Library save succeeded independently. With an
  image-capable profile, the draft contained one attachment and the
  store contained one item. This exercised the action handlers without
  clicking through the PDF viewer.
- Jaeger received all 25 new operation names. The disabled control sent
  no spans. No recorded batch indicated queue overflow. The desktop
  owns the new measurements and reuses the foreground timer. No Rust
  resource lifetimes or verification thresholds changed.

## Long conversation rendering and replay

Story 75. On macOS 27.2, the 48-turn fixture with sections had 96 rows
and 116,856 bytes of text. At `81a0fb9` the first 43 rows fell outside
the combined byte budget. The lazy stack changed its height estimate
during the first scroll. Reopening also prepared outgoing replies again
after the cache was cleared.

Keep at most 96 recent rows with separate 64 KiB limits for requests and
other rows. Older history remains lazy. The conversation view reserves
space for actions and delays native selection and menus until a row
stays within 200 points of the viewport for 65 ms. The latest two rows
and VoiceOver bypass that delay. The model still processes each replay
page in order. It publishes the accumulated transcript when loading
ends or the connection fails. Live replies still update as they arrive.

Run the sectioned benchmark above and repeat without
`REXY_SCROLL_SECTIONS` for tables and diagrams. These are native debug
runs against the offline server. Times are milliseconds. The 468 by
800 point conversation window measures three passes of 120 steps each.

| 48 turns with sections | 81a0fb9 | Updated |
| --- | ---: | ---: |
| First display | 1,287 | 392 |
| Step p95 by pass | 28.28 / 26.79 / 26.75 | 8.43 / 7.84 / 7.87 |
| Steps over 16.67 ms | 108 | 1 |
| Maximum position error in points | 37,701 | 0 |
| Reopen to latest reply | 1,972 | 405 |
| Resume with fresh server | 2,034 | 461 |

The original one-point position and height checks failed before and
passed afterwards. The draft median stayed near 4 ms but its slowest
update rose from 7.4 to 22.1 ms.

The 48-turn table and diagram run held position in all three passes.
One step exceeded 16.67 ms. Reopen took 849 ms and resume took
1,101 ms. The slowest draft update took 34.7 ms.

A separate signed debug app used the full 1160 by 840 point window.
A temporary driver switched from an empty chat twice and timed selection
until all messages were present and the bottom was visible. Each visit
included a 120-step round trip with an 8 ms wait between steps. Local
Jaeger captured the replay and display callbacks plus driver timing.
These are programmatic scrolls. A step measures application work and a
callback gap measures display scheduling. Neither measures delivered FPS.

| Full app with 48 turns | 81a0fb9 | Updated |
| --- | ---: | ---: |
| Time to latest on first and second visit | 607 / 537 | 483 / 470 |
| Replay | 92 / 81 | 55 / 62 |
| Step p95 | 36.5 / 37.1 | 17.3 / 16.8 |
| Display callback gaps over 33 ms | 81 | 2 |
| Maximum position error in points | 26,354.5 | 0 |
| Longest main thread delay | 398 | 342 |

At 64 turns the first version still jumped 4,279 points during a
reverse scroll. A pending follow request could run while lazy history
was still changing height. Cancel that request when the upward movement
exceeds the height change and the eight-point bottom tolerance. In four
more signed app passes the maximum error was 0.5 points. Step p95
remained 23.6–24.5 ms, and the total height estimate still changed
as older rows came into view. This is a separate diagnostic beyond the
96-row window. The 48-turn fixture requires stable total height as well
as stable position.

The desktop owns the view and replay work. No Rust resource lifetimes,
telemetry settings or acceptance thresholds changed.

## Scrolling and typing across 64 turns

The earlier 96-row limit split the 128-row workload between individually
estimated rows and a large, eagerly rendered tail. Alternating short
prompts and taller responses made the estimate unstable. In a narrow
window a first attempt to group rows still added one extra 20-point
gap on reverse scrolling. Each pair now owns its spacing. The pair
anchor also lets Search and Reading view reach a message before SwiftUI
has created the nested target.

Keep the latest eight or nine ordinary rows mounted. Within the existing
row and byte budgets, retain the first pair with a tool or possible
interactive content and the rows after it. This conservative check can
also retain prose that contains markup characters. Loading every table
and diagram lazily caused up to 2,978 points of drift in a 48-turn
trial. Offscreen tables now reserve the toolbar space while deferring
its controls. Filtering and VoiceOver keep their controls.

The transcript has its own AppKit hosting view. The containing layout
supplies the size. Editing the composer no longer requires a layout
pass through every message. The sidebar observes the empty state of
named chats and still reads the actual draft for an unnamed chat's
title.

Use the same debug helpers and environment as the 48-turn run above.
Set `REXY_SCROLL_TURNS=64` with `REXY_SCROLL_SECTIONS=1` for the
longer case. The tests keep the original one-point tolerance and
also jump to a middle reply after restoring the latest reply. The
typing sample uses 21 consecutive draft updates after scrolling.

| Native fixture | First display | Scroll step p95 by pass | Steps over 16.67 ms of 360 | Worst draft step | Reopen | Resume |
| --- | ---: | --- | ---: | ---: | ---: | ---: |
| 64 turns with sections | 199 | 15.67 / 15.42 / 15.61 | 10 | 2.77 | 173 | 229 |
| 48 turns with sections | 132 | 13.51 / 15.48 / 13.83 | 8 | 2.38 | 157 | 211 |
| 48 turns with tables and diagrams | 764 | 9.22 / 8.78 / 8.11 | 1 | 7.68 | 693 | 941 |

All three runs held position with zero drift. These debug times are in
milliseconds. Compared with the earlier 48-turn measurements above,
the smaller initial layout moved some work to scrolling. The narrow
sectioned fixture now has eight steps over 16.67 ms, up from one.
The diagram fixture still takes longer to open than text.

For the full signed app, the local Jaeger runs used the same window,
offline server, two visits and 120-step reversals described above.
A temporary driver added two 21-character draft checks after each
scroll, one immediate and one with 55 ms between updates. It then
inserted 23 characters through the focused AppKit editor with 45 ms
between updates, checked both strings after each character and jumped
to the middle answer. The timed steps include layout and display work
and exclude the pacing waits. The editor check does not measure a
physical keyboard or the time to present a frame.

| Signed desktop app | 64 before | 64 after | 48 before | 48 after |
| --- | ---: | ---: | ---: | ---: |
| Time to latest reply | 492.9 / 651.6 | 235.9 / 221.8 | 467.1 / 459.9 | 240.0 / 204.3 |
| Longest main thread delay | 332.3 | 76.4 | 325.6 | 65.6 |
| Step p95 | 25.5 / 24.2 | 18.9 / 19.2 | 18.5 / 18.4 | 18.5 / 18.6 |
| Largest position error in points | 1.0 | 0.0 | 0.0 | 0.0 |
| Steps over 16.67 ms of 240 | 101 | 23 | 50 | 45 |
| Callback gaps over 33 ms | 19 | 2 | 2 | 2 |
| Draft steps over 16.67 ms of 84 | 30 | 3 | 17 | 5 |
| Native editor steps over 16.67 ms of 46 | 13 | 3 | 3 | 1 |
| Editor p95 | 21.7 / 21.8 | 18.5 / 14.9 | 20.6 / 16.5 | 15.1 / 5.5 |

Before uses `da10c85`. Pairs of times refer to the first and second
visit. The longest main thread delay fell on both workloads. The
48-turn full-window step p95 changed little. Both full-window
workloads still have steps above 16.67 ms and a few long display
callback gaps. Two passes do not establish a sustained frame rate.
These changes are confined to the desktop client. No Rust resource
lifetimes, telemetry defaults or test tolerances changed.

## Data limits and release decision

The exporter accepts fixed operation names and numeric counts. It adds generated trace and span IDs, timestamps, service name and app version. It excludes user, project and session IDs, message content, file paths, URLs from the workspace, credentials, screenshots and error text. A collector can still see connection metadata and when the app is in use. Choose a destination you trust.

Export is best effort. One batch of up to 128 spans can be in flight and one can wait in memory. Encoding and network requests run off the main actor. Batches wait half a second. Failed requests, excess spans and pending data on quit can be lost. There is no on-disk spool, retry loop or fallback destination.

The exporter and its settings are currently limited to Swift debug builds. Once the desktop app is stable, the goal is to let people troubleshoot their own published builds with the same explicit opt-in. Before shipping or continuing that support, review the data fields, overhead and user controls internally or in a GitHub issue. No release decision authorizes silent collection.

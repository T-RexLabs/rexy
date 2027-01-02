# Guiding work and reading a long reply

## When a request is running

The right time to send a follow-up depends on its purpose. “Use the existing component” needs to reach the current request. “Check the result in dark mode” needs the first request to finish. [VS Code](https://code.visualstudio.com/updates/v1_109/) separates queue, steer and stop-and-send. [OpenAI’s guide to working with Codex](https://developers.openai.com/blog/mastering-codex-remote-for-engineering) also distinguishes queue from steer.

In Rexy, Return queues while busy. Steer interrupts an active reply and waits for a new suspension event for that turn before sending the correction. During tool work the correction takes effect at the next safe step. Pause interrupts generation and keeps the request in the session. A transient partial reply can disappear. Completed edits stay in place. Resume continues without submitting the draft. Steer while paused sends the correction and resumes. Only the server can confirm the pause.

The request and the App Window have different scopes. Stopping window control ends that authorization. Resuming the conversation cannot restore it. A new selection and approval are required.

## When the reply becomes a reference

In the harness example, a reader looking for the run command had to scroll through a diagram, a table and an entire program. Most headings had the same size as the body. The original source already had enough structure to navigate it.

- [W3C heading guidance](https://www.w3.org/WAI/tutorials/page-structure/headings/) uses headings to expose structure and support navigation. Give real headings space, a stronger type scale and native heading semantics. Keep the current body size.
- [GOV.UK accordion guidance](https://design-system.service.gov.uk/components/accordion/) warns that hidden content can be missed. Keep steps, warnings and results readable in sequence. Keep jumps available as the reader moves through the answer. Keep transient output stable while streaming.
- [ChatGPT writing and code blocks](https://help.openai.com/en/articles/20001246-working-with-writing-blocks-and-code-blocks-in-chatgpt) provide actions beside reusable content. [Claude artifacts](https://support.claude.com/en/articles/17153992-what-are-artifacts-and-how-do-i-use-them) give independent work a surface beside the conversation. These are product references from documentation. They do not establish which layout Rexy users prefer.

Rexy builds the Sections menu from completed Markdown replies with at least two headings and 900 UTF-8 bytes. A code comment inside a fence never creates an entry. Repeated titles target distinct blocks. Keep short replies simple. Copy uses the model's original text. Navigation needs no provider request or extra generated summary.

## Desktop evaluation

These checks used the signed evaluation build and ChatGPT in a disposable project. They are developer checks. Independent usability testing is still needed.

| Story | Counterexample and observed result |
| --- | --- |
| 38 | During the first live run, Steer let a 1,433-token tree guide finish before the correction. After the fix, steering while section two streamed produced a single reply, CEDAR. |
| 39, 88 | Queued OAK with Return, paused, edited the queue to MAPLE, changed chats and resumed with the correction still in the composer. After a second pause, Return sent the correction. The short answer came first and MAPLE came once. The queue editor initially lost keyboard focus. After the fix, Save returned focus to the composer. A separate quit and relaunch restored the pause, revised queue and draft. Cancelling that follow-up kept the draft. |
| 33, 40 | When a proposal appeared before generation finished, expanding Changes removed Resume. After the fix, paused in Edits, resumed from Summary and steered from chat. The pending proposal remained separate. Rejected the test proposal and verified the original label on disk. In a second live chat, paused after the first write to a scratch file. Inspected Alpine and the unchanged second line, then steered the second write from West to East. Changes showed two applied edits. The file contained Alpine and East. Restored read-only access for that chat. |
| 22 | Server fixtures covered explicit retry and interrupted streaming. No live outage or account revocation was induced. |
| 87 | Opened the original harness answer. The menu listed its seven numbered sections and the main.py subheading. Jumped to the implementation and to Run it. The command appeared under the correct heading. |

## Scroll measurements

The native offline fixture uses a 468 by 800 point window and samples 120 scroll steps per pass. It measures view updates and display work. It does not measure live inference. With two more rows loaded per batch, an isolated 16-turn run spent 320 ms on the slowest first-pass step. With four rows per batch the first pass took 4.49 ms at the 95th percentile and 6.03 ms at maximum. Loading all older rows lazily instead produced over 20 steps above 16.67 ms on each pass.

The 48-turn stress case originally had ten steps above 16.67 ms on the first pass, a 170 ms 95th percentile and an 882 ms maximum. Repeatedly promoting rows from lazy history to the retained stack changed the height and scroll target during the gesture.

Keeping the same bounded set of recent rows throughout a scroll reduced the first-pass 95th percentile to 11.83 ms. One of 360 steps exceeded 16.67 ms, with a 33.22 ms maximum. The height and requested positions stayed within one point. The trade-off is first display time for this diagram-heavy debug fixture, which rose from 173 ms to 1,145 ms. That run used a shared 64 KiB budget for up to 96 rows. See [long conversation measurements](performance.md#long-conversation-rendering-and-replay) for the separate request and reply budgets. These measurements cover this fixture only.

After adding the reader, the 16-turn test had a first-pass 95th percentile of 7.18 ms, with all 360 steps below 16.67 ms. In the 48-turn test with the separate evaluation app still open, the first-pass 95th percentile was 19.03 ms and 54 of 360 steps exceeded 16.67 ms. The same test run in isolation measured 11.86 ms at the first-pass 95th percentile with one step over 16.67 ms, a maximum of 30.13 ms and a first display of 1,237 ms. Both runs maintained document height and position. The difference between runs does not establish a cause. The benchmark draws the transcript alone. It does not measure a split window during live inference.

### Opening a saved conversation

The desktop model processes each event page in order. It updates history after replay and combines repeated session and usage requests. The conversation pane waits for the last page before laying out messages and scrolling to the end. On a connection failure, the partial history and recovery controls remain available.

A lazy stack for each turn cut first display to 148 ms in the 48-turn fixture but moved the requested scroll position by 373 points. We discarded it. The retained window stays the same size. Tables wrap when the columns have room and keep horizontal scrolling for wider content. Diagrams draw connectors in one pass and keep the nodes as native text.

Ran the same 48-turn fixture before and after the change, in sequence with the evaluation app open. The baseline uses the reading view commit d66f330 with the same timing and restoration checks. Both debug runs used a 468 by 800 point test window and the local offline server.

| Measurement | Baseline | Updated |
| --- | ---: | ---: |
| First display of preloaded messages | 1,364 ms | 1,136 ms |
| Return from an empty chat through replay and layout | 2,537 ms | 1,099 ms |
| Fresh model and server through display of the latest reply | 2,621 ms | 1,148 ms |
| First scroll pass, 95th percentile | 18.11 ms | 5.58 ms |
| Steps above 16.67 ms across three passes | 40 of 360 | 1 of 360 |
| Draft update, median | 20.03 ms | 14.92 ms |

All 96 message IDs stayed in order. With cells wrapping, the document grew from 49,514 to 52,538 points. Each run held its own height and requested positions within one point while scrolling. Both restores reached the end. The longest updated step took 22.46 ms. These are local application timings. The resume check has warm AppKit and rendering caches and excludes process launch and provider sign-in.

## Reading view

A long answer can become a reference while the conversation continues. Keep the answer inline. Put **Reading view** beside Copy on every completed reply and in the header when reading a long answer. A new answer never replaces an open reference. A tab belongs to one reply in the current conversation. It resolves that reply from the transcript and shares its formatting cache. Workspace actions appear as text. Opening a reader makes no provider request and grants no file access.

Use **Sections** in a narrow pane and a persistent outline when there are multiple headings and at least 880 points of workspace width. A program with no headings needs neither. Restore the top visible block when returning to the tab. A long code fence counts as one block, so restoration does not track individual lines. The saved tab contains the event number and block index. Moving a conversation to another project drops these references because the new session can reuse event numbers.

### Native checks for stories 89 and 90

Used the separate signed Rexy Review debug app on macOS, with ChatGPT and gpt-6.3-astra. The original harness guide came from saved history. The trail tracker was a new standalone chat. These are developer checks.

| Story | Observation |
| --- | --- |
| 89 | The live 718-token guide contained four headings, a table and Python. The reader stayed at section three while the 24-token follow-up arrived. Pasting full copy into an empty draft showed the Markdown headings, code fence and last paragraph. Copy code produced only Python. Cleared both test pastes without sending them. A third, 498-token code-only answer opened in a second tab without a Contents menu. |
| 90 | Show in chat initially centered a tall message. After targeting the heading, jumping to the implementation and the permission warning in the harness guide returned to the corresponding sections. The unsent test draft survived a chat switch. Reopening the tab and relaunching the app restored the selected section. |
| 90 | Returning from a project chat initially selected section three in the outline but showed the top of the guide. After restoring the block once the pane is mounted, the reader returned to the same scroll fraction for sections two and three and the end of the guide. A separate local fixture checked duplicate tabs, reference-only storage and removal of references on project moves. |
| 75, 89 | A new live ChatGPT checklist included a sortable table and branching diagram. At 467 points the columns wrapped and the diagram expanded. While a 432-token follow-up streamed, scrolling up held position and the table stayed sorted. Jump to latest returned to the end. Switching chats restored the unsent draft and the reader position. |
| 90 | Show in chat left Jump to latest at the end of the transcript. After checking the actual distance to the end, the button appeared for an earlier section and cleared at the bottom. Top in the reader previously left 28 points above the first heading out of view. After the fix, Top and relaunch both reached scroll position zero. |

### Native checks for stories 91 and 92

Used a separate Rexy Workspace debug build on macOS with a standalone draft and the offline TrailDemo project. These are developer checks. No request went to a provider.

| Story | Observation |
| --- | --- |
| 91 | The old empty panel resized chat before a tool was chosen. The header, Workspace menu and ⌥⌘B now show a picker in place. The first build selected the whole draft on dismissal and could leave focus in chat after opening Browser. After the fix, typing after Escape inserted a character before the last letter of the draft. Return opened Browser with its address field focused. Clicking outside the tab picker also preserved the address caret. |
| 91 | A standalone chat offered Browser and App Window. The project added Project Files, Changes and Quick Open. Control-N originally stayed on the first Quick Open result. After the fix it selected the second file and Control-P returned to the first. The same keys worked in the command palette. |
| 92 | Relaunch restored the file and Changes tabs with Changes selected. Focus and restore preserved the hidden sidebar and 467-point chat width. Closing the last browser tab from focus returned to chat. Reopen Closed Tab recovered the unfinished address. |

### Native checks for stories 93 and 94

Used the separate Rexy Workspace debug app on macOS with the TrailDemo offline project. These are developer checks. The provider sheet was cancelled without a key or a request. No window was shared.

| Story | Observation |
| --- | --- |
| 93 | Clicking inside the padding above and to the left of the tab close icon closed one tab. Dragging its title still reordered tabs and double-clicking it expanded the workspace. Clear kept search focused and Close returned to chat. Editing a file reference, cancelling and removing the reference preserved the draft. The attachment controls also worked with a 427-point workspace. |
| 93 | File search previously offered Go Up and Go Down for zero matches. The new previous and next buttons were disabled at zero. Searching for Trail found three lines. Previous wrapped from 1 to 3, Next returned to 1 and Close dismissed the bar. |
| 93 | A 100-point drag left chat at 467 points and a 30-point drag moved the sidebar only 14 points. After the fix the same drags changed chat from 467 to 567 and the sidebar from 262 to 292. Double-clicking each divider restored its starting width. |
| 94 | Only the chevron opened the original App Window inspection section. The revised header responded to the title, trailing space, chevron, Space and arrow keys. Accessibility reported the disclosure state. Tab initially skipped Connection options in the provider sheet. After the fix Right opened it, Tab reached the nested name field, Shift-Tab returned and Left collapsed the section. The project header toggled separately from its New chat button. |

The change summary’s revert action was outside this manual check. The offline scroll fixture retained its requested position and document height. Each of two 360-step runs had one first-pass step over 16.67 ms (18.86 and 16.68 ms). The highest per-pass 95th percentile was 3.55 ms. These measurements cover fixture layout and display work.

## Reviewing document attachments (95–97)

The composer owns file selection and the unsent draft. The local reader prepares a text snapshot or a scaled image. Project source references retain the existing file access rules. The provider receives only the selected message content and any attached images on send. The full message is available under **Context → Message text** before sending and **Full request** afterwards.

Used an isolated macOS debug build and synthetic documents. These observations cover the desktop workflow and the configured ChatGPT model.

| Story | Observation |
| --- | --- |
| 95 | The old standalone importer rejected binary files as invalid text. The first slide import used the numeric slide ID and failed on a real presentation. Resolving the relationship ID restored slide order. ChatGPT returned the correct call sign from Word, cook from text, two stops in presentation order, crate counts and total from Excel, permit code and restriction from a two-page PDF, shelter code from one ZIP member and the three colored shapes from a PNG. The preview omitted the hidden sheet and slide notes. |
| 96 | ZIP started with file names only. Selecting packing.txt replaced the list with its contents. A long text file split into two parts. Editing the second part and switching back and forth retained the edit. Context contained Copper Bridge in place of Quartz Lookout. ChatGPT returned Copper Bridge. The compact transcript expanded to show the full request. |
| 97 | A damaged DOCX blocked a three-file batch. **Review remaining files** kept both valid files. Removing one left the other editable. In TrailDemo, attaching index.html kept the workspace closed. Cancelling an external PDF preview left that reference and the typed draft intact. Automated tests also cover stale imports after moving a conversation, mixed project and external files, hidden rows and columns, and the message limit. |

Office and PDF support covers extracted text and stored values. The checks do not establish OCR, visual fidelity, spreadsheet recalculation or compatibility with every document producer. Image input requires a compatible model. Treat document content as untrusted input.

The final seven-file check used ChatGPT with gpt-6.3-astra. Context showed six collapsed text rows and one image. Expanding the archive row showed the selected entry. The current message used 907 bytes. The answer matched the source values, including 23 fruit crates and 17 blanket crates, for a total of 40. Two offline 360-step scroll runs retained the requested position and document height. The first run had no steps over 16.67 ms. The second had one at 17.87 ms. These measurements cover fixture layout and display work.

## Mermaid diagrams in chat and Reading view (98–100)

The previous renderer accepted a small set of flowcharts. A TCP sequence with
participant aliases and state notes appeared as code. The transcript now keeps
the original text for copying. Once a Mermaid fence closes, a separate renderer
prepares a local preview and a vector drawing for zoom. Chat and Reading view
share that work. Neither view executes diagram actions.

| Story | Observation in the macOS app with ChatGPT and gpt-6.3-astra |
| --- | --- |
| 98 | A saved handshake and a fresh reply showed the client and server, state notes and message directions. The sequence and state diagrams appeared together in Reading view. Zoom, Fit and Escape returned to the reply with the draft intact. |
| 99 | The first copy confirmation shifted Source. Reserving space for both labels kept Source clickable while Copied was visible. Reopening the conversation restored both diagrams. A pasteboard test compared the original bytes, including CRLF and indentation. |
| 100 | A live reply contained an unknown diagram followed by a cyclic flowchart. The first block retained its code and the second displayed the loop. Separate tests covered incomplete streams, malformed edges, oversized input and a click directive. |

The same offline 16-turn scroll fixture ran back to back on this Mac with
debug builds. Across three passes the median display step was 4.73–4.83 ms
on 2354480 and 4.23–4.28 ms with previews. Each had one step over 16.67 ms
in 360 steps. Both retained the requested position and transcript height
during scrolling. These measurements cover application work on one display.

## Sections and Reading view (101–103)

Previously, both navigation rows could be offscreen in the middle of a guide.
The header now follows the passage near the top of chat. The section menu
marks the active heading. Indentation and occurrence numbers distinguish
subsections and repeated titles without changing the Markdown. The header
opens a structured answer at that section. The book beside Copy opens the
specific answer and preserves its existing reader position.

Used a separate signed macOS debug app with ChatGPT and gpt-6.3-astra.

| Story | Counterexample and observed result |
| --- | --- |
| 101 | The saved harness guide exposed Run it from the middle of the reply. A new hiking guide had two Checklist headings. Selecting the second initially left Equipment checked because both shared the last scroll offset. Keeping the explicit target until manual scrolling fixed the selection. |
| 102 | Opening the first Checklist initially moved chat back to Route as the window split. Anchoring the jump through reflow kept both panes on the first Checklist. The model identified the fourth table item as a whistle. The short answer opened separately. Switching back preserved the guide position and the unsent draft. |
| 103 | The compact reader and wide outline retained the selected checklist. Show in chat returned to the selected heading, including Return at the bottom of the guide. Manual chat scrolling left the reader in place. |

A second live answer, a sketching guide with just two headings, initially
lost its menu when the entire answer fit below the question. The first
visible section now supplies navigation in that case. Reopening the hiking
chat also restored the inactive short answer's label from the transcript
without persisting its text in tab history. At 320 points the chat header
used compact icons and kept the selected heading in view.

The tests use saved and live responses. They do not establish which design
readers prefer. Position is a section in chat and a block in the reader.

With the offline debug fixture at 468 × 800 points, 16 answers with four
sections each gave median steps of 2.83–2.88 ms. None of the 360 steps took
more than 16.67 ms. The existing rich fixture gave medians of 1.55–1.56 ms
and one step over 16.67 ms. Both passed the position and restoration checks.
Set `REXY_SCROLL_SECTIONS=1` with `REXY_SCROLL_BENCHMARK=1` to exercise the
section fixture.

## Terminal tabs (104–106)

The workspace owns a local shell per terminal tab. Only an explicit selection
or visible screen capture enters the annotation editor. Review and Send use
the same frozen text. Attaching a snapshot gives the conversation no handle
to the process. A chat can move with that text after its shell ends.

I tested a signed development build on macOS 27.2 with an isolated profile,
a project chat and a standalone chat using ChatGPT (gpt-6.3-astra).

- **104 · Needed help on first attempt.** Opening Terminal in the project
  picker started zsh in the project, but typing still targeted the composer.
  Clicking the shell restored input. After moving focus on window attachment,
  the picker and command palette both focused the terminal. Two shells kept
  separate output across tab switches, hiding the workspace and switching
  projects. The standalone shell started at home.
- **105 · Partial on first attempt.** Selecting a line and adding a note
  worked after closing its tab. ChatGPT returned the marker and note label.
  Starting with Annotate raised a modal error. The revised toolbar invited a
  drag and opened the editor with just the selected line. A second request
  used a screen captured before restarting the shell. The preview contained
  the two visible lines and excluded the earlier command. ChatGPT returned
  the build ID and count. A follow-up after relaunch returned the new
  selection and the earlier build ID together.
- **106 · Independent for exit and recovery.** Exit status 7 left the output
  visible. Restart gave a clean prompt. Closing a tab during a foreground
  command offered cancellation. Cancel kept the command running and Ctrl+C
  returned to the prompt. After quit and relaunch the chat retained its sent
  messages and opened without terminals.

The process tests use a real local pseudo-terminal and a temporary project.
They check window size propagation, foreground job cleanup, capture limits
and tab history. A project move test confirmed the shell ended and the
attached text stayed with the chat. The checks cover ordinary foreground jobs. Processes
that deliberately detach from the terminal can outlive it.

## Browser interaction and spacing (107–109)

I used a signed build with an isolated profile, the local Ridgeline page,
a scrollable test page and live ChatGPT in two standalone chats.

- **107 · Independent.** Interact let me open and close About on Ridgeline.
  I typed into a page field and scrolled. After Resume, clicking a button
  selected it. Interact returned control to the page and kept the typed value.
  Closing the preview left the move in the draft. A new browser tab initially
  left focus in chat. After the fix, the first and second tabs both focused
  their address field.
- **108 · Independent for stacks.** Moving the Ridgeline heading down 100 CSS
  pixels moved the paragraph and button clear. Undo and redo restored the
  spacing choice. A second drag initially snapped a shifted paragraph back
  from y=105 to y=90. WebKit now reports y=115 after a further 10-pixel drag.
  Native WebKit tests also covered a flex row, a fixed overlay, grid fallback,
  edited text and removal of the temporary effects.
- **109 · Independent.** Returning through an attachment brought both pins
  back after scrolling. Replacing the heading with an identical copy left
  only the paragraph live. I confirmed the replacement and kept the order.
  Without offsets or spacing answers in the question, ChatGPT reported the
  heading at +25 CSS pixels with neighbors shifting and the paragraph at +35
  with neighbors staying in place. The earlier Ridgeline reply identified
  the h1 and its +100 move. Neither check requested file changes.

The browser measures direct siblings in groups of up to 100 children. The
preview does not solve general CSS layout or resolve conflicting explicit
moves. Only the selected changes and their spacing instructions go to chat.

## Live preview and visual comparison

Checked the signed macOS app with a disposable local trail page and ChatGPT
using gpt-6.3-astra. The page had a viewport-height introduction followed by
a heading, link and input. Only the test project received file edits.

- **32.** Switching to Changes and back initially moved the scroll indicator
  from 51.62% to 33.38% even without an edit. The web view now keeps its
  measured frame during tab changes. At 727 × 737 the indicator stayed at
  49.74% through tab switches, a background undo and a live heading edit.
- **41.** The first edit changed the heading. The second changed the link
  label and color. The centered divider hid the change on the left. Side by
  side now shows both links immediately. Checked the original and previous
  images, divider drag and arrow keys. Cleared the pair and confirmed a new
  comparison appeared for the third edit, “Alpine loop”.
- **42.** Undo and redo worked at 375 × 737. Comparing with the desktop
  original identified the different sizes and withheld the divider.
- **43.** A warning above the page initially resized it. The overlay kept the
  same position. Cancel kept the typed value. Leaving annotation mode allowed
  a deferred reload. With the server stopped the file changed on disk and
  the page failed to load. After restart, Retry preview restored the page at
  the same position without applying the edit again.

The tab holds a bounded set of viewport images. History advances on observed
applications. Edits received together can share one comparison. This check
used a static local HTTP server. It does not establish when a framework has
finished an asynchronous rebuild or whether an HTTP 200 page is correct.

## Development builds and visual comparison

Checked stories 110 and 111 in an isolated signed copy of the macOS app
with ChatGPT gpt-6.3-astra. The disposable project used Vite 8.3.8 on
loopback. Checked the files, server events and visible page independently.

- **Delayed output.** With 47e4965 the server returned “North crossing”
  2.15 seconds before publishing “Cedar summit”. Rexy offered Compare
  while still showing the old heading. On the candidate, the first two
  responses still contained “Cedar summit”. The next contained “Granite
  ridge”. Compare showed those two headings at 727 × 737 and the page
  stayed at 49.74% scroll.
- **Client reload.** Fast redo initially lost the reference and reported no
  visible update. Undo with a draft erased the input. After gating the
  page's own reload, redo kept the comparison and undo kept the draft.
  Cancel kept the old page. Explicit reload brought back the saved heading.
  A live follow-up compared “Granite ridge” with “Fern pass”.
- **CSS replacement.** The fixture removed the client script after load.
  Checking only the script tag caused a redundant reload. Checking the
  loaded resource as well kept the same document load marker through undo,
  a live heading color edit and redo. The comparison showed cream and mint
  at 43.62% scroll. Undo with the heading offscreen gave a single retry
  action. Dismissing the notice kept that action in the footer.
- **Recovery.** Stop ended observation without a second write. Native
  WebKit tests covered HTTP 500, an HTTP 200 error overlay, unchanged
  output, a late publication, navigation during a check and a real POST.

This uses a bounded observation of the rendered viewport and document title.
There is no universal completion signal across development servers. A stable
intermediate screen can still precede the final render. Animations can also
prevent the samples from matching. The file edit remains a separate event.

## Workspace and chat files (91, 97, 112–115)

New tab now opens inside the workspace. Chat files owns the review of
attachments for one conversation. Project files still browses the folder.
These checks supersede the earlier picker and batch review checks.

- **Navigation.** In the native app, Escape returned to the draft with no
  tabs open. In a project, searching for sample.txt selected the existing
  tab. Entering a loopback address opened the test page. Cancelling the
  next search restored that page.
- **Recovery.** Previously, one damaged document stopped the entire import.
  With four synthetic files selected together, three entered the draft and
  the damaged Word file blocked sending. Retry failed until the document
  was repaired. A second retry added just that document. Replacing the log
  with a longer one allowed selection and editing of its second part.
- **Live replies.** ChatGPT identified the station code in the text file,
  the edited platform code, the ticket color in the Word document and the
  blue circle in the PNG. After changing the source file and reopening
  Rexy, the saved message still showed JUNIPER-483. Reusing the excerpt
  and editing the copy produced SAGE-932 and the correct white background
  in the next reply. A separate chat had no attachments.
- **History.** Opening a result initially cleared the filename filter.
  After the fix, both requests remained in the filtered list while switching
  between their excerpts. Recent images can be reused during the session.
  Only the image marker was available after restart.

## Terminal annotations (105, 116–118)

The terminal tab owns a frozen copy of its visible rows. Review edits a
second copy. Only a confirmed attachment enters the draft. Closing the
tab ends the shell and releases the frozen rows. Editing an attachment
keeps its identity and never requires a running terminal.

I ran a separately signed development build on macOS 27.2 with synthetic
output and a standalone ChatGPT conversation using gpt-6.3-astra.

- **Moving output.** A command printed three lines and then a delayed
  fourth line. Shift-click selected all three. Command-click excluded
  the owner. Cancelling review kept the selection. I removed the tag
  from the first line, attached the copy and saw the delayed line and
  original tag in the live shell. After closing the tab I edited the
  comment. The draft contained one attachment. Message text showed
  only the selected values with an omission marker between them.
  ChatGPT returned RAVEN-42, exit code 17 and an unknown owner.
- **Repeated selection.** SwiftTerm initially disabled the new menu
  action. Adding a frozen excerpt also returned focus to the shell.
  After the fixes I used the context menu on a live selection, picked
  a second line from the frozen view and pressed Return in chat.
  ChatGPT returned both values, CEDAR-68 and 35.
- **Recovery.** The previous screen action rejected a large capture.
  With 55 lines of multibyte output, the new action opened the line
  picker. At first the composer kept keyboard focus. After the list
  took focus on mount, Down and Shift-Down selected two rows. Return
  opened review. A longer edit exceeded the limit by 160 bytes and
  disabled adding. Reset restored the 305-byte draft. Escape cancelled
  review and a second Escape returned to the shell.
- **Exit and history.** After exit status 2, I attached a synthetic
  compile error with the Diagnose comment. ChatGPT identified the
  missing BlueLake module and explained what was still uncertain.
  After relaunch, the compact messages kept short values and comments.
  Full request restored the exact reviewed lines.

## Reading across a knowledge base

[Obsidian's local graph](https://obsidian.md/help/plugins/graph) lets the reader explore around a note. [Notion's links and backlinks](https://www.notion.com/help/create-links-and-backlinks) put the referring pages within reach of the document. In Rexy, a knowledge base is also an access boundary. Start at the current page and use only that base's page index. Combine multiple relationships to the same page. Keep the existing lists for quick keyboard navigation. Show up to six neighbours at once in the local view. The whole-base view includes disconnected pages and pairs a canvas with a searchable list.

[Notion's editor](https://www.notion.com/help/writing-and-editing-basics) keeps common writing actions close to the text. Keep the Markdown source portable, add a checklist action and retain the same text view when the writer checks the rendered page. A preview should preserve selection, undo and the scroll position of the editor.

[Obsidian's embeds](https://obsidian.md/help/embeds) illustrate the benefit of reading referenced content in place. In a model reply the destination comes from generated text. Show the path or URL first. Resolve a project file again when the reader chooses Preview. Keep web navigation explicit, start movies paused and keep checklist edits local to their view.

## Native workspace checks

These results come from an isolated macOS development build with a temporary project and an offline server. A test driver supplied the structured reply. The timing runs used the local Jaeger collector with screenshot capture off.

| Story | Counterexample and observed result |
| --- | --- |
| 199 | The active project once had no removal action. Removing it opened an unassigned chat. A regression test reopened the folder, matched the original session ID and verified the original file. |
| 200 | Opening the search sheet held the main queue for 334 ms despite candidate preparation taking under 1 ms. The in-window modal measured 39 ms in the same workflow. Four repeat opens took 42–62 ms. Escape, outside click and Close restored focus. Return opened the result. |
| 201–203 | Closing Chat files returned to New tab. On this Mac a fresh zsh could report status 1 for a bare exit. Native exit and Control-D events closed only the shell tab. An explicit exit 5 retained the output. Closing New tab hid the workspace. |
| 204 | A jump to a search hit left the conversation following the latest message. The corrected view showed the centered arrow. Clicking it returned to the latest reply. The trace showed one anchor restoration instead of two. |
| 205 | The captured Quick Look surface was blank for media. Native image and PDF previews showed the generated files. The movie started paused and advanced by 0.5 seconds during a playback check. The DOT diagram rendered and a checklist changed from one completed item to two. |
| 206–207 | A linked subpage appeared as one neighbour with both relationships. Selecting it showed the inverse relationships. A text edit reached the local store. The editor kept its selection and undo history after preview. |

### Conversation search as a destination

Stories 200 and 209 replace the modal interaction above. In the previous window,
opening Search disabled the sidebar and limited results to a 664 × 490 panel.
The native offline check used an isolated history with repeated titles at
1400 × 840 and 970 × 660. Search occupied the main body. The sidebar opened
Library directly. Escape restored the selected range in a draft. The command
palette closed independently, and Return opened the selected chat.

The first project filter returned zero conversations because the same folder
was addressed through two paths. Resolving the chosen folder to its existing
history entry returned all 24 eligible chats in the final screenshot run.
Unread narrowed that list to one. Reset retained the phrase. Control-N,
Control-P and the arrow keys moved the selection. The palette shortcut initially
failed with the field focused. Binding the registered shortcut to the page
header action opened it from that field.

### Artefacts in Search

Stories 210–211 cover finding an item without remembering its conversation.
Conversations stays the default. Switching scope keeps the phrase. Each
scope retains its filters and selection. Pasting an exact `rexy-item#` locator
selects Artefacts and clears filters. Return opens the item in Library.
Back restores Search. Use Open source for the original message when available.
Attaching an item to a new message remains a separate action.

Search reads the connection's saved copies off the main thread. The same
discovery path as Library checks eligible visible chats for shared document
excerpts, image references and assistant Mermaid diagrams. Saved copies win
by item ID. Images match by metadata. Project membership requires a matching
chat reference and folder. Independent notes and copies with missing sources
remain available in All projects. Changing a query filters the current snapshot.
Changing connection, membership or local revision replaces it. No persistent
index is created.

An early check took 224 ms to scan 27 chats even though none contained linked
items. Discovery therefore runs only in Artefacts. Opening a saved hit avoids
a second linked scan. A linked preview reads only its eligible conversation.
Within a Search visit, a complete bounded scan can also serve repeat scope
switches. A message, changed sources or another connection invalidates it.
Each switch reads saved copies again while the new scope opens. Search and
Library build the index of eligible chat references off the main actor.

The native check used the same word in a note and a shared document. Both
appeared in Search at 1400 × 840 and 970 × 660. Filtering to Linked left the
document. Return opened its Library preview. Back restored the selection and
phrase. An exact item reference then opened the saved note. Tests cover two
folders with the same name, saved versus linked identity and a missing source.

## Visual consistency and interaction checks

Stories 193 and 213–217 cover controls that people use in more than one tool.
The workspace toolbar reserves 48 points. The empty state owns the guidance
and actions below it. Arrange actions vertically and allow scrolling only when
the content exceeds the available height. Keep the toolbar in place while the
user scrolls. A search with no results must offer a way to change or clear
the criteria. Keep the input height constant when the clear button appears.

In the 970 × 632 window with the sidebar and chat visible, the original
Changes toolbar appeared partway down the pane. Its offline instructions
crossed the divider into chat and the action ran off the right edge. After
the change, Edits and Summary stayed under the tabs and the instructions
wrapped above Go to chat. A pending offline CSS edit showed both Reject
and Apply. A long simulated Browser error scrolled below the address bar.

The native walkthrough used an isolated profile with 37 conversations.
At 1200 × 760 it covered Reading view, App Window and hiding the sidebar.
At 1400 × 840 it covered Search, Library and returning to a draft. Escape
restored the selected characters. A click near the trailing edge of Full
request opened the disclosure. Left and Right closed and opened it. Space
and Return toggled it. Clearing Library search accepted the next character
without a second click. Conversation sizes of 12 and 22 points changed the
message and composer while the workspace controls kept their size.
With Chat files visible, typing a filter, clearing it and typing again left
the draft unchanged. Clicking the trailing space of the two-action summary
opened its details. Left closed them and Right opened them again.

## Conversation activity and recovery (218–221)

The composer shows what is happening now. The transcript keeps the actions
that explain each answer. A tool can prepare an edit successfully while the
user still has a decision to make. Use the edit ID to read its current state
from Changes. Keep pending approvals visible in a group with mixed decisions.
Show the target of an active tool only when the dispatch ID and tool name
both match. Use the server's turn start time and update only the clock each
second. The timer stops when there is no active turn.

The native checks used a temporary AppKit driver, separate test profiles and
generated project files. Both ChatGPT and the OpenAI API ran the following
cases in the Mac app.

| Case | Observed result |
| --- | --- |
| Read an earlier answer during a reply | Previously the status disappeared on the first text and scrolled out of view with the transcript. The current step stayed above the composer. The earlier answer stayed in place through completion. |
| Follow the same passage during streaming | In the first revision, local OTEL recorded 11 anchor restores for ChatGPT and 5 for the API. After separating the live edge from a selected passage, a repeat recorded 1 each. These counts describe the two runs, not a latency benchmark. |
| Inspect work | A click on the activity row exposed the read target and outcome. Local OTEL recorded one expansion per click. Both replies contained the generated file value. |
| Change direction | Steering returned the requested file value. A subsequent proposal showed Needs approval. Rejecting it left the file unchanged. After reopening, the activity and Changes both showed Rejected. |
| Recover | Pause, switch chats and return preserved both the queue and the unsent draft. Cancelling the queued item and resuming kept the draft. Closing the test server connection and reconnecting restored the history without resubmission. |

A separate offline replay at 970 × 632 covered sign-in failure and successful,
failed, skipped and unconfirmed actions in one group. The first compact row
cut off the failure label, and a one-line error used the entire details area.
The corrected row showed Failed and Draft in full. Expanding Details showed
the single line below its control. Automated tests cover multiple proposals,
edit states, dispatches across pages and mixed research outcomes.

## Knowledge base authoring (222–226)

Use the editor for portable Markdown. Command-S saves in place. Done returns to the reader. Type `/` on a blank line for blocks, or `[[` to link or create a page. Use Option-Up and Option-Down in the outline to reorder siblings. Option-Right nests a page under the previous sibling. Option-Left moves it up one level. Drop a page on **Pages** to move it to the root. Use Properties for changes to a parent shared across bases.

These checks used a signed macOS development build with a disposable Engineering base and an offline server. No provider request was needed.

| Story | Observation |
| --- | --- |
| 222 | Command-S originally closed the editor. After the change, a named child opened with typing focus. Save kept focus, Preview returned to the selected passage in section 21, and undo and redo still worked. The saved file contained one pair of bold delimiters. |
| 223 | A task originally displayed as a bullet with literal brackets. Toggling it now changed the Markdown marker. Inserted a Mermaid diagram, a document and a small image. At 970 × 632 the first attempt wrapped actions and enlarged the image. The repeat kept Save and Done on one line and the image at its original size. |
| 224 | The first pointer drag focused the row without moving it. After changing drop targeting, dragging Refreshing tokens onto Release checklist expanded that branch and changed the stored parent. Dragging Review notes to Pages kept it selected at the root. Keyboard moves changed level and order. Store tests checked cycles, stale moves, shared pages and backup order. |
| 225 | An unmatched link search created a fourth page and inserted its relative link without leaving the editor. The backlinks list showed the referring passage. Automated checks excluded examples inside fences and pages outside the base. |
| 226 | The whole-base graph showed all three original pages, including an isolated checklist. A line originally crossed the selected label. The repeat kept labels clear. Selecting a neighbour and going back restored the starting page. Tests checked relationship, depth, title and tag filters. |

## Library content management (stories 142 and 227–231)

Used signed macOS development builds at 970 × 632 with an isolated profile, local server and disposable data. No provider requests were involved. The deletion check used a verified equivalent copy of the active Library.

| Story | Check and observation |
| --- | --- |
| 227 | The desktop and server integration test removed the original conversation after saving an excerpt. The link disappeared from history and the saved text remained available. A separate test removed the independent copy and retained the source file. |
| 228 | Previously both Trek projects shared a filter label. The native picker distinguished North and South. North returned two items. Adding the older date range left one. Adding Import left none. Reset restored all eight. Tests repeated the combined filters inside a base and at the Library root. |
| 229 | Text size alone assigned zero bytes to the image body. The storage view included the binary asset and matched the 58,141 bytes on disk. A 713-byte page appeared in both Engineering and Support and counted once overall. Changing groups cleared the selection. Automated checks used an invalid image link and verified that deleting the batch failed before detaching pages. |
| 230 | Back from a document restored the retention preview. Cancel preserved the selected 614-byte copy. Confirming deletion reduced the total to 57,527 bytes and left seven items and both bases intact. A second run showed eight candidates among 104 items. Saving the 90-day preference, reopening storage and restoring Keep everything left all 104 items in place. |
| 231 | Opening Edit on a page with an interrupted checkpoint restored its text. The local save wrote that text and cleared the checkpoint. A regression test that previously allowed deleting a page with unsaved edits now verifies that its recovery file survives the refused deletion. Tests also covered changes on disk after review. |

Two local OTEL storage spans for 104 items measured 13.63 and 14.57 ms. These measure the storage task, including the background file scan. The separate Library scrolling benchmark measured p95 intervals of 7.18 and 6.01 ms, with no samples above 33 ms. These results describe the test runs on this Mac.

## Rich responses and interactive content (232–237)

The signed macOS debug app used disposable projects and synthetic values. The test driver opened the conversation and captured the window. Native controls were exercised in the app. Live requests went to ChatGPT (gpt-6.3-astra) and the OpenAI API (gpt-5.4-mini). Additional scenarios used fixed replies so the input, including malformed content, was repeatable.

| Story | Observation |
| --- | --- |
| 232 | Both providers initially returned independent checkboxes for a single decision. Both later produced a single-choice control. Adding one option preserved the existing draft and sent nothing. The first split view lost selections between panes. After the fix, a multi-select fixture showed both selections in both panes, appended them once and cleared both. Automated checks also cover changing text size. |
| 233 | In a fixed reply the supporting note opened and closed independently. The diff showed additions and removals without an apply button. A test compared the rendered lines to the original text. |
| 234 | ChatGPT originally substituted a line chart. The API sometimes emitted JSON. Both returned the requested area chart on the final run. Replaying a matching JSON example started on Source and permitted switching to Chart. The accessibility tree initially counted both area and line. After hiding the decorative mark it reported 12, 20 and 16. The PNG opened with the expected series. A table saved from Reading view put 2 before 11 on disk and preserved the original order in chat. At 970 points wide the toolbar and the reply measurements now wrap as groups. |
| 235 | Fixed replies showed labelled edges and sequence messages. Enlarging and exporting the D2 flow produced a one-page PDF. The equation retained its exponent in the accessibility tree. Automated cases covered unsupported notation, styles and includes. |
| 236 | A missing image showed an error. Advancing to the valid image cleared it. An empty audio fixture exposed a player with zero duration. Rexy now checks duration. A valid five-second WAV waited for Play and stopped at the end. Project changes and external audio routing were checked in tests. Video, PDF and Office previews were not individually exercised in this run. |
| 237 | Right-click did not reliably reach a heading menu. The visible menu added only the second section to an existing draft. Tests rejected an oversized addition and kept malformed choices and incomplete actions inert. |

Local OTEL spans on the final provider runs measured reply preparation at 0.20 and 0.32 ms and Reading view opening at 40.51 and 40.90 ms. One earlier chart interaction measured 283 ms until the next main queue callback. This measurement includes other work on that queue. It does not isolate drawing time. The final separate scroll tests measured p95 intervals of 5.89–6.32 ms in the transcript and 8.72 and 8.49 ms in Reading view with no position drift. One transcript sample reached 20.67 ms. These measurements apply to the fixtures on this Mac.

## Cross-tool context and attachments

Previously, a terminal selection or a browser note could go into the current draft. A user who wanted to reuse it elsewhere first had to send it or copy it by hand. The composer search only covered Library items. The bookmark now saves the reviewed text directly. The picker holds the selection until the destination chat and all sources pass validation. The existing attachment importer commits the batch in one step.

| Stories | Observed on macOS |
| --- | --- |
| 143, 238 | In the native review controls, saved a redacted terminal selection and a browser note with the original label off. Cancelled each editor. The original draft retained its text and gained no attachments. The saved browser copy included the site origin but excluded the route, query and private label. The terminal copy excluded the removed line. |
| 239, 240 | Selected both saved copies in another chat. Switched a project file from Path only to Copy text and reviewed all three together. The picker showed 393 bytes and the existing draft survived. Tests also rejected an oversized UTF-8 message and a replacement symlink. |
| 241 | Opened the picker with @. Changed Guide.md on disk after selecting it and a saved terminal excerpt. Rexy named Guide.md and blocked Add. Remove and refresh kept the terminal selection. Selecting the new revision attached both items with the current draft and no stale text. |

A separate signed test build ran the native client with disposable projects, synthetic selections and the local server. The driver saved the two copies, switched conversations, and added a project file and a passage from a registered Markdown collection. Each run rejected a changed note with zero partial additions. After reselection, ChatGPT (gpt-6.3-astra) and OpenAI API (gpt-5.4-mini) each returned the four expected codes in order, including a different random file code per run. These checks used prepared selections and the app's send path. They did not exercise a live shell or website.

Local traces recorded context.search, context.add and context.save. The four context.add spans across both final provider runs took 0.67–15.54 ms, including the two rejected attempts. These spans measure validation and draft insertion. They exclude provider time and screen drawing.

## Knowledge base page controls

With a parent page, the overflow menu used to align with the breadcrumb while Edit, Properties, Add subpage and Ask sat beside the title. The gap changed with the page hierarchy. The page and editor now share a toolbar. The page title determines how much room remains for secondary labels.

In the signed offline app, a sample page with a parent and one child kept all actions on the title row at 970, 1,160 and 1,420 points. At 970 points a long title wrapped to two lines and the two secondary controls kept their icons. At 1,160 points both labels fit. Typing in the document, opening Preview and Properties, then returning to Edit preserved the insertion point. Done retained both edits. Ask offered the page alone or both pages. The overflow menu opened and cancelling Add subpage returned to the original page.

## Editing and navigating knowledge pages (242–245)

[Notion](https://www.notion.com/help/columns-headings-and-dividers) and [Obsidian](https://obsidian.md/help/plugins/outline) support navigation by heading. [Bear](https://bear.app/faq/how-to-use-the-info-panel-table-of-contents-and-backlinks-in-bear/) keeps a document’s outline and references close to the text. [Apple Notes](https://support.apple.com/guide/notes/format-notes-apd1955d3b21/mac) offers paragraph styles. In Rexy, Pages still describes the base. Sections describes the current page and sits beside its relationships. A local picker leaves the width of the document unchanged.

The old heading command could prefix an existing heading again. Style replaces the level. The editor owns the selection and native undo. Sections uses the same source offsets as the reader and excludes fenced examples. Library history keeps a separate position for each visit and drops removed destinations. Position updates during scrolling do not publish changes to the catalogue. History is local to the current navigation path. External rewrites can shift offsets.

The signed offline macOS app used disposable pages with a parent, child, link and two headings named Summit trail. The window widths were 970, 1,160 and 1,420 points.

| Story | Observed result |
| --- | --- |
| 242 | Filtering by summit left entries 5 and 8. Down and Return opened entry 8 beside the parent link. Top of page returned to the start. |
| 243 | Changing the second H2 to H3 preserved the first H2. Undo and Redo restored the expected markers. Tests also cover Body, Unicode, blank lines, CRLF and fenced examples. |
| 244 | Following the link and returning twice restored the same heading and scroll position. Results restored the one matching Library row. From global Search, Search results restored the Artefacts scope, query and selected row. Closing Search returned to the filtered Library. |
| 245 | Initially Edit selected the right line while the viewport stayed at the top. Revealing the line after layout made the heading visible. A native window test checks both the selection and visible rectangle. Preview preserved selected link-adjacent text. Done showed the updated status and the original section. |

## Project edit review and revisions

[Codex review](https://learn.chatgpt.com/docs/code-review?surface=app) scopes a review to a turn or a wider set of changes. [VS Code](https://code.visualstudio.com/docs/agents/run/review-code-edits) keeps file inspection distinct from accepting or discarding edits. [Cursor](https://cursor.com/docs/agent/review) supports review during an active task.

In Rexy the request is the starting point. The same file can appear in unrelated requests, and separate revisions can still need a decision. History groups by the recorded request. A revision joins that group only when its saved parent matches. A missing request gets a neutral label. File names alone never establish a revision. The comparison shows two original patches because they can have different starting contents.

Edits holds the live decision. Summary shows the combined result. History is read-only until the user opens a specific edit. This preserves existing direct edits, group undo and Library editing. Chat updates stay bounded, and older decisions load on demand. A decision on an old pending edit may move out of the chat update immediately. In that case the client checks its number and digest in History without sending the decision again.

### Walkthrough results for stories 246–248

A signed test build ran the native desktop client against disposable Ridgeline projects. A fixture sent the requests through the app to live ChatGPT and OpenAI API connections. The review, search, comparison and decision checks used the native controls.

| Story | Observed result |
| --- | --- |
| 246 | Searching for “instead” found the API revision. Compare still showed the filtered-out original. Returning to History restored the filter. A separate 33-edit server test verified paging and session isolation. The Swift integration test left the oldest edit pending, rejected 32 newer edits, then confirmed the oldest decision without a second write. |
| 247 | ChatGPT and the API both returned a second proposal for the same heading. The saved diffs showed the original and revised wording. In a separate ChatGPT run, selecting the first proposal again produced two sibling revisions. Comparing those revisions survived switching from stacked to side by side. The file stayed untouched. |
| 248 | With ChatGPT, rejecting the original and applying the revision changed just the heading. With the API, applying the revision first blocked the outdated original and still allowed rejection. A local file change during comparison also blocked approval. Restoring the file allowed a fresh check, while switching to Read only kept Apply unavailable. The unrelated composer draft survived each run. |

## Returning to a workspace and sharing selected output

Stories 249–253 were checked with the native macOS app at 1160 × 770. A temporary startup driver used an isolated history, a local page in WebKit, a real login shell and live ChatGPT and OpenAI API connections. The driver created the test content, switched conversations and checked the outgoing message before sending it. The page menu, terminal name, keyboard search, next match and attachment review were also exercised through native controls.

| Story | Observed result |
| --- | --- |
| 249 | Switching conversations initially saved the expanded workspace as split. Saving before changing the layout kept the expanded workspace, shell PID, draft and three attachments together. A separate offline run switched between projects with the same conversation ID. The second project started empty. The first retained its tab. |
| 250 | The first relaunch used a missing temporary preferences directory and lost the saved tab. With persistent preferences, a fresh process restored the phone preview and 125% zoom without a request. Opening the address returned to 320 CSS pixels. WebKit tests kept a different path and a URL with a query at the top. |
| 251 | With two distant heading notes, choosing the first note from Interact returned to Summit Willow and retained Echo Point. A separate gesture test verified that visiting an earlier target retained its move and the redo for another target. |
| 252 | Renaming the active terminal to Trail build kept the same process through a chat switch. A two-terminal test checked that the other shell had a separate query and neither terminal appeared in saved tabs. |
| 253 | The toolbar worked on the first attempt but Command-F did not. After binding the shortcut, the field found both matches above the viewport. The message initially showed raw coordinates and a terminal wrapper. The revised summary showed both labels, notes and the named selection. The adjacent private line was absent from the message. Both providers returned Summit Willow, Echo Point and RIDGE_842. |

## Comparing and reusing response data

Stories 254–257 were exercised in the native macOS app with ChatGPT and the OpenAI API using gpt-6.3-astra. An isolated startup driver submitted a request for a four-route table, three tasks and a visits chart. It opened Reading view after the filter and sort, and checked that edits to the draft left the original answer and message count unchanged. Native controls were exercised on each live reply. Repeat runs used the same app with the driver selecting the values. Window sizes were 1160 × 770 and 1040 × 770.

| Story | Observation |
| --- | --- |
| 254 | The original table kept its sort inside one view. Filtering North now gave three rows. Sorting Cost kept Moss, Birch and Cedar in that order in both panes. Searching East gave zero matches and changing the query restored the rows. A narrow table initially scrolled and then wrapped Region. After adjusting compact spacing, all four short headings fit. |
| 255 | The comparison control offered Cost and Delta. Choosing Delta showed 6, 0 and −3 around a common baseline. Switching back retained the three sorted rows. The comparison is computed on this Mac after the response finishes. Tests cover ambiguous numbers, duplicate names, missing values and mixed units. |
| 256 | Checking Weather changed both panes to two of three tasks complete. Only Confirm route went into the existing draft. The first version joined the checklist directly to the table. Follow-ups now separate Markdown blocks with a blank line. |
| 257 | The selected value survived switching through Data and Source and back to Chart. The draft retained its initial text and received the chart title, Moss and 20. The first long draft showed the beginning. The final API run showed the last value with the insertion point at the end. Neither provider received another message. |

Inspection state belongs to a message and block in the open conversation. It clears with the reply cache on conversation changes. The two new optional telemetry events record filter and comparison interactions without recording text or values. The native controls reuse the composer budget and Library save path. There is no change to the server, tools or verification contracts.

## Inspecting media and documents in a reply

A gallery selection, PDF page and diagram source choice belong to a reply block. They last for the open conversation. Each preview owns its file, player or image. Opening Reading view alone does not grant another preview access. The expanded PDF draws one page at a higher resolution and suspends the inline raster while open. The Office text view uses the bounded attachment reader locally. The optional document text span records cancellation or failure without a filename or content.

Native walkthrough on macOS, 1040 × 770. A temporary startup driver opened an isolated project and requested six standalone Markdown links and a Mermaid sequence from ChatGPT and the OpenAI API using gpt-6.3-astra. The links referred to synthetic local files. The providers supplied the replies. Native interactions exercised the controls. Both runs ended with the original reply, message count and unsent draft intact.

| Story | Observed result |
| --- | --- |
| 258 | Previously local pictures stopped at the inline thumbnail and a new pane started at image one. The second image now stayed selected in both panes. The other pane still required Preview. Retry opened a restored missing image. Both six-second recordings started paused. Started video on the ChatGPT run and audio on the API run, then closed each during playback. |
| 259 | Previously a PDF required sequential navigation and Office files only offered Quick Look. Entering 3 opened the last page. Moving back in the enlarged view returned to page 2 in chat. Opening the PDF in Reading view also showed page 2. Layout and Text both exposed marker 62 in the Word file. Tests cover a shorter PDF, invalid data and a link replaced with one outside the project. |
| 260 | The original single-row diagram toolbar competed with the title. In split view the controls wrapped under the title in chat and stayed inline in the wider reader. Clicking the drawing opened it. Zoom showed 141% then 200%, and Fit returned to 100%. Source carried over to the reader. Tests cover PDF content, original source, invalid input and alternative notation. |

The initial keyboard check used a different key layout from the host. The API run verified zoom in, zoom out and reset on the active layout. The walkthrough did not exercise a physical pinch, external image download, spreadsheet or slide preview, or the export save panel.

## Reusing media, passages and diagrams

Stories 261–264 used the native macOS app at 1040 × 770. A temporary startup driver requested linked project files and a Mermaid diagram from each provider using gpt-6.3-astra. The walkthrough used native controls in chat and Reading view. The driver created a second conversation, attached the saved copies, checked the outgoing request for excluded content, sent it and followed the source link back.

| Story | Observed result |
| --- | --- |
| 261 | Initially the expanded PDF stretched the controls and shrank the page. After grouping the controls, the fitted page filled the available height. Selecting the page two heading left out the orange bar. Both the save sheet and Context showed the crop and note. A reverse drag selected the red part of a picture. |
| 262 | The earlier Office preview combined sections. The new selector skipped hidden content. Only slide two went into Library and only the selected cell text went into the draft. Changing PDF pages cleared the text selection. Cancelling a Word save kept the passage available for another attempt. |
| 263 | A diagram previously required a context menu to save. Diagram actions saved the original Mermaid source and added it to a draft. Both providers identified Ridge as the final node from the saved copy. Unit tests cover an alternate notation and the distinct identity of separate selections. |
| 264 | With the source picture and Office file moved out of the project, ChatGPT identified yellow, PINE48 and KITE74. The OpenAI API identified red, PINE83 and OAK92. The original conversation retained its reply, message count and unsent draft. |

The slides and workbook used small XML archives to check text extraction. This does not verify their Quick Look layouts. The picture, PDF and Word file were local test documents. The preview prepares a bounded copy from the displayed content. The composer checks the attachment budget and Library owns storage. Leaving the view cancels delivery and the destination chat is checked again after preparation.

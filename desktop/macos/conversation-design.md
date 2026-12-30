# Guiding work and reading a long reply

## When a request is running

The right time to send a follow-up depends on its purpose. “Use the existing component” needs to reach the current request. “Check the result in dark mode” needs the first request to finish. [VS Code](https://code.visualstudio.com/updates/v1_109/) separates queue, steer and stop-and-send. [OpenAI’s guide to working with Codex](https://developers.openai.com/blog/mastering-codex-remote-for-engineering) also distinguishes queue from steer.

In Rexy, Return queues while busy. Steer interrupts an active reply and waits for a new suspension event for that turn before sending the correction. During tool work the correction takes effect at the next safe step. Pause interrupts generation and keeps the request in the session. A transient partial reply can disappear. Completed edits stay in place. Resume continues without submitting the draft. Steer while paused sends the correction and resumes. Only the server can confirm the pause.

The request and the App Window have different scopes. Stopping window control ends that authorization. Resuming the conversation cannot restore it. A new selection and approval are required.

## When the reply becomes a reference

In the harness example, a reader looking for the run command had to scroll through a diagram, a table and an entire program. Most headings had the same size as the body. The original source already had enough structure to navigate it.

- [W3C heading guidance](https://www.w3.org/WAI/tutorials/page-structure/headings/) uses headings to expose structure and support navigation. Give real headings space, a stronger type scale and native heading semantics. Keep the current body size.
- [GOV.UK accordion guidance](https://design-system.service.gov.uk/components/accordion/) warns that hidden content can be missed. Keep steps, warnings and results readable in sequence. Offer direct jumps from either end. Keep transient output stable while streaming.
- [ChatGPT writing and code blocks](https://help.openai.com/en/articles/20001246-working-with-writing-blocks-and-code-blocks-in-chatgpt) provide actions beside reusable content. [Claude artifacts](https://support.claude.com/en/articles/17153992-what-are-artifacts-and-how-do-i-use-them) give independent work a surface beside the conversation. These are product references from documentation. They do not establish which layout Rexy users prefer.

Rexy builds the Sections menu from completed Markdown replies with at least three headings and 900 UTF-8 bytes. This is a starting threshold for testing. A code comment inside a fence never creates an entry. Repeated titles target distinct blocks. Keep short replies simple. Copy uses the model's original text. Navigation needs no provider request or extra generated summary.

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

Keeping the same bounded set of recent rows throughout a scroll reduced the first-pass 95th percentile to 11.83 ms. One of 360 steps exceeded 16.67 ms, with a 33.22 ms maximum. The height and requested positions stayed within one point. The trade-off is first display time for this diagram-heavy debug fixture, which rose from 173 ms to 1,145 ms. Earlier rows outside the 96-row or 64 KiB window still load lazily. These measurements cover this fixture only.

After adding the reader, the 16-turn test had a first-pass 95th percentile of 7.18 ms, with all 360 steps below 16.67 ms. In the 48-turn test with the separate evaluation app still open, the first-pass 95th percentile was 19.03 ms and 54 of 360 steps exceeded 16.67 ms. The same test run in isolation measured 11.86 ms at the first-pass 95th percentile with one step over 16.67 ms, a maximum of 30.13 ms and a first display of 1,237 ms. Both runs maintained document height and position. The difference between runs does not establish a cause. The benchmark draws the transcript alone. It does not measure a split window during live inference.

## Reading view

A long answer can become a reference while the conversation continues. Keep the answer inline and offer **Reading view** at either end of a completed reply of at least 900 UTF-8 bytes. The message menu works for shorter answers. A new answer never replaces an open reference. A tab belongs to one reply in the current conversation. It resolves that reply from the transcript and shares its formatting cache. Workspace actions appear as text. Opening a reader makes no provider request and grants no file access.

Use **Contents** in a narrow pane and a persistent outline when there are multiple headings and at least 880 points of workspace width. A program with no headings needs neither. Restore the top visible block when returning to the tab. A long code fence counts as one block, so restoration does not track individual lines. The saved tab contains the event number and block index. Moving a conversation to another project drops these references because the new session can reuse event numbers.

### Native checks for stories 89 and 90

Used the separate signed Rexy Review debug app on macOS, with ChatGPT and gpt-6.3-astra. The original harness guide came from saved history. The trail tracker was a new standalone chat. These are developer checks.

| Story | Observation |
| --- | --- |
| 89 | The live 718-token guide contained four headings, a table and Python. The reader stayed at section three while the 24-token follow-up arrived. Pasting full copy into an empty draft showed the Markdown headings, code fence and last paragraph. Copy code produced only Python. Cleared both test pastes without sending them. A third, 498-token code-only answer opened in a second tab without a Contents menu. |
| 90 | Show in chat initially centered a tall message. After targeting the heading, jumping to the implementation and the permission warning in the harness guide returned to the corresponding sections. The unsent test draft survived a chat switch. Reopening the tab and relaunching the app restored the selected section. |
| 90 | Returning from a project chat initially selected section three in the outline but showed the top of the guide. After restoring the block once the pane is mounted, the reader returned to the same scroll fraction for sections two and three and the end of the guide. A separate local fixture checked duplicate tabs, reference-only storage and removal of references on project moves. |

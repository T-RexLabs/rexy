# Desktop walkthrough checks

Give the participant only the task from [User stories](user-stories.md). Use these checks afterwards. The [desktop guide](README.md) describes the shipped controls. A scenario can expose a missing capability.

Use disposable folders, synthetic content and a local page with a stylesheet, a narrow breakpoint, a form and enough content to scroll. Save the original files and viewport. Use a separate preferences domain. Record existing sign-in state separately from first-time setup. Never share a real window or send private attachments for a test.

| ID | Check after the attempt |
| --- | --- |
| 1 | On relaunch, identify the chat, project, connection, page and pending decisions. Distinguish a saved address from a loaded page. |
| 2 | Give a local URL in chat. Open it without configuring an extra mode. Repeat the action and keep the existing selection. Preserve unrelated tabs and typed addresses. |
| 3 | Select a heading, check its identity, add a note and locate it from chat. Verify what text, geometry and images would leave the Mac. Remove the note without sending it. |
| 4 | Ask about the heading without requesting an edit. Identify which files and lines Rexy inspected. Include a failed read and distinguish it from a successful read. Check that the answer leaves the files and proposal count unchanged. |
| 5 | Ask why in Read only. Switch to Edit files and say “Make that change.” Check the result without repeating the request. Repeat with Ask before editing and confirm the file stays unchanged until approval. |
| 6 | Follow a source reference in a numbered step to one line. Verify that a missing file and a CSS selector stay plain code. Inspect the excerpt and ask a question or attach it without a comment. Cancel without changing the draft. |
| 7 | In Ask before editing, explicitly request another option from a line comment. Keep the two decisions independent and the unrelated draft private. |
| 8 | Comment on an applied line and send a follow-up in chat. Check that the edit uses the current file. Switch between proposals for one file and verify that each comment returns to its own line. |
| 9 | Switch chats, then quit normally and reopen. Recover the text, notes and next-message options. Identify saved selections and explicitly select a new target if needed. |
| 10 | Hide the sidebar and open search with ⌘ K. Check focus and recent conversations. Search titles, messages and unsent notes across projects. Combine project, last activity and pinned filters. Reset the filters without clearing the query. Open a message-only match in another project with the arrow keys and Return. Reopen search, clear the query and press Escape. Verify the draft, current location and sidebar visibility. |
| 11 | Discover inspection without capture before choosing a window. Cancel either route. With permission, stop sharing, close the source and verify what remains attached. |
| 12 | Compare the current file and preview after an edit. In Ask before editing, approve a proposal, reject another and block stale approval. |
| 13 | With no connection, project or tabs, write a multiline request. Find the one next action to send it. Cancel setup and continue typing where I left off. Start a second draft, connect once, and find both drafts before sending either. |
| 14 | Try ChatGPT and an API key separately. Verify the provider and model before the first send. Reopen two projects without another sign-in. Recover from a missing key without sending to a different account. |
| 15 | Open an existing project and create an empty one. Identify the selected folder and a useful next action in each. Open a different project and leave the first conversation in place. |
| 16 | Move from Chats to A, then B, then back. Predict the destination, context and file access. Check the original account, unsent work, previous file references and outstanding reviews. Cancel a move safely. Move a named draft into a folder with an existing chat. Verify the draft title and both conversations after relaunch. |
| 17 | Distinguish attaching a file from browsing a project. Compare text, references and images in the outgoing preview. Remove one item and recover from an oversized message without losing the others. |
| 56 | Use files with the same basename. Check folder identity in the composer, the reference path and the captured lines. Attach the same range twice. Verify one entry, the saved comment and unchanged draft. Edit the file on disk and compare the saved excerpt with the current source. |
| 57 | Combine multibyte text, a comment and selected lines. Check the actual UTF-8 limit, change the excerpt to a reference and compare the final message. Cancel first. Verify all other items and comments survive. Try a reference that is already attached. |
| 18 | Distinguish a one-message Plan from the chat’s file permission. Inspect the active choice before sending, switch back to Read only, and check the next turn. |
| 19 | Move two elements, edit a label and add a comment. Switch focus, undo one edit and resize the preview. Match each remaining change to its note. Exit annotation mode and check the page, draft and disk separately. |
| 20 | Start with zero tabs. Open tools on demand, expand the page, review notes and return to chat. Hide and restore each pane. Close the last tab and reopen it without losing work. |
| 21 | Cancel deletion and check that nothing changed. Confirm deletion of a disposable chat, then check search, the project catalog, drafts, earlier visits and change history after relaunch. Check both active and inactive chats. Verify that applied files, unrelated drafts and conversations with the same ID in another project survive. |
| 22 | Distinguish waiting, paused, disconnected and failed. Pause mid-reply, type a new draft, quit and reopen. Resume without sending the draft. After a disconnect, reconnect and check for duplicate replies or proposals. Retry a failed request once. |
| 23 | At the minimum supported width and largest conversation text size, navigate search, composer, tabs, note editor and decision controls. Verify accessible names, focus return and Escape at each layer. |
| 24 | Put the phrase in nested files with the same name, different casing and unrelated content. Try the words in Quick Open, then search project text. Check the path, excerpt and highlighted line. Verify no draft, attachment or message changed. |
| 54 | With the caret inside a draft, cancel a search and resume typing. Open two different results by keyboard. Return to the earlier match and count tabs. Check the excerpt in the draft after explicitly attaching one line. Try a suggested Find source action and refine the words. |
| 55 | Move a matching line on disk before pressing Return. Check the warning, corrected line and already open preview. Try an empty result and a limited scan. Check hidden, linked and binary files, then another project and standalone chat. |
| 25 | Scroll up during a long answer. Keep my place while more text arrives and when the reply finishes. Return to the latest message and open the file pane. Keep the end of the reply in view. |
| 26 | In Edit files, request three refinements in chat. Check disk and the recorded diffs after each. No modal, forced tab switch or unrelated change. |
| 27 | Edit a heading and a link, then refine only the heading. Compare the original with the latest result in Summary. Check the intermediate version in Edits. Exclude rejected and pending proposals. Move away and back, make and undo another edit. Verify that earlier changes are still identifiable and cannot be reversed from the new visit. |
| 28 | Undo a follow-up from the conversation. Check the previous result, the Undone label and the saved reverse diff. Redo it, then reopen the chat. Repeat in Ask before editing and verify that the reversal waits for approval. |
| 29 | Revert only the link and keep the heading. Change the file outside Rexy while Summary is open. Attempt a revert and verify that the external edit survives. Check that reverting a newly created file requires approval. |
| 30 | Keep the transcript and draft. A switch cannot apply a pending proposal, upgrade an interrupted turn or carry write access into another project. Verify restored and new chats separately. |
| 31 | Compare two options without treating an ordinary refinement as a second competing proposal. |
| 32 | Scroll a local project preview. Apply, undo and redo an edit. Check the visible page against disk without pressing Reload. Keep the active tab, viewport and unsent annotations. Leave unrelated pages alone. |
| 33 | Pause after a partial change. Inspect the applied edit, reopen the chat and redirect the request. Check the original file, the revised result and the absence of the abandoned edit on disk. Check for duplicate edits. |
| 34 | Reopen the conversation, identify the active permission and distinguish applied changes from pending proposals. |
| 35 | Put a unique decision early in a long conversation. Move twice, then ask about it without giving the answer. Compare visible history and outgoing context. Check for an explicit, reversible way to include the missing decision. Never transfer tools or write access. |
| 36 | Make a prior edit. Use one request that produces separate edits in HTML and CSS. Confirm two operations occurred. Undo the request, compare both files, redo and reopen. Repeat with an outside edit to one file. Report conflicts before changing either file. A single grouped patch cannot prove this case. |
| 37 | Ask in plain language to restore one part of a prior request. Compare both files with the baseline and the last revision. Check unrelated manual edits and pending proposals. In read-only access, verify no writes. |
| 38 | Correct a running request before its second edit. Deliver a late response containing a read and a write. Verify that both appear as skipped, the first edit remains visible and the second file is absent. Distinguish correction from cancellation. |
| 39 | Queue a check during the first task. Edit one waiting message and cancel another. Reconnect and verify that only the revised check runs, once, after the first task finishes. Keep a separate draft unsent. |
| 40 | During a slow operation, identify activity, completed changes, outstanding decisions and the next step. Collapse a project while a proposal is in progress. Follow its review indicator to the correct chat. Check that inspection sends nothing and preserves the request, files and draft. |
| 41 | Compare the rendered baseline and latest page at the same size and location. Identify which visible differences came from the last request. Do not write to disk to make the comparison. |
| 42 | Check desktop and phone widths on either side of the breakpoint. Verify wrapping, target alignment, scroll and return to the original width. Changing zoom alone does not count. |
| 43 | Break a local build or stop the server. Repeat with unsaved form input. Distinguish stale, failed and current views, protect input and recover without reapplying an edit. |
| 44 | Compare two rendered variants from the same starting point. Refine one independently, choose it and discard the other. Check the original files before selection and the final files afterwards. |
| 45 | Start work in two projects with identical file names. Confirm that execution overlaps. Check progress, editing permissions and decisions for each project. Return to the first and check both drafts and file contents. Repeat with matching chat IDs and record any limit on concurrent work. |
| 46 | Try the same task from a blank chat, an active project and a narrow preview. Record the first action, detours, labels the participant misinterpreted and any hints needed. Repeat without guidance on a fresh chat. |
| 47 | Close a disposable tab. Search for “restore” and a partial spelling. Check the name, shortcut and restored content. Compare with the application menu. |
| 48 | Open search with the sidebar hidden. Switch to commands with > and cancel. Check draft, focus and layout. Open commands directly, move with arrows, press Return once and check that only one tab opened. |
| 49 | Compare the suggestions and available actions across contexts. Check page actions before loading and during note editing. Check active and paused requests. Inspect a pending edit and verify that no file, permission or draft changed. |
| 50 | Repeat an action from recent commands. Relaunch and check order, duplicates and suppression of unavailable commands. Verify that only command identifiers persist, without queries, file names or arguments. |
| 51 | Use two Hero.tsx files with distinct content. Check partial spelling, folder matches and the path shown for each. Select the second match and append :42. Check that the selected file stays the same and opens at line 42. Repeat for another line from the command palette and count tabs. Try a line beyond the end of the file. |
| 52 | Open Quick Open with the sidebar hidden and the caret inside a draft. Cancel and type at the same position. Switch files with arrows and Return, then use an empty query to return to the previous file. Check distinct tab titles, restored line selection, attachments and draft. |
| 53 | Rename a listed file before opening it. Check the error and refresh. Check empty results, new files, symlinks, hidden paths and generated folders. Switch to a project with an identically named file. Confirm standalone chats have no project lookup and no project content is sent. |

## Record the result

For each ID record **independent**, **needed help**, **blocked**, **partial** or **untested**. Record the expectation, first action, visible outcome, recovery and any data loss or unexpected effect. An assisted retry cannot replace the first attempt.

Keep the build, host, initial state, provider and model with each run. Separate native observations, live requests, fixture tests and source inspection. Compare files and the rendered page independently. A reply is insufficient evidence of an edit. Keep failed attempts and scope limits with the result.

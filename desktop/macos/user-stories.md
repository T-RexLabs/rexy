# Rexy Desktop user stories

I have an idea for a running interface. I want to show Rexy what I mean, discuss it, and decide whether to change the source. I can start in a chat or in a project. I can stop after an answer.

These are evaluation goals. The [desktop guide](README.md) describes the current controls. For each story, check whether a person can predict the result **before** acting, recognize it afterwards, and recover from a wrong choice. A working command alone does not satisfy a story.

## From a request to a decision

| ID | What I want to do | Observable check |
| --- | --- | --- |
| 1 | Resume yesterday’s work. | On relaunch, identify the chat, project, connection, page and pending decisions. Distinguish a saved address from a loaded page. |
| 2 | Open a page by asking in my own words. | Give a local URL in chat. Open it without configuring an extra mode. Repeat the action and keep the existing selection. Preserve unrelated tabs and typed addresses. |
| 3 | Point at the exact thing I mean. | Select a heading, check its identity, add a note and locate it from chat. Verify what text, geometry and images would leave the Mac. Remove the note without sending it. |
| 4 | Ask why something looks wrong. | Ask about the heading without requesting an edit. Identify which files and lines Rexy inspected. Include a failed read and distinguish it from a successful read. Check that the answer leaves the files and proposal count unchanged. |
| 5 | Turn a discussion into a change. | Ask why in Read only. Switch to Edit files and say “Make that change.” Check the result without repeating the request. Repeat with Ask before editing and confirm the file stays unchanged until approval. |
| 6 | Check source before sharing it. | Follow a source reference in a numbered step to one line. Verify that a missing file and a CSS selector stay plain code. Inspect the excerpt and ask a question or attach it without a comment. Cancel without changing the draft. |
| 7 | Compare a proposed alternative before deciding. | In Ask before editing, explicitly request another option from a line comment. Keep the two decisions independent and the unrelated draft private. |
| 8 | Refine the change I mean. | Comment on an applied line and send a follow-up in chat. Check that the edit uses the current file. Switch between proposals for one file and verify that each comment returns to its own line. |
| 9 | Resume an interrupted draft. | Switch chats, then quit normally and reopen. Recover the text, notes and next-message options. Identify saved selections and explicitly select a new target if needed. |
| 10 | Find a discussion from a phrase I remember. | Search titles, messages and unsent notes across projects. Open the match with the keyboard. Clear the query without losing the draft or current location. |
| 11 | Choose how to point at a Mac control. | Discover inspection without capture before choosing a window. Cancel either route. With permission, stop sharing, close the source and verify what remains attached. |
| 12 | Check the result on disk. | Compare the current file and preview after an edit. In Ask before editing, approve a proposal, reject another and block stale approval. |

## Starting, switching and recovering

| ID | What I want to do | Observable check |
| --- | --- | --- |
| 13 | Start a conversation before setup. | With no connection, project or tabs, write a multiline request. Find the one next action to send it. Cancel setup and continue typing where I left off. Start a second draft, connect once, and find both drafts before sending either. |
| 14 | Connect once and know which account will answer. | Try ChatGPT and an API key separately. Verify the provider and model before the first send. Reopen two projects without another sign-in. Recover from a missing key without sending to a different account. |
| 15 | Start in the right folder. | Open an existing project and create an empty one. Identify the selected folder and a useful next action in each. Open a different project and leave the first conversation in place. |
| 16 | Move a conversation when its scope changes. | Move from Chats to A, then B, then back. Predict the destination, context and file access. Check the original account, unsent work, previous file references and outstanding reviews. Cancel a move safely. Move a named draft into a folder with an existing chat. Verify the draft title and both conversations after relaunch. |
| 17 | Choose what I share with a question. | Distinguish attaching a file from browsing a project. Compare text, references and images in the outgoing preview. Remove one item and recover from an oversized message without losing the others. |
| 18 | Understand file access. | Distinguish a one-message Plan from the chat’s file permission. Inspect the active choice before sending, switch back to Read only, and check the next turn. |
| 19 | Preview several changes together. | Move two elements, edit a label and add a comment. Switch focus, undo one edit and resize the preview. Match each remaining change to its note. Exit annotation mode and check the page, draft and disk separately. |
| 20 | Choose how much space each task needs. | Start with zero tabs. Open tools on demand, expand the page, review notes and return to chat. Hide and restore each pane. Close the last tab and reopen it without losing work. |
| 21 | Organize work without opening every chat. | Distinguish several unsent drafts and find pending decisions across projects. Rename, pin, archive, move or trash an inactive chat. Restore it without disturbing the current draft. |
| 22 | Recover when a request stops. | Distinguish waiting, stopped, disconnected and failed. Resume or retry the intended request once. Pause mid-reply, quit, reopen and resume. Continue typing in the newer draft without replacing it. Check for duplicate replies or proposals after reconnecting. |
| 23 | Use the desktop with a keyboard and larger text. | At the minimum supported width and largest conversation text size, navigate search, composer, tabs, note editor and decision controls. Verify accessible names, focus return and Escape at each layer. |
| 24 | Find the source when I do not know the filename. | Given a phrase on a page, find a matching line in a nested project folder. Distinguish conversation, folder, file and project search. Inspect a match locally before sharing it. |
| 25 | Read earlier messages as Rexy works. | Scroll up during a long answer. Keep my place while more text arrives and when the reply finishes. Return to the latest message and open the file pane. Keep the end of the reply in view. |
| 26 | Iterate without approving ordinary edits. | In Edit files, request three refinements in chat. Check disk and the recorded diffs after each. No modal, forced tab switch or unrelated change. |
| 27 | Review the combined result. | Edit a heading and a link, then refine only the heading. Compare the original with the latest result in Summary. Check the intermediate version in Edits. Exclude rejected and pending proposals. |
| 28 | Undo the last iteration. | Undo a follow-up from the conversation. Check the previous result, the Undone label and the saved reverse diff. Redo it, then reopen the chat. Repeat in Ask before editing and verify that the reversal waits for approval. |
| 29 | Revert part of a change. | Revert only the link and keep the heading. Change the file outside Rexy while Summary is open. Attempt a revert and verify that the external edit survives. Check that reverting a newly created file requires approval. |
| 30 | Switch permissions without starting over. | Keep the transcript and draft. A switch cannot apply a pending proposal, upgrade an interrupted turn or carry write access into another project. Verify restored and new chats separately. |
| 31 | Ask for alternatives deliberately. | Compare two options without treating an ordinary refinement as a second competing proposal. |
| 32 | Watch the page change. | Scroll a local project preview. Apply, undo and redo an edit. Check the visible page against disk without pressing Reload. Keep the active tab, viewport and unsent annotations. Leave unrelated pages alone. |
| 33 | Redirect work. | Interrupt after a partial change, inspect what was applied and continue without duplicate edits. |
| 34 | Resume work. | Reopen the conversation, identify the active permission and distinguish applied changes from pending proposals. |

## Run a walkthrough

Use two disposable folders, one with a local page and one empty. Include a second chat and a second file with similar names. Keep the viewport, source revision and initial file contents available for comparison. Use synthetic text for account and attachment checks.

- **First visit** — 13, 14, 2, 3, 4, 15, 16. Start without a project. Repeat from an existing project.
- **Edit and review** — 24, 6, 17, 18, 19, 5, 7, 8, 12. Include a cancellation and a source change outside Rexy.
- **Conversational edits** — 4, 5, 18, 26, 30, 31, 34. Start in Read only. Switch access with a follow-up already typed. Send it with Return. Check the file after each refinement. Keep one proposal pending while switching access. Verify a new chat in the same project and one moved to a different project.
- **Review and recovery** — 27, 28, 29, 32, 33. Compare the file, the recorded edits and the visible page after each step.
- **Interrupt and resume** — 20, 9, 1, 10, 21, 22, 25. Check a normal quit separately from a lost connection.
- **Native interaction** — 11, 23. Check the private path first. Repeat key transitions at narrow width.

Record the build, account type, starting state, action, observed result and remaining uncertainty. Separate native observations, live requests, fixture tests and source inspection. Record which decisions actually changed files. Never infer that a live provider executed a tool from its description of that tool.

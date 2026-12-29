# Rexy Desktop for macOS

This development build puts a real Rexy conversation beside a resizable workspace. It uses SwiftUI, AppKit, WebKit and the terminal’s Flight Deck palette.

Use the [desktop user stories](user-stories.md) to evaluate a build from first launch through review and recovery.

## Run locally

Use macOS 14 or newer, Xcode 16.2 or newer, Rustup and Python 3. Run from the repository root on the desktop branch.

~~~sh
desktop/macos/build.sh
open build/Rexy.app
~~~

The script builds the Swift app, Rexy server, task checker and local Tree-sitter helper, generates a Dock icon from the chat avatar and signs the bundle locally. To run the Swift package in Xcode, open `desktop/macos/Package.swift`. Set `REXY_DESKTOP_SERVER` and `REXY_DESKTOP_HIGHLIGHT` to the absolute paths of the matching helpers in `build/Rexy.app/Contents/Helpers`.

The default ad hoc signature changes when you rebuild the executable. If macOS lists Rexy as enabled but Rexy Settings still reports no Accessibility access, remove the old entry in the system permission pane and add the current `build/Rexy.app`. To use an installed signing identity across builds, run `REXY_DESKTOP_SIGN_IDENTITY="Apple Development: Your Name (TEAMID)" desktop/macos/build.sh`.

## Try the workspace

1. Choose **New chat** (⌘ N) to start without a project or tabs. Type a message and press Return. Shift-Return adds a line. If you have no connection, choose **Connect to send**. You can cancel setup and keep typing. After setup, press Return to send. To start in a folder, choose **Open project** (⌘ O) or **New project**. The plus beside a project starts a chat there. Open **Tools** to choose Browser, Project Files, App Window or Changes. Closing the final tab returns you to chat.
2. Start a local development server separately. Open Browser, enter its address and press Return. Use the address menu to remember the origin for this project. **Tools → Open Preview** reopens it without storing the path, query or fragment. Press ⌘ T to open another page. Each browser has its own WebKit view, navigation history, address, viewport, zoom and annotation history. Links that request a new tab open beside the current one. Tabs in the same conversation share a temporary website data store.
3. Choose **Annotate**. Pause over an element to see its role, dimensions and text or layout styles. Click to select it. Hover and selection stay local. Select **Comment** or press Return for a note beside the target. Drag an element or a corner to preview a move or resize and add it to the draft. Arrow keys move the selection by one unit. Hold Shift for ten. Select another element to keep working with both changes visible. **Original** hides the selected change. **Preview** restores it. Undo and redo act on one gesture at a time. Undoing the last change on a target keeps an attached comment. Hold Option over another element to measure spacing. Use **Inspect** for layout guides and navigation to a parent or child. Use the floating palette for comments, rectangular regions and undo or redo.
4. Choose **Phone** or **Tablet** below the page to constrain the viewport to 375 or 620 points, limited by available width. The zoom menu changes WebKit page zoom. Attachments use CSS pixels. Changing the pane width remeasures live targets where possible. Changing zoom, switching device presets, navigating or exiting annotation mode clears live targets. Attached snapshots remain in the draft. Reselect after a dynamic layout change.
5. Collect several notes across tabs. Choose **Review draft** in chat or the note count below the preview. The numbers match the page pins. Locate, edit or remove a note. Include original labels only when needed. Use **Preview message** to check the text and coordinates. **Done** returns to the conversation. The **Changes** tab also lists the draft. **Open Diff** displays a local unified diff with additions and deletions highlighted. Choose **Propose changes** to start a review. Offline, the action is available only for one dragged web element. For file notes, regions, resizes or multiple annotations, connect a provider before you collect the notes.
6. Choose **Tools → Project Files** to browse the current project. In a standalone chat, choose **Attach Files to Message** to keep the chat in place, or move the chat to a project to browse its files. Files open in separate read-only tabs. Use the filename filter, breadcrumbs, symbol list, line jump, reload and wrap controls to inspect source. Symbol navigation recognizes common declaration patterns. Click a line number and Shift-click another to copy a range or attach the displayed excerpt with **Attach to chat**. Narrow panes hide the folder list until you toggle it. Use **Refresh folder and file** to read changes from disk. The file list skips hidden entries and symlinks. If an attached or closed file is unavailable or its path has changed, Rexy keeps the current tab and draft. The viewer reads regular UTF-8 files up to 1 MiB. Viewing a file or patch never attaches its contents to chat.
7. Choose **App Window** to bring a running Mac app into the workspace. See below for sharing permissions and controls.
8. Switch conversations and return. The app keeps tabs and drafts in memory for the open project. Drag the column dividers to resize or double-click to reset. Use the two-arrow control to expand the workspace or the sidebar control in chat to hide it. Closing a tab preserves its attached notes. When you switch connections in the same project, Rexy keeps unsent drafts and their tabs in memory for the original connection. Return to that connection to continue. When you quit, Rexy saves attached notes and drafts on this Mac. Finish any open note before quitting. When you reopen Rexy, it restores the last available conversation without sending the draft.

### Edit text in a web preview

In **Annotate**, right-click an element or Control-click it. Choose **Edit Text** for a plain text element or **Add Comment** for a note. You can also double-click plain text or select the element and use **Edit text** in the footer. The menu can attach the selection, find its label in the project, select its parent, reset changes or remove a saved annotation.

**Preview** puts the replacement in the page and your draft. Scripts on that page can read the preview. Use **Cancel** to leave the page and draft unchanged. Editing works on supported elements with one text node of up to 1,024 UTF-16 units. Form inputs, editable regions and elements with nested markup are excluded. Use a comment for those elements.

You can preview several changes together. Undo, redo or remove a change before sending. When you exit Annotate, the page returns to its original text unless it has updated the element itself. Attachments remain in the draft. Sending the draft shares the replacement, note and selection details. It leaves project files untouched until you approve a diff.

### Move a conversation

Opening a project from the File menu or sidebar leaves the current conversation in place. Use the folder menu under the composer to move the chat. Select a listed project, **Move to Folder** or **Move to New Project**. Choose **Remove from Project** to return the chat to **Chats**. Moving a chat leaves other conversations in the destination intact. The conversation keeps its provider, earlier messages, unsent notes and browser tabs. File tabs close. A file excerpt becomes a reference to the previous project. Sharing stops.

You can also right-click an inactive chat and choose **Move to Project** without leaving your current chat. Rexy creates the destination session when you open the moved chat. If the destination uses a different connection, open the source chat before moving it. Rexy saves a local text copy of earlier messages in `~/Library/Application Support/RexyDesktop/ConversationMoves`. Before the first follow-up, **Preview context** shows the excerpt that Rexy will include with the message. It uses up to eight recent messages and 1,800 UTF-8 bytes within the message limit. Clear the context checkbox to omit it. When only an excerpt fits, **Quote earlier message** lets you search older messages and add a quote to your draft. You can also right-click an earlier message and choose **Quote in reply**. Prior tool results, image attachments and edit authority remain in the original session. **Open original review** returns to the source project for a pending decision.

### Conversations and controls

- Press Return to send or Shift Return for a new line. With no provider connected, Return opens setup and preserves the message for you to send afterwards.
- **+ → Goal** saves a goal locally and includes it with ordinary messages in that conversation until you clear it. A goal does not start a background task. **+ → Plan** asks for a plan with the next message. Remove it by clicking the Plan chip.

- **Hide sidebar** is at the right edge of the project sidebar. **Show sidebar** appears at the left of chat when the sidebar is hidden. Use the right edge of chat to hide or show the workspace. **Expand workspace** at the right edge of the tab bar hides chat and the sidebar for a larger preview. **Restore panels** returns to the previous sidebar preference. Double-clicking a tab also toggles this view.

- Press ⌘ K to search titles, messages, draft text and unsent comments across chats and projects in the sidebar. Open a result to see the latest matching message or return to its draft. Use **Archived conversations** to search the archive. Hidden conversations stay excluded. Search reads local session pages without asking a model. Excerpts stay in memory.
- **Draft** marks unsent work. The sidebar uses the first line or attachment label to distinguish untitled drafts. Rename a draft to keep a specific title as you move it. The number beside **pending** counts proposals awaiting a decision. A draft belongs to its conversation and connection. Rexy stores unsent text, attached notes, images and the Plan option in a private local file under `~/Library/Application Support/RexyDesktop/Sessions/Drafts`. Restored attachments are snapshots. Live page selections and window sharing do not resume.
- Web annotations share geometry, proposed movement, size or replacement text, and your notes. They do not automatically share an image. With an image-capable model, use **Review page screenshot…** in draft review to review a still of the visible web content, including the current preview changes. The image excludes the Rexy controls and annotation pins. Check the image for private content before attaching it. Changes after capture do not update the image. Remove it and take another if needed. The provider receives it only when you send the message.

- In **Settings → Appearance**, adjust **Conversation text** from 12 to 22 points. **Use Default** restores 14 points without changing your browser address. Rexy keeps an existing size preference across upgrades. The preview uses the same heading, body and inline code styles as a reply. The composer, annotation notes, revision feedback and code blocks scale with the conversation. Controls, source files, diffs and web pages keep their own sizes.
- Right-click projects and conversations to pin or organize them. The sidebar keeps pinned projects first and remembers the recent order within each group. It saves project paths, conversation titles and activity times locally. **Move to Trash** removes the chat from conversations, the archive, search and automatic reopening. Open **Trash** in the sidebar and select **Restore** for the chat to bring it back. The server keeps the conversation and edit decisions. Renaming a chat in another project updates the sidebar immediately. Rexy saves its title to the server when you open the chat.
- When you open a project, Rexy returns to the last selected chat for the connection if it is still available and visible. Otherwise it opens the most recently active visible chat or starts a new one. You can still select a chat in **Archived conversations** or choose **Restore Hidden Chats** from the project menu.
- Drag tabs to reorder them. Middle-click closes a tab. Desktop can restore up to 32 tabs per conversation. If the active tab is beyond the first 32 restorable tabs, Rexy saves the first 31 and the active tab. Rexy skips missing, unreadable and out-of-project files. If the selected project file is missing at restore time, Rexy selects the next available tab or the previous one at the end of the list.
- **Reopen Closed Tab** restores an unsubmitted browser address as editable text. It only reloads a page if the address still matches the loaded page. Rexy removes queries and fragments when saving browser addresses to disk. Restored tabs wait for **Open Address**. **Clear Recent Sites** in the browser menu or **Settings** clears suggestions across all tabs and conversations. It leaves open pages and saved tabs intact. Window capture always requires a fresh selection.
- Choose **+ → Files** to attach files. A standalone chat includes the contents of small UTF-8 text files in the 4,096-byte message limit. Use **Review draft → Preview message** to check what will be sent. Avoid files with secrets. A project chat attaches references to files inside the project. If one file is invalid, Rexy rejects the entire selection. You can also drop files on the composer. To attach a clipboard image with a compatible ChatGPT or OpenAI model, press ⌘ V in the composer. The maximum is eight images totaling 3.75 MiB after encoding. Images you send become part of the conversation.
- While Rexy responds, the conversation shows the current step. Expand the activity under **Rexy** to inspect file names, line ranges and reported failures. In a project, select a linked source reference to open the corresponding file and line.
- Scroll up to read an earlier message while a reply arrives. Choose **Jump to latest** or scroll to the bottom to follow new text again.
- Press Return or choose **Queue** while Rexy works to send one follow-up after the reply. Edit the draft or click **Queued** to cancel delivery. Switching chats, losing the connection or pausing leaves it as a draft. **Stop** requests a pause at the next safe point. **Resume** continues the original request.
- If the provider rejects your credentials, choose **Connect Provider** to sign in again or replace the key for the same connection. If you use Rexy configuration, correct the credentials and choose **Reload Configuration**. Choose **Retry** to run the interrupted request again. Reconnecting does not retry the request automatically. Retry leaves new draft text and attachments in the composer.
- If you include a web address in your opening paragraph, use **Open … in Browser** under your request. Rexy returns to a matching live page without reloading it. Otherwise it uses an empty tab or opens a new one. It preserves other pages and unfinished addresses. With a provider connected, **Conversation actions → Suggest Workspace Actions** adds instructions to your message. A supported reply can offer buttons to open a URL or project file, search source, select a unique element, preview a move, reload the page or open review. Each button requires a click. No action can approve a diff. Source search returns up to 30 matching files and can miss dynamic or generated text.
- The footer shows recent input usage when reported by the provider. The Git menu opens existing worktrees offline or switches local branches after confirmation. Refresh status first. A changed file, an untracked file or a pending proposal in any desktop conversation in the worktree blocks switching. Choose **Git → Review Pending Changes** to see the connection, project and chat for each pending review. Select a chat to open its proposals. For a different provider, complete the connection setup for the displayed account. You can cancel to stay in the current chat. If you switch branches or change the current commit outside Rexy, request a new diff before you apply an edit. Reload the relevant page after a switch.
- Choose file access below the composer. Projects start in **Read only**. Select **Edit files** to let Rexy apply ordinary project edits as you chat. Select **Ask before editing** to review each proposal first. The menu also sets the default for new chats in this folder. Existing chats keep their own access. Moving a chat starts it in **Read only** at the destination. Standalone chats have no project access.
- Change access between requests. Finish or resume interrupted work first. A switch leaves all pending proposals untouched. In **Read only** you can inspect or reject them. The **Plan** option asks for a plan for one turn and leaves file permissions unchanged.

Use **File → Open Test Project Offline** to test the local server. Its reply to “hello” is “Received: hello”. An unconnected draft stays local until you choose a provider.

## Connect a provider

Choose **Connect to send** or **Settings → Providers → Manage Connections**. The first connection keeps your other local drafts in the same folder available. Saving a connection sends no drafts. **Use for new chats and projects** sets the application default when connecting in a project. Clear it to select a connection for that project. Previously connected projects reuse their saved connection. A changed or unavailable account may require setup again. The composer menu shows the active provider and model and lets you change models in a conversation.

- **ChatGPT** uses the system browser and Rexy’s default account. Choose **Use existing sign-in** if you already signed in through the terminal. Signing in updates Rexy’s shared credential vault. The account must have access to the models you want to use. Signing out here also affects the shared terminal account.
- **OpenAI** and **Anthropic** accept API keys. Paste a key or choose **Connection options → Load from .env**. Rexy reads only the selected provider’s literal `OPENAI_API_KEY` or `ANTHROPIC_API_KEY` from the chosen file. It ignores custom endpoints and does not run shell commands. Optionally name a connection to keep separate keys. Choose **Test connection** to check the key against the provider’s official model endpoint. API usage is billed separately. Choose a returned model and save. Desktop stores the key in this Mac’s Keychain and passes it to the private server in its environment. Uncheck **Use saved key** to replace it. **Forget key** removes the saved key. Close the active workspace to end an existing connection.
- **Use Rexy Configuration** opens a project with your existing harness settings, including custom gateways. This is a separate entry point. If Finder cannot see credentials exported by your shell, launch `build/Rexy.app/Contents/MacOS/RexyDesktop` from that shell. **Refresh Available Models** requests catalogs from configured connections.

Desktop stores its own setup choices under `~/Library/Application Support/RexyDesktop/Providers`. Each desktop provider has separate conversation history. Changing the setup model starts a new chat if the latest conversation used another model. The composer menu changes the current conversation and lists reasoning efforts when the model advertises them. An online provider may receive submitted messages and project context. Loading the model list makes a network request without submitting a conversation. A listed model can still have account, quota or inference restrictions.

## Read code

The bundled Tree-sitter helper highlights Swift, Rust, Go, JavaScript/JSX, TypeScript, TSX, Python, HTML, CSS, JSON and shell files, fenced replies and reviewed changes. It reads a document through a local pipe and returns UTF-8 byte ranges. Unsupported languages, unavailable helpers and oversized inputs fall back to plain text. Review parses old and new diff fragments separately. Lines containing escaped controls stay uncolored so their warning markers remain legible.

## Annotate a running Mac app

1. Open **App Window** (⇧ ⌘ A) and click **Choose Window**. On macOS 15.2 and later, use the system picker to share one window. On macOS 14 through 15.1, the system picker lacks the app identity Rexy needs for Accessibility. Grant Screen Recording when prompted and select one visible window from the local list. Signing a new build can require renewing access in System Settings.
2. **Show original app** brings the other app forward for interaction. The tab is a read-only ScreenCaptureKit preview. Rexy never forwards input, changes Accessibility attributes or captures audio.
3. **Annotate** freezes the current frame. Use **R** to draw a region or **C** to click a note anywhere. **Enable controls** requests optional Accessibility access. After granting access, resume and annotate again. If the app exposes a matching Accessibility window, **V** selects a control for a move preview. Drag or use arrows, then press Return. Use regions for custom drawing, ambiguous targets or controls missing from the bounded inspection. The inspector reads roles and frames, skipping secure fields. It skips values. Settings can opt into reading the titles of buttons, checkboxes and radio buttons for local use.
4. **Done** keeps the still and its pins. **Resume** clears the overlays and returns to live video. Attached notes remain editable in chat and Changes. Sharing continues while frozen and across workspace tabs. Use **Stop Sharing** or the window header stop button to end it. Closing the tab, switching conversations or projects, and closing the workspace stop capture and release the preview.
5. Frames stay in memory on this Mac. A submitted note includes the app bundle identifier when available, role or region, window-relative geometry and offset in points, and your note. Captured frames and window titles stay local. Each label requires explicit inclusion in its note. For native code changes, use a configured provider and give a source hint if needed. The offline CSS example only accepts web moves.

To inspect without screen sharing, expand **Inspect without sharing a window**. Use **Choose App** to read the controls of one app’s main window through Accessibility. Select a row to review its role and window-relative geometry before attaching a note. Choose the app again to refresh the list. You can also start a timed sample and point at a control in another app. This captures one role and a frame in screen coordinates.

## Iterate in chat

With **Edit files**, ask for a change and follow up in the same conversation. For example, ask Rexy to increase a heading margin, then send “Try 32px instead.” Select **Applied** beside a reply to inspect the recorded diff. Ask for a preview if you want to compare options before applying. File deletions always require approval, including a deletion in a larger patch.

## Review and undo chat edits

Choose **Tools → Changes → Summary** to compare each file’s first recorded contents with the result of the applied edits in this chat. A file disappears from the summary when its edits cancel out. If you move the chat away and back, the summary starts when you return. Select **Earlier in** with the project name to inspect an earlier visit in read-only mode. **Edits** keeps individual diffs, decisions and reversals for the current visit. Select a numbered change in the conversation to open its diff.

- Choose **Undo** in chat for the last applied edit. If a request produced multiple edits, **Undo 2 edits** (or the matching count) reverses them together. Open an individual diff to target just that edit before a group reversal. Group undo requires a complete request in the latest 32 entries, up to eight files, and matching file contents. A conflict blocks the request. Choose **Redo** on the undone edit to restore it. Each action creates a new entry in Edits.
- In Summary, use **Revert change** to restore one of several separate blocks in a file. **Revert file** restores the whole file to its state before the first edit in this conversation.
- **Ask before editing** stages the reversal for review. A reversal that removes a file always needs approval. **Read only** allows inspection.
- If the file or Git checkout has changed, Rexy can refuse the action. Refresh the comparison and inspect the current file. When another edit interrupts a file’s recorded history, review the individual diffs.

A loaded local project preview refreshes after an applied edit, including undo and redo. Set the project preview from the browser address menu or send a page annotation. Rexy preserves the active tab and attempts to restore the page scroll position. Automatic refresh is limited to loopback GET pages. Rexy remembers the exact annotated local page when saving tabs without a query or fragment. Reopen the address to resume automatic refresh. Navigation to another page or moving projects clears this link. If page input, a frame, a draft address or an active annotation prevents automatic refresh, a notice appears. Save any input before reloading manually.

To compare the rendered page, open the viewport menu at the bottom of the browser and choose **Capture viewport for comparison** before the edit. After the page updates, choose **Compare with captured viewport**. The tab keeps one image in memory while you review changes. Rexy does not send this image to the model. Choose **Clear capture** to discard it. Leaving the page or closing the tab also clears it.

## Review an annotation

To discuss a selection first, send a question with **Read only** access. **Prepare changes** under the latest answer reuses the submitted request, including the note and its original coordinates. Check that the target still matches. Add any extra instructions and review the outgoing text. The current draft stays separate. This action does not resend image data. Cancel keeps the chat in its current mode. Submitting enables **Ask before editing** and requests a diff.

If you started in Chats, move the conversation into a project first. **Prepare changes** can reuse the last complete question and answer when both fit in **Preview context** and **Include recent messages** is on. Otherwise, continue the discussion in the project. Open **Preview request** to check exactly which text will go to the provider.

**Changes → Edits** also offers a next step based on the current chat. You can connect a provider, return to chat, use the last answer or propose changes from attached notes.

In **Ask before editing**, select **Request revision** on a pending, applied, rejected or outdated proposal. A revision of a pending proposal leaves the original open. Each decision applies only to the numbered proposal shown.

When you open a pending diff, Rexy checks its original files and Git checkout. Applying one proposal can make another **Out of date**, even in another chat. **Check required** means Rexy could not complete the comparison. In either case, you can still inspect the diff, reject it or request a revision. Choose **Recheck** after restoring the original files or checkout. Approval stays unavailable until the check passes. The server checks again when you apply.

Line comments identify their proposal, file and line. Click the chip to return to the source line or use the pencil to edit the note. For comments on a single proposal, **Revise #…** in the composer opens that proposal even if another diff is visible. A revision cannot include feedback from another proposal.

1. Attach one or more notes, add any extra instructions in chat and choose **Propose changes** in the composer or in **Changes → Notes**. Inspect the exact outgoing request before submitting. Proposing switches that conversation to **Ask before editing**. You can change access again after the reply.
2. With a configured provider, optionally choose a project file as a source hint. Rexy can read and search the project, ask about ambiguous targets and stage edits. Chat shows the annotation note. Expand **Full request** to inspect the prompt and coordinates. A model reply alone cannot create an approval button. The diff must come from the server’s edit ledger.
3. To exercise the flow offline, open a project with an existing CSS file, drag a web element, attach that single move and choose **Propose changes**. Select the stylesheet and enter a selector such as `.headline`. The offline test provider reads its revision and proposes an appended CSS translate rule. This example does not infer a selector or compile arbitrary notes. Check that the selector only affects the intended elements and that the stylesheet is loaded.
4. **Review changes** opens a pending proposal. **Changes → Edits** lists all recorded edits, with pending ones first. Select an edit to see the complete diff and line numbers. Open **Edit details** beside the status to see or copy the full digest. Switch between Unified and Split. Unified wraps long lines by default. Choose **Wrap lines** to toggle wrapping. Select the filename above the diff to open an available project file on disk. Use the bubble beside a line to attach a comment with the digest, line and excerpt. Comments enter the composer and leave the approval decision open. One proposal may cover several files. **Reject** leaves the files alone. With a live provider, choose **Request revision** to ask for a separate diff. For applied changes, Rexy asks the provider to read the current file and preserve any later changes. The revision includes comments on this proposal. Select **Include chat draft** to also send the draft and other attachments. Otherwise, they stay in chat. Check **Preview request** before sending. Cancel keeps revision feedback with that proposal while the conversation stays open. Rexy keeps the original decision and lists each new diff separately for approval. The card after the reply shows the current decision, even if the original reply refers to a pending proposal. **Approve & Apply** authorizes the displayed proposal as a unit. The ordinary local diff viewer remains read-only.
5. The ledger reports **Applied**, **Rejected**, **Out of date** or **Check workspace**. For a changed base, inspect the current files and request a new proposal. For interrupted writes, inspect all affected files. If the decision response was lost, refresh the status before deciding again. Reopen the conversation to recover recent proposals. After reconnecting, use the diff on the current connection to make your decision.
6. On an applied diff, **Applied** identifies the result of that edit. **Next pending** cycles through the other pending diffs. When you request a revision, the parent stays selected until the new diff arrives. The preview action stays available while another proposal waits for approval. **Reload preview** returns to the page that supplied the annotation and revalidates resources such as stylesheets. Rexy uses the link between the proposal and its message to identify the page. Tab and page identifiers stay local. If the source page is unknown, Rexy offers the single open tab by name or **Choose preview** for several tabs. A restored address waits for **Open Address**. If no browser tab is open, choose **New Browser Tab**. **Open preview tab** keeps any unsubmitted address text. Verify the result independently.

## Shortcuts

| Keys | Action |
| --- | --- |
| ⌘ N / ⌘ K | New conversation / search conversations |
| ⌘ T / ⌘ L | New browser tab / focus address |
| ⇧ ⌘ T / ⌘ F | Reopen a closed tab / find in the active file |
| ⌘ 1 through ⌘ 9 | Select a tab by position |
| ⌘ 0 | Reset page zoom in the browser |
| ⌘ Shift A | Open App Window |
| Control Tab / Control Shift Tab | Next / previous workspace tab |
| ⌘ Shift W / ⌘ Shift O | Close workspace tab / open file |
| Control ⌘ S | Toggle sidebar |
| ⌘ Option B / ⌘ Shift I | Toggle workspace / review notes |
| V / C / R | Select and move / comment / draw a region on the focused canvas |
| Arrow keys / Shift and arrows | Nudge a selection by 1 or 10 source units |
| ⌘ Z / ⌘ Shift Z | Undo / redo while the annotation canvas has focus |
| Return / Esc | Add note / cancel drag or exit annotation mode |
| Return / Shift Return | Send in chat / insert a new line |
| ⌘ Return | Attach in the note editor or send in chat |

## Boundaries

- The desktop launches a private protocol 7 server over standard I/O. It uses `~/Library/Application Support/RexyDesktop/Sessions` with separate offline and configured histories. It leaves the terminal supervisor and its database alone. Session history belongs to Rust.
- The server modes for **Read only**, **Edit files** and **Ask before editing** are `plan`, `edit_files` and `review`. Desktop restricts editing tools to workspace list, read, search, edit, replace and apply_patch. Shell commands and extension tools are unavailable.
- If the private server disconnects, you can still copy your draft. Choose **Reconnect** or select the conversation in the sidebar. Rexy keeps the tabs, draft and attachments in memory while it reconnects to the same project and provider. It does not send the draft automatically.
- The web inspector reads main-frame geometry, computed styles and short labels and eligible plain text on explicit selection. Use a region for canvas content and frames. Attached web notes include the origin (scheme, host and port), tag or region, geometry and user note. They omit the route, credentials, query, fragment, page title, form values and page text by default. Expand **Details** to inspect the geometry and select **Include original label in message** to share the original label. Only sending submits attachments. The combined message must fit 4,096 UTF-8 bytes.
- Shared terminal sessions and automatic source matching are future work. The Changes panel lists the latest 32 ledger entries with pending edits first.

## Verify

~~~sh
python3 desktop/macos/check-theme.py
cargo build --locked -p rexy-server
cargo test --locked --manifest-path desktop/macos/Highlight/Cargo.toml
cargo build --locked --manifest-path desktop/macos/Highlight/Cargo.toml
REXY_TEST_HIGHLIGHT="$PWD/desktop/macos/Highlight/target/debug/rexy-highlight" \
  REXY_TEST_SERVER="$PWD/target/debug/rexy-server" swift test --package-path desktop/macos
~~~

The client tests also run on Linux. Without the matching helper variables, integration tests skip. Provider tests use synthetic credentials, local stubs and model selection without inference. The screenshot tour captures ChatGPT and API-key setup in an isolated preferences domain without looking up an account or signing in. Live browser sign-in, Keychain access and real inference require separate checks on a Mac. The macOS workflow builds the app and runs the same test against the bundled server. The test replays a message ID, reopens saved history and verifies that a direct edit request cannot write in Plan mode. Mac-only tests exercise tab lifetimes, hit testing in a real WebKit document, and simulated window frames and Accessibility snapshots without requesting OS permissions.

For manual checks, annotate a link and verify the page stays put. Exit annotation mode and follow the link. Switch tabs during selection, close a tab with an attached note and verify the note remains editable. Share a window on a second display. Check hover alignment before and after resizing the workspace, try a custom control with no accessible children and deny Accessibility access. Verify region notes still work. Resume, close the source and verify the preview disappears. Cancel the picker and check that macOS no longer indicates sharing. The rest of the workspace should remain available.

## Native screenshots

After building the development app, run `bash desktop/macos/Screenshots/capture.sh` from the repository root on a Mac with a window server. The script starts a temporary local site on port 38471 and runs a separate screenshot build with an offline workspace. It saves PNGs of the Rexy window in `build/screenshots`. The App Window sample uses an AppKit dialog and fixture geometry. It does not exercise live sharing or Accessibility permissions. The desktop workflow keeps the screenshots as a private repository artifact for seven days.

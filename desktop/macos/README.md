# Rexy Desktop for macOS

This development build puts a real Rexy conversation beside a resizable workspace. It uses SwiftUI, AppKit, WebKit and the terminal’s Flight Deck palette.

## Run locally

Use macOS 14 or newer, Xcode 16.2 or newer, Rustup and Python 3. Run from the repository root on the desktop branch.

~~~sh
desktop/macos/build.sh
open build/Rexy.app
~~~

The script builds the Swift app, Rexy server, task checker and local Tree-sitter helper, generates a Dock icon from the chat avatar and signs the bundle locally. To run the Swift package in Xcode, open `desktop/macos/Package.swift`. Set `REXY_DESKTOP_SERVER` and `REXY_DESKTOP_HIGHLIGHT` to the absolute paths of the matching helpers in `build/Rexy.app/Contents/Helpers`.

## Try the workspace

1. Choose **Open Project Offline**, select a project and send “hello” with ⌘ Return. The offline provider replies “Received: hello”. Reopen the folder to recover sent messages. The folder button beside Projects opens another project.
2. Start a local development server separately. Enter its address in Browser and press Return. Press ⌘ T to open another page. Each browser has its own WebKit view, navigation history, address, viewport, zoom and annotation history. Links that request a new tab open beside the current one. Tabs in the same conversation share a temporary website data store.
3. Choose **Annotate**. Hover to highlight, click to select or drag to preview a move. The dashed outline marks the original position, the orange outline shows the proposed position. Drag a corner to resize or hold Option over another element to measure spacing. Choose **Preview** to try a temporary WebKit animation and **Reset** to cancel it. This leaves project files and inline styles intact. The ruler shows local computed styles and layout guides, with parent and first-child navigation. Use **Note** or Return to attach the selection. Use the floating palette for comments, rectangular regions and undo or redo.
4. Choose **Phone** or **Tablet** below the page to constrain the viewport to 375 or 620 points, limited by available width. The zoom menu changes WebKit page zoom. Attachments use CSS pixels. Changing zoom, resizing, navigating or exiting annotation mode clears live targets. Attached snapshots remain in the draft. Reselect after a dynamic layout change.
5. Collect several notes across tabs. Use a chip to revisit a target or edit a note. **Changes** lists the text, original geometry and proposed offsets before submission. Open a source tab from the list or remove a note. **Open Diff** displays a local unified diff with additions and deletions highlighted. Choose **Propose changes** to start a review.
6. In **Files**, browse the open folder or choose **Open File**. Files open in separate read-only tabs. Use the filename filter, breadcrumbs, symbol list, line jump, reload and wrap controls to inspect source. Symbol navigation recognizes common declaration patterns. Click a line number and Shift-click another to copy a range or attach the displayed excerpt with **Ask Rexy**. Narrow panes hide the folder list until you toggle it. The browser skips hidden entries and symlinks. The viewer reads regular UTF-8 files up to 1 MiB. Viewing a file or patch never attaches its contents to chat.
7. Choose **App Window** to bring a running Mac app into the workspace. See below for sharing permissions and controls.
8. Switch conversations and return. The app keeps tabs and drafts in memory for the open project. Drag the column dividers to resize or double-click to reset. Use the two-arrow control to expand the workspace or the sidebar control in chat to hide it. Closing a tab preserves its attached notes. Opening another project or quitting closes live tabs and clears unsent drafts.

### Conversations and controls

- Right-click projects and conversations to pin or organize them. The sidebar retains local copies of recent project paths, conversation titles and activity times. Archiving or hiding a chat changes that index. The server keeps its history. Renaming a conversation updates it on the server.
- Drag tabs to reorder them. Middle-click closes a tab. Desktop can restore up to 32 tabs per conversation, including project-relative paths and browser addresses without the query or fragment. Restored pages wait for **Open Address**. Window capture always requires a fresh selection. Manage restoration, site history, text size, browser defaults, file display and inspection options in **Settings**.
- The composer’s plus menu attaches file references or pastes a PNG for compatible ChatGPT or OpenAI models. The maximum is eight images totaling 3.75 MiB after encoding. Images you send become part of the conversation. Stop requests a pause at the next safe point. **Resume** continues paused work without submitting the draft.
- With a provider connected, **Ask Rexy for workspace actions** adds instructions to your message. A supported reply can offer buttons to open a URL or project file, search source, select a unique element, preview a move, reload the page or open review. Each button requires a click. No action can approve a diff. Source search returns up to 30 matching files and can miss dynamic or generated text.
- The footer shows recent input usage when reported by the provider. The Git menu opens existing worktrees offline or switches local branches after confirmation. Refresh status first. A pending proposal, changed file or untracked file blocks switching. Check the browser after the switch and reload the relevant page.
- Review mode persists for the conversation. Choose **New Plan Conversation** to start over in Plan.

## Connect a provider

Choose **Connect Provider** on the welcome screen or **Settings → Providers → Manage Connections**. The composer menu shows the active provider and model and lets you change models in a conversation.

- **ChatGPT** uses the system browser and Rexy’s default account. Choose **Use existing sign-in** if you already signed in through the terminal. Signing in updates Rexy’s shared credential vault. The account must have access to the models you want to use. Signing out here also affects the shared terminal account.
- **OpenAI** and **Anthropic** accept API keys. Optionally name a connection to keep separate keys. Choose **Test connection & load models** to check the key against the provider’s official model endpoint. API usage is billed separately. Choose a returned model and save. Desktop stores the key in this Mac’s Keychain and passes it to the private server in its environment. Uncheck **Use saved key** to replace it. **Forget key** removes the saved key. Close the active workspace to end an existing connection.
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

To inspect without screen sharing, expand **Inspect without sharing a window**. Start a sample and point at a control in another app. This separate Accessibility-only mode captures one role and a frame in screen coordinates.

## Review an annotation

1. Attach one or more notes, add any extra instructions in chat and choose **Propose changes** in the composer or in **Changes → Notes**. Inspect the exact outgoing request before submitting. Normal chat starts in Plan. Proposing switches that conversation to Review permanently. Start a new conversation to return to Plan.
2. With a configured provider, optionally choose a project file as a source hint. Rexy can read and search the project, ask about ambiguous targets and stage edits. A model reply alone cannot create an approval button. The diff must come from the server’s edit ledger.
3. To exercise the flow offline, open a project with an existing CSS file, drag a web element, attach that single move and choose **Propose changes**. Select the stylesheet and enter a selector such as `.headline`. The offline test provider reads its revision and proposes an appended CSS translate rule. This example does not infer a selector or compile arbitrary notes. Check that the selector only affects the intended elements and that the stylesheet is loaded.
4. **Changes → Proposals** shows the recorded edits, with pending ones first. Select an edit to see the complete diff, line numbers and digest prefix. Switch between Unified and Split. Use the bubble beside a line to attach a comment with the digest, line and excerpt. Comments enter the composer and leave the approval decision open. One proposal may cover several files. **Reject** leaves the files alone. **Approve & Apply** authorizes the displayed proposal as a unit. The ordinary local diff viewer remains read-only.
5. The ledger reports **Applied**, **Rejected**, **File changed** or **Check workspace**. For a changed base, inspect the current files and request a new proposal. For interrupted writes, inspect all affected files. If the decision response was lost, refresh the status before deciding again. Reopen the conversation to recover recent proposals. After application, reload the relevant preview and verify the result independently.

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
| ⌘ Option B / ⌘ Shift I | Toggle workspace / review notes |
| V / C / R | Select and move / comment / draw a region on the focused canvas |
| Arrow keys / Shift and arrows | Nudge a selection by 1 or 10 source units |
| ⌘ Z / ⌘ Shift Z | Undo / redo while the annotation canvas has focus |
| Return / Esc | Add note / cancel drag or exit annotation mode |
| ⌘ Return | Attach in the note editor or send in chat |

## Boundaries

- The desktop launches a private protocol 7 server over standard I/O. It uses `~/Library/Application Support/RexyDesktop/Sessions` with separate offline and configured histories. It leaves the terminal supervisor and its database alone. Session history belongs to Rust.
- Desktop requires **Plan** or **Review**. In Review the available tools are workspace list, read, search, edit, replace and apply_patch. Edits always require an operator decision. Shell commands and extension tools are unavailable. A failed connection requires reopening the project. The terminal’s default mode and protocol are unchanged.
- The web inspector reads main-frame geometry, computed styles and short text labels on explicit selection. Use a region for canvas content and frames. Attached web notes include the origin (scheme, host and port), tag or region, geometry and user note. They omit the route, credentials, query, fragment, page title, form values and page text by default. Check **Include this label** to share a selected label. Only sending submits attachments. The combined message must fit 4,096 UTF-8 bytes.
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

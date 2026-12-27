# Rexy Desktop for macOS

This development build puts a real Rexy conversation beside a resizable workspace. It uses SwiftUI, AppKit, WebKit and the terminal’s Flight Deck palette.

## Run locally

Use macOS 14 or newer, Xcode 16 or newer, Rustup and Python 3. Run from the repository root on the desktop branch.

~~~sh
desktop/macos/build.sh
open build/Rexy.app
~~~

The script compiles the Rust server from this checkout, builds the Swift package, bundles both executables and signs them locally. To work in Xcode, open `desktop/macos/Package.swift` and set the scheme’s `REXY_DESKTOP_SERVER` environment variable to the absolute path of `target/debug/rexy-server` from the same revision.

## Try the workspace

1. Choose **Open Project Offline**, select a project and send “hello” with ⌘ Return. The offline provider replies “Received: hello”. Reopen the folder to recover sent messages. The folder button beside Projects opens another project.
2. Start a local development server separately. Enter its address in Browser and press Return. Press ⌘ T to open another page. Each browser has its own WebKit view, navigation history, address, viewport, zoom and annotation history. Links that request a new tab open beside the current one. Tabs in the same conversation share a temporary website data store.
3. Choose **Annotate**. Hover to highlight, click to select or drag to preview a move. The dashed outline marks the original position, the orange outline shows the proposed position. No page elements or project files are changed. Use **Note** or Return to attach the selection. Use the floating palette for comments, rectangular regions and undo or redo.
4. Choose **Phone** or **Tablet** below the page to constrain the viewport to 375 or 620 points, limited by available width. The zoom menu changes WebKit page zoom. Attachments use CSS pixels. Changing zoom, resizing, navigating or exiting annotation mode clears live targets. Attached snapshots remain in the draft. Reselect after a dynamic layout change.
5. Collect several notes across tabs. Click a numbered pin or a composer chip to edit a note. **Changes** lists the text, original geometry and proposed offsets before submission. Open a source tab from the list or remove a note. **Open Diff** displays a local unified diff with additions and deletions highlighted. Plan mode keeps project edits and patch approval unavailable.
6. In **Files**, browse the open folder or choose **Open File**. Files open in separate read-only tabs. The browser skips hidden entries and symlinks. The viewer reads regular UTF-8 files up to 1 MiB. Viewing a file or patch never attaches its contents to chat.
7. In **App Window**, start a sample and point at a control in another app. Grant Accessibility access only if you want to use this feature. Inspect the role and frame, then choose **Add note**. Rexy takes no screenshots, changes no attributes and forwards no input. Signing a new build can require renewing access in System Settings.
8. Switch conversations and return. The app keeps tabs and drafts in memory for the open project. Use the two-arrow control to expand the workspace or the sidebar control in chat to hide it. Closing a tab preserves its attached notes. Opening another project or quitting closes live tabs and clears unsent drafts.

For a live model, choose **Open with Configured Provider**. This uses the server’s user-level configuration. Finder can have different environment variables from Terminal. If a provider needs shell credentials, run `build/Rexy.app/Contents/MacOS/RexyDesktop` from the configured shell. A configured provider can receive submitted messages and project context.

## Shortcuts

| Keys | Action |
| --- | --- |
| ⌘ N / ⌘ K | New conversation / search conversations |
| ⌘ T / ⌘ L | New browser tab / focus address |
| Control Tab / Control Shift Tab | Next / previous workspace tab |
| ⌘ Shift W / ⌘ Shift O | Close workspace tab / open file |
| ⌘ Option B / ⌘ Shift I | Toggle workspace / review notes |
| V / C / R | Select and move / comment / draw a region on the focused canvas |
| Arrow keys / Return / Esc | Nudge selection / add note / cancel drag or exit annotation mode |
| ⌘ Return | Attach in the note editor or send in chat |

## Boundaries

- The desktop launches a private protocol 7 server over standard I/O. It uses `~/Library/Application Support/RexyDesktop/Sessions` with separate offline and configured histories. It leaves the terminal supervisor and its database alone. Session history belongs to Rust.
- Desktop confirms **Plan** before admitting messages. A failed connection requires reopening the project. The terminal’s default mode and protocol are unchanged.
- The web inspector reads a tag and geometry from the main frame. Use a region for canvas content and frames. Attached web notes include the origin (scheme, host and port), tag or region, geometry and user note. They omit the route, credentials, query, fragment, page title, form values and page text. Only sending submits attachments. The combined message must fit 4,096 UTF-8 bytes.
- Shared terminal sessions, live window mirroring, automatic source matching and patch approval are future work. Review needs server enforcement before enabling edits.

## Verify

~~~sh
python3 desktop/macos/check-theme.py
cargo build --locked -p rexy-server
REXY_TEST_SERVER="$PWD/target/debug/rexy-server" swift test --package-path desktop/macos
~~~

The client tests also run on Linux. Without REXY_TEST_SERVER the server test skips. The macOS workflow builds the app and runs the same test against the bundled server. The test replays a message ID, reopens saved history and verifies that a direct edit request cannot write in Plan mode. Mac-only tests exercise tab lifetimes and hit testing in a real WebKit document.

For manual checks, annotate a link and verify the page stays put. Exit annotation mode and follow the link. Switch tabs during selection, close a tab with an attached note and verify the note remains editable. Try a second display, a custom control with no accessible children and denied Accessibility access. The rest of the workspace should remain available.

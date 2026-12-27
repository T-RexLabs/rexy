# Rexy Desktop for macOS

This development build opens a real Rexy conversation beside a WebKit browser, a read-only text viewer and a one-shot Mac accessibility inspector. It uses the Flight Deck palette.

## Run locally

Use macOS 14 or newer, Xcode 16 or newer, Rustup and Python 3. Run from the repository root.

```sh
desktop/macos/build.sh
open build/Rexy.app
```

The script compiles the Rust server from this checkout, builds the Swift package, bundles both executables and signs them locally. This is a development build. To work in Xcode, open `desktop/macos/Package.swift` and set the scheme's `REXY_DESKTOP_SERVER` environment variable to the absolute path of `target/debug/rexy-server` from the same revision.

1. Choose **Open Project Offline**, select a project and send `hello` with ⌘ Return. The offline provider replies `Received: hello`. Try `:list` to inspect the project. Reopen the folder to recover the conversation.
2. Start a development site separately. In **Browser**, enter its address, choose **Go**, then **Annotate**. Click for the element frame or drag for an orange source and a dashed destination. **Attach to chat** adds the tag, viewport, geometry and proposed offset as context alongside your note. The attachment is visible before sending. The preview does not rewrite the page.
3. **Files** reads a user-selected UTF-8 file up to 1 MiB locally. Viewing it does not attach it to the conversation.
4. **Mac app** samples the accessible control under the pointer once. Grant Accessibility access only if you want to use that feature. Start sampling and point at another window. Inspect the role and frame before attaching. The inspector does not take screenshots, change attributes or forward input. After signing a new build you might need to renew trust in System Settings.
5. For a live model, choose **Open with Configured Provider** and select the project. This uses the server's user-level configuration. Finder can have different environment variables from Terminal. If a provider needs shell credentials, launch `build/Rexy.app/Contents/MacOS/RexyDesktop` from the configured shell. A configured provider can receive submitted messages and project context.

## Boundaries

- The desktop launches a private protocol 7 server over standard I/O. It uses `~/Library/Application Support/RexyDesktop/Sessions` with separate offline and configured histories. It leaves the terminal supervisor and its database alone. Session history belongs to Rust. Unsent drafts live in memory while switching conversations in an open project.
- Desktop confirms **Plan** before admitting messages. Commands and project edits stay unavailable. A failed connection requires reopening the project. The terminal's default mode and protocol are unchanged.
- The web inspector draws a snapshot of geometry at selection time. Reselect after scrolling or dynamic layout changes. It reads no form values, screenshots, page text or URL parameters. The composer accepts one annotation at a time.
- Shared terminal sessions, multiple browser tabs, live window mirroring, source matching and patch approval are future work. Review needs server enforcement before enabling edits.

## Verify

```sh
python3 desktop/macos/check-theme.py
cargo build --locked -p rexy-server
REXY_TEST_SERVER="$PWD/target/debug/rexy-server" swift test --package-path desktop/macos
```

The client tests also run on Linux. Without `REXY_TEST_SERVER`, the server test skips. The macOS workflow builds the app and runs the same test against the bundled server. The test replays a message ID and reopens saved history. It also checks that a direct edit request with `preview: false` cannot create a file in Plan mode.

For a manual check, try selecting a link while annotating and confirm the page stays put. Switch off annotation and confirm the link works again. Try a second display, a custom control with no accessible children, and denied Accessibility access. The rest of the workspace should remain available.

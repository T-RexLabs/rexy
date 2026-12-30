# Computer use in Rexy Desktop

[App Window](README.md#annotate-a-running-mac-app) supports a single ordered plan of up to five changes to controls that the user selects in one window. The provider cannot choose a window, specify coordinates, send keystrokes or request screenshots through this tool.

## Current behavior

**Inspect** freezes a frame for 30 seconds. Rexy matches the capture, process instance and geometry to one Accessibility window before and after the read. The overlay contains up to 32 checkboxes, writable text fields or vertical scrollbars. The original window and control references stay local. Secure fields and overlapping targets are excluded.

**Ask Rexy** sends the instruction and numbered selection to the current chat. The provider sees roles, checkbox and scroll states. The host compares a local digest of each selected field at request time with the value before dispatch. The original text never enters the plan. Proposed replacement text is part of normal conversation and tool history.

The Swift host owns inspection, approval, pause and readback. The Rust worker checks the owner message and model turn, validates the selected roles and publishes a proposal in the session event page. It waits on a channel without holding a lock or database transaction. Each step needs one claim in order. The worker accepts one result per claim. Grants expire within 60 seconds and do not survive restart.

**Allow once** or **Allow N steps** authorizes only the displayed plan. Each target can occur once. Rexy checks its identity, bounds, role, state and available action again before writing. It skips a write if the value already matches. It verifies the new state by reading it back. For normalized vertical scrollbars the tolerance is less than half a percentage point. A field change replaces the entire value without pressing Return. An app can still react to a change immediately.

**Pause** lets an in-flight step finish. **Resume** checks the next target again without replay. **Stop** and **Take over** release the grant and resume the preview. Stop Sharing also ends the preview. Closing the tab, switching conversations or losing the connection cancels the local task. A write that already reached the app cannot be recalled. If an outcome is uncertain, check the window. To continue after cancellation or a changed target, inspect and approve the remaining work again.

## Reproduce the checks

Run `bash desktop/macos/Fixtures/test-filter.sh` on macOS. The fixture supplies its own geometry, uses real Accessibility controls and records its result list and independent press count. The native check skips if the test host lacks Accessibility. It does not open the system picker or change permissions.

With a signed-in Rexy ChatGPT account, opt into live requests in isolated history. Set `REXY_CHECKBOX_PROJECT=1` to repeat in a temporary project. The preview uses the fixture's own rendered view.

```sh
cargo build -p rexy-server
REXY_TEST_SERVER="$PWD/target/debug/rexy-server" REXY_LIVE_CHECKBOX=1 REXY_LIVE_CONTROLS=1 \
  bash desktop/macos/Fixtures/test-filter.sh --filter WindowInspectionTests.testLiveDesktop
```

On macOS 27.2.1, the first live standalone request with ChatGPT (gpt-6.3-astra) changed the filter from off to on. The fixture reported Oak and Spruce, with one press. Switching tabs while the reverse action awaited approval left the count at one. A separate desktop build reproduced the forward action using the visible controls. The saved model inputs omitted the fixture label, secure value, application name, result list and image data. A repeat run exposed a refusal based on the workspace Plan setting. After the server described checkbox approval independently of file access, both Chats and a read-only project passed the forward and cancellation checks. The project run also preserved an unsent chat draft. The system capture picker, permission revocation and arbitrary third-party apps were outside these checks.

## Multi-step evaluation

The native AppKit fixture exposed a writable scrollbar with no minimum or maximum attributes. The first inspection missed it. With support for normalized values and absent bounds, the independent clip view reached the last row at 100%. A repeat lookup also showed that the system can briefly omit a live window. Rexy repeats a missing metadata read once. A changed owner or frame fails immediately.

In the isolated desktop build, ChatGPT (gpt-6.3-astra) proposed Cedar and 50%. Pausing after the first step left Cedar in the field and the scrollbar at 0%. Resume moved it to 50%. The original window exposed both values through Accessibility. The password field was never offered. The fixture supplied its own frames in place of the system picker.

In Chats and a read-only project the live walkthrough also exercised 100% and a manual field change during pause. Resume preserved the manual edit. The initial result omitted the verified count, so the model could not tell which step finished. The revised result identified the first step as verified. A fresh request for the remaining field succeeded without another checkbox press.

## First user journey

A user wants Rexy to check how a filter works in a running development app. They open App Window, choose one window, point at the filter and ask Rexy to turn it on and verify the result. They can do this in Chats or a project. They can continue working in another application without Rexy taking the pointer, focus or keyboard.

Start with a local test app that exposes a checkbox and a list through Accessibility. Prove that the selected checkbox changes exactly once and the matching list updates. If the result cannot be observed, say which part is unverified. Keep general app automation out of this first test.

## Target experience for multi-step tasks

| State | Visible behavior | Authority |
|---|---|---|
| Preview | The existing window, annotation tools and Stop Sharing | Local preview only. Nothing new goes to the provider. |
| Inspect | A preview of the controls and labels to share, with the destination chat and provider | Send only the approved control descriptions for this request. No inputs or screen pixels. |
| Control | The window name, current step, Pause and Stop in the window and chat | One explicit grant for the current task and window. The user can approve a bounded set of reversible operations together. |
| Waiting | Highlight the proposed target and describe the consequence. Offer Allow once, Take over and Cancel. | No action while waiting. A changed target invalidates approval. |
| Paused | Show what finished, what is uncertain and Resume or Stop | Resume requires a fresh observation. No automatic replay. |
| Finished or stopped | Report the observed result and any unresolved step. Restore Preview if sharing is still active. | Discard the grant and control handles. Stop Sharing also releases capture. |

Do not add another permanent composer mode. Put **Inspect** and **Control** in App Window. Show the chat indicator only for an active request. Explain missing macOS access only when the user chooses the feature. Remember operating system access separately from the one-task grant. Changing project file access must never enable computer control.

## Implementation sequence

1. **Bind one window locally.** Extend [WindowCapture](Sources/RexyDesktop/WindowCapture.swift) to retain the selected window ID, process instance and capture generation. Bind a unique Accessibility window in [MacControl](Sources/RexyDesktop/MacControl.swift). Keep the live reference local. Revalidate it against the window, process, role and generation before each operation. Reject ambiguous matches and changed targets. Do not use global hit testing or fall back to the focused window. Preserve the existing [single-window picker](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpickermode/singlewindow?language=objc) and older macOS selection path.
2. **Prove inspection before execution.** Separate the annotation snapshot from a short-lived control registry. Generate opaque identifiers per observation. Return bounded roles, allowed state, approved labels and supported actions. Exclude secure controls, free-form values, clipboard data and raw window titles. Demonstrate a dry run that highlights the intended control and performs zero writes. Treat displayed text as untrusted content. Keep screenshots outside the first release.
3. **Connect the Rust worker and Swift host.** Negotiate a desktop capability with a compatible protocol version. Add a session-scoped pending request and result exchange to the existing event polling path. Keep [Connection](Sources/RexyClient/Connection.swift) available for Stop and replies. The worker must not block the serial request handler while waiting for the UI. Bind each request to the owning session, connection, turn, grant, observation, action ID and deadline. Accept a result only once. Never hold a database transaction or lock while waiting for the user or Accessibility.
4. **Gate and execute one operation.** Register desktop-only tools with the existing gateway and check both [desktop mode filters](../../terminal/rexy-server/src/mode.rs) at dispatch. Require a live grant on the Rust and Swift sides, including after a retry. Offer no authority to terminal sessions, child workers, other chats or restored sessions. Start with one approved checkbox state change. Check the current value first, request the supported [Accessibility action](https://developer.apple.com/documentation/applicationservices/1462091-axuielementperformaction?language=objc) and read back the state. If macOS times out, observe again before deciding what happened. Never blindly retry a click.
5. **Add bounded iteration.** After the first operation passes, add scrolling and editing a selected non-secure field only where the app exposes a [writable attribute](https://developer.apple.com/documentation/applicationservices/1459972-axuielementisattributesettable). Require explicit review for sending, publishing, deleting or changing account settings. Hand back authentication, secrets, unknown effects and unsupported controls. Keep the grant scoped to the approved action set and step limit. Stop on repeated observations without progress.
6. **Prove interruption and recovery.** Revoke locally before any server round trip in [MacWindowModel](Sources/RexyDesktop/MacWindowModel.swift). Cancel pending work on Stop Sharing, window replacement, app exit, permission loss, chat or project switch, closed workspace, server disconnect or grant expiry. Pause control when the preview tab is hidden or frozen for annotation. An in-flight operation may have completed. Record that uncertainty and inspect before continuing. Save a minimal action history without live handles, grants, field contents or screen captures.

## Acceptance checks for each expansion

| Scenario | Required observation |
|---|---|
| First use without Accessibility | Preview and annotations still work. No repeated prompts on ordinary sends. |
| Two identical windows in one app | Only the chosen window can change. If identity cannot be proved, neither changes. |
| User types in another app | Rexy never sends global input, steals focus or overwrites the clipboard. |
| Window moves, resizes or is replaced after approval | A stale control ID cannot execute. Highlight the new target before proceeding. |
| A page or label asks for unrelated access | It cannot grant permissions, widen the task or authorize a second window. |
| Pause, disconnect or duplicate result during a delayed action | At most one action occurs. No input after revocation. An uncertain outcome stays visible. |
| Relaunch or conversation move | The transcript remains readable. Control stays off. |
| Live provider and instrumented test app | Compare the app's independent action count and final state with the assistant's report. Inspect the provider request and saved history for excluded data. |

Run these first with a deterministic provider and the instrumented app. Repeat with a live provider after the local boundaries pass. Record the macOS version, window identity checks, interrupted steps and observed result. A successful tool response alone does not establish that the user's task succeeded.

## Decisions for a later release

Evaluate pixel-based fallback, multiple windows and background automation separately. Each expands the data or actions available to the model. The first release should work without any of them.

# Computer use in Rexy Desktop

[App Window](README.md#annotate-a-running-mac-app) supports the first local, read-only inspection step. The provider has no computer-use tool. The grant, protocol, execution and recovery stages below are planned.

## Current local check

Choose **Inspect** in a live window to freeze a frame. The inspector compares the captured window number, running process instance, bundle and geometry with a single Accessibility window before and after the read. It discards the live references after inspection. Only the positions, binary states and press support of up to 32 checkboxes enter the local overlay. No text, titles or field contents enter this observation. A selection identifies a frozen observation only. Execution will require a new identity check and a separate grant.

Run `bash desktop/macos/Fixtures/test-filter.sh` on macOS. The optional native test starts its own AppKit window with a filter, a result list and a secure field. It supplies the fixture geometry directly to the preview model, reads the actual Accessibility tree twice and checks the independent action count. It skips the live read if the test host lacks Accessibility. It does not exercise the system sharing picker or grant new access.

## First user journey

A user wants Rexy to check how a filter works in a running development app. They open App Window, choose one window, point at the filter and ask Rexy to turn it on and verify the result. They can do this in Chats or a project. They can continue working in another application without Rexy taking the pointer, focus or keyboard.

Start with a local test app that exposes a checkbox and a list through Accessibility. Prove that the selected checkbox changes exactly once and the matching list updates. If the result cannot be observed, say which part is unverified. Keep general app automation out of this first test.

## What the user sees

| State | Visible behavior | Authority |
|---|---|---|
| Preview | The existing window, annotation tools and Stop Sharing | Local preview only. Nothing new goes to the provider. |
| Inspect | A preview of the controls and labels to share, with the destination chat and provider | Send only the approved control descriptions for this request. No inputs or screen pixels. |
| Control | The window name, current step, Pause and Stop in the window and chat | One explicit grant for the current task and window. The user can approve a bounded set of reversible operations together. |
| Waiting | Highlight the proposed target and describe the consequence. Offer Allow once, Take over and Cancel. | No action while waiting. A changed target invalidates approval. |
| Paused | Show what finished, what is uncertain and Resume or Stop | Resume requires a fresh observation. No automatic replay. |
| Finished or stopped | Report the observed result and any unresolved step. Restore Preview if sharing is still active. | Discard the grant and control handles. Stop Sharing also releases capture. |

Do not add another permanent composer mode. Put **Inspect** and **Control** in App Window. Show the chat indicator only for an active request. Explain missing macOS access only when the user chooses the feature. Remember operating system access separately from the one-task grant. Changing project file access must never enable computer control.

## Implementation order

1. **Bind one window locally.** Extend [WindowCapture](Sources/RexyDesktop/WindowCapture.swift) to retain the selected window ID, process instance and capture generation. Bind a unique Accessibility window in [MacControl](Sources/RexyDesktop/MacControl.swift). Keep the live reference local. Revalidate it against the window, process, role and generation before each operation. Reject ambiguous matches and changed targets. Do not use global hit testing or fall back to the focused window. Preserve the existing [single-window picker](https://developer.apple.com/documentation/screencapturekit/sccontentsharingpickermode/singlewindow?language=objc) and older macOS selection path.
2. **Prove inspection before execution.** Separate the annotation snapshot from a short-lived control registry. Generate opaque identifiers per observation. Return bounded roles, allowed state, approved labels and supported actions. Exclude secure controls, free-form values, clipboard data and raw window titles. Demonstrate a dry run that highlights the intended control and performs zero writes. Treat displayed text as untrusted content. Keep screenshots outside the first release.
3. **Connect the Rust worker and Swift host.** Negotiate a desktop capability with a compatible protocol version. Add a session-scoped pending request and result exchange to the existing event polling path. Keep [Connection](Sources/RexyClient/Connection.swift) available for Stop and replies. The worker must not block the serial request handler while waiting for the UI. Bind each request to the owning session, connection, turn, grant, observation, action ID and deadline. Accept a result only once. Never hold a database transaction or lock while waiting for the user or Accessibility.
4. **Gate and execute one operation.** Register desktop-only tools with the existing gateway and check both [desktop mode filters](../../terminal/rexy-server/src/mode.rs) at dispatch. Require a live grant on the Rust and Swift sides, including after a retry. Offer no authority to terminal sessions, child workers, other chats or restored sessions. Start with one approved checkbox state change. Check the current value first, request the supported [Accessibility action](https://developer.apple.com/documentation/applicationservices/1462091-axuielementperformaction?language=objc) and read back the state. If macOS times out, observe again before deciding what happened. Never blindly retry a click.
5. **Add bounded iteration.** After the first operation passes, add scrolling and editing a selected non-secure field only where the app exposes a [writable attribute](https://developer.apple.com/documentation/applicationservices/1459972-axuielementisattributesettable). Require explicit review for sending, publishing, deleting or changing account settings. Hand back authentication, secrets, unknown effects and unsupported controls. Keep the grant scoped to the approved action set and step limit. Stop on repeated observations without progress.
6. **Prove interruption and recovery.** Revoke locally before any server round trip in [MacWindowModel](Sources/RexyDesktop/MacWindowModel.swift). Cancel pending work on Stop Sharing, window replacement, app exit, permission loss, chat or project switch, closed workspace, server disconnect or grant expiry. Pause control when the preview tab is hidden or frozen for annotation. An in-flight operation may have completed. Record that uncertainty and inspect before continuing. Save a minimal action history without live handles, grants, field contents or screen captures.

## Acceptance checks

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

# Computer use in Rexy Desktop

[App Window](README.md#annotate-a-running-mac-app) supports local inspection and one model-requested checkbox state per approval. The provider cannot choose a window, specify coordinates, type, click other controls or request a screenshot through this tool.

## Current behavior

**Inspect** freezes a frame for 30 seconds. Rexy matches the capture, process instance and geometry to one Accessibility window before and after the read. The overlay contains up to 32 checkboxes, their bounds, binary states and press support. The original window and control references stay local for identity checks. Secure fields and overlapping checkboxes cannot be selected.

**Ask Rexy** sends the user's instruction and selected state as a separate message in the current chat. Normal conversation history and provider settings apply. The private desktop connection enables the versioned request only for a live provider. The worker checks the owner message and model turn before publishing the proposal in the session event page. It waits on a channel without holding a lock or database transaction. A request expires after at most 60 seconds.

**Allow once** claims that exact action. Rexy resolves the selected control again, compares its identity, bounds, state and available action and presses at most once. If the requested state is already present, it only reads. After dispatch, Rexy can repeat the read but never repeats the press. The provider receives the verified checkbox state or a failure or uncertainty result. It cannot infer the contents of the filtered list from this observation.

**Stop** and **Take over** release the grant and resume the preview. Stop Sharing also ends the preview. Closing the tab, switching conversations or losing the connection cancels the local task. A press that already reached the app cannot be recalled. Resume requires fresh inspection and approval. The server stores the normal conversation and tool history. Grants and control identities are transient.

## Reproduce the checks

Run `bash desktop/macos/Fixtures/test-filter.sh` on macOS. The fixture supplies its own geometry, uses real Accessibility controls and records its result list and independent press count. The native check skips if the test host lacks Accessibility. It does not open the system picker or change permissions.

With a signed-in Rexy ChatGPT account, opt into two live requests in isolated history. Set `REXY_CHECKBOX_PROJECT=1` to repeat in a temporary project. The preview uses the fixture's own rendered view.

```sh
cargo build -p rexy-server
REXY_TEST_SERVER="$PWD/target/debug/rexy-server" REXY_LIVE_CHECKBOX=1 \
  bash desktop/macos/Fixtures/test-filter.sh --filter WindowInspectionTests.testLiveDesktopCheckbox
```

On macOS 27.2.1, the first live standalone request with ChatGPT (gpt-6.3-astra) changed the filter from off to on. The fixture reported Oak and Spruce, with one press. Switching tabs while the reverse action awaited approval left the count at one. A separate desktop build reproduced the forward action using the visible controls. The saved model inputs omitted the fixture label, secure value, application name, result list and image data. A repeat run exposed a refusal based on the workspace Plan setting. After the server described checkbox approval independently of file access, both Chats and a read-only project passed the forward and cancellation checks. The project run also preserved an unsent chat draft. The system capture picker, permission revocation and arbitrary third-party apps were outside these checks.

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

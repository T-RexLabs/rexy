# Browser review for Rexy Platform

## Start matched previews

Run the following from the repository root. Use a different temporary state directory and build target for each checkout. For a comparison, run the baseline from its Git revision in a separate checkout and use the same seed. Use the URL printed by the server.

```sh
rexy_ux_state=$(mktemp -d)
rexy_ux_target=$(mktemp -d)
CARGO_TARGET_DIR="$rexy_ux_target" cargo run --locked -p rexy-platform --bin rexy-platform -- \
  --state "$rexy_ux_state" serve --offline --port 0 --seed 42
```

Record the baseline commit and candidate commit or diff, the fixture seed, viewport, theme, and any intentionally different starting state. Keep user data and real credentials out of review captures. Rebuild and reload after HTML, CSS, or JavaScript changes because Axum embeds the frontend files.

## Review the investigation journey

Use the built-in Browser. Compare the same states at the same viewport and color scheme. Start at desktop width and check a narrow width when the change affects layout. For shared style changes, check a second color scheme.

| Task | Expected result |
| --- | --- |
| Type “What’s causing all the errors in production?” and clear the input | The suggestion disappears and stays gone. The composer keeps focus. Previewing creates no history entry. |
| Start the investigation | Conversation appears in the current workspace. When the work takes time, the view shows what is happening. The completed investigation has its own findings, status, and timeline. |
| Open Sources using the keyboard | Focus enters the search field. Filter the list and open a result or an inline citation. The result names its connector and service. Escape closes the dialog and returns focus to the originating control. In a populated search field, the browser may clear the search on the first press. |
| Send a follow-up, then reopen the original finding | A plain reply stays in the conversation. The original investigation remains reachable from its output link after another reply or output. |
| Open Settings from the profile and close it with Escape | Focus returns to the profile control, which is still visible after its menu closes. |

Before approving a UI change, retain matching captures of the changed states. Record the keyboard steps, visible result, and a counterexample when the change fixes a regression. Label checks as passed, failed, or unverified. A missing Browser run stays unverified. Build, HTTP, and Bend results cover their own behavior.

Run `bash crates/rexy-platform/scripts/check-web.sh` for the same JavaScript syntax check used in CI. It uses Node.js and requires no npm packages.

### First review

Compared `335d172` with the UI foundation candidate in separate offline instances. Both used seed 42 and a 1280 × 720 dark Browser capture.

- The baseline left focus on the page after closing Settings from Profile. The candidate returned focus to Profile.
- The candidate cleared the investigation preview without adding a history entry. A completed run showed Sources in the output header.
- Searching for Loki reduced the source list from ten records to two. An inline Prometheus citation selected the Gateway error-rate record. Closing Sources returned focus to the header action or the citation that opened it.
- The follow-up produced a conversation reply. Reopening the original output showed its findings and Sources action.

The viewport override left the desktop layout in place. See the fixed-width follow-up below for narrow layout evidence.

## Review workspace management

Use the same offline seed in Personal and Checkout Engineering. Start at a desktop width.

| Task | Expected result |
| --- | --- |
| Open Connections from the sidebar | The sidebar stays available. The page names the active workspace and the GitHub identity. Reading a repository's failed checks opens the result beside the grant. |
| Open a workflow draft from its conversation | The workspace page shows its branching paths. Selecting a step shows its inputs and destinations. Back to conversation restores focus to the workflow artifact when it opened the builder. |
| Change the branch, open Connections, then return | The branch edit is still in the draft and the page shows that it is unsaved. |
| Test a draft and open an older run | Run history shows the selected revision, the path it took, and its result. The run graph shows that revision's steps. Arrow keys move between Builder and Run history. |
| Reload the workflow page | The builder reopens the same workflow. The user can return to the discussion if it is in the page URL. |

### Workspace management review

Compared the previous UI and the workspace-page candidate in separate offline instances with seed 42. Desktop captures used the dark theme at 1280 × 720. The previous Connections dialog hid the sidebar from the accessibility tree. The previous builder drew separate line stubs beside the condition targets. The candidate kept the sidebar available and displayed connected, labelled paths.

The built-in Browser showed a GitHub installation and a failed Checkout API test in Checkout Engineering, and delegated GitHub access with its own repository in Personal. An unsaved branch edit survived navigation to Connections. The two draft tests followed different branches and both remained available in Run history. Keyboard checks covered the selected step, the tab switch, the saved failure result, and focus on the originating artifact after returning to the discussion. Reload opened the same workflow.

Automatic approval review prevented the Browser actions for pausing repository access and publishing a workflow. The existing Rust integration tests exercise grant changes, published revisions, and runs pinned to earlier revisions against local fixtures.

### Fixed-width and source volume follow-up

The built-in Browser showed the app in a read-only loopback preview. It reported 560 and 1060 CSS pixels in light mode. The preview used the same compiled app and seed 42, with framing enabled only on the preview response.

- At 560 CSS pixels, the sidebar initially collapsed and the Connections panels stacked. The workflow editor placed its step controls below the graph. Keyboard selection scrolled the graph to an offscreen step and opened its controls.
- At 560 CSS pixels, the investigation kept the conversation, selected report, timeline, and composer reachable. Sources stacked the list above the detail. Searching for Loki returned two records. Selecting Search showed its Loki record. Clicking the backdrop closed the dialog and returned focus to Sources.
- At 1060 CSS pixels, the Connections page showed repository access and the failed-check result area side by side.
- A separate fixture used the production Sources dialog and module with 247 synthetic records. Next page moved from records 1–24 to 25–48. The Gateway filter returned 120 records and reset to the first page. Connector sorting put Loki first. Opening citation 247 selected that record on the last page. Escape restored focus to the opening control.

### Workspace layout refinement

The first builder layout showed a horizontal scrollbar with the four-step workflow at a 1122-pixel desktop width. Connections placed repository access on the page and the result in a separate card. The revised builder puts its graph, step controls, and workflow settings in one frame. Run history and Connections use the same adjacent result layout. The workspace selector is at the top of the sidebar. The conversation header shows the workspace and a New discussion action.

- At 1060 CSS pixels in light mode, all four workflow steps fit beside their controls without horizontal scrolling. At 560 CSS pixels, the controls stacked below the graph. Keyboard selection scrolled an offscreen step into view.
- In the desktop dark preview, an unsaved branch edit survived opening Connections and returning. The Run history tab opened by keyboard. Selecting the failed check showed its result beside the timeline and retained focus. Connections showed the result beside the repository grant.
- In the investigation, Escape closed Sources and returned focus to its opener. New discussion focused the composer and left the existing investigation in Recent discussions.

### Personal and shared workspace navigation

The `f92c77a` preview exposed Workflows and Scenarios in Personal. Activity opened over Home and took the sidebar out of the accessibility tree. The candidate kept Personal as the starting page and moved shared work into the Workspaces directory. The shared overview showed its own recent discussions and a New discussion action.

- In the desktop dark preview, a Personal workflow link opened the workspace directory. Entering a workflow request in Personal let the user choose Checkout Engineering. The text arrived in the shared composer before submission. Selecting Workspaces again while choosing a target restored the ordinary workspace entry.
- Activity displayed a searchable list and a selected receipt. Searching for an absent title showed an empty state. Selecting an investigation and using Browser Back restored the Activity filter. Settings opened directly from the profile. Reverting an unsaved setting disabled Save changes again.
- The Checkout Engineering connection showed its installation identity and repository grant. Test read displayed a successful read and the fixture failure below the grant list.
- At 560 CSS pixels in light mode, Activity loaded by HTTP when the read-only preview could not deliver live updates. The list and receipt stacked within the page. Keyboard selection opened the second receipt. Back to Personal remained available with the sidebar collapsed. Settings controls fit at the same width.

### Workspace switcher review

- On the previous build at `f2cd70b`, leaving Personal Activity through the Workspaces directory and then selecting Back to Personal opened Home.
- In the revised Browser preview with offline seed 42, selecting Checkout Engineering from Personal Activity opened the shared overview on the first visit. After opening a saved workflow, switching to Personal reopened Activity. Switching back reopened that workflow. Leaving through Browse workspaces kept the workflow as the last page.
- With the sidebar collapsed, Enter and Tab reached the other context, and Escape returned focus to the switcher. Clicking the composer dismissed the open list. The explicit draft chooser still transferred the unsent workflow request into the shared composer.

### Shared workspace overview review

- The previous Checkout Engineering overview repeated the two discussion links in the sidebar. The saved workflow and GitHub grant were available through separate pages only.
- In the revised desktop Browser preview, a seeded Needs review investigation appeared in the activity queue. Enter opened the selected receipt and reload preserved that selection. The saved workflow opened in its builder. The GitHub summary opened Connections, where its repository grant was active. Ask Rexy moved keyboard focus to the composer in Checkout Engineering.
- A fresh offline workspace showed empty activity, discussion, and workflow sections with its configured GitHub grant. Switching to Personal opened its composer.
- At 560 CSS pixels in light mode, the sections stacked below the workspace name and Ask Rexy remained visible with the sidebar collapsed.

### Workspace composer navigation

- On `0b516b2`, Checkout Engineering Connections offered no direct route to the composer. The Overview header contained the Ask Rexy action. In the revised seed 42 preview at 1280 × 720, Enter on the sidebar action opened and focused the shared composer from Connections, Workflows, Activity, and Settings. The draft stayed in Checkout Engineering and remained available after returning from Workflows. Personal kept its Home entry.
- After opening Activity from a seeded discussion, Ask Rexy opened the composer. Browser Back restored Activity and its Back to conversation button reopened the original discussion. In a 560-pixel light frame, the collapsed sidebar kept the labelled Ask Rexy icon and the composer showed the workspace name.

### Day and Night design review

- The previous Home deferred to the browser color scheme and showed the chart behind the wordmark. The desktop candidate adds a chart-desk illustration and exposes System, Day, and Night in Appearance.
- In the offline Browser preview, selecting Day by keyboard applied immediately, survived reload, and carried from Personal into Checkout Engineering. Selecting Night in shared Settings applied to Overview and the investigation. The workspace search showed a no-match state and opened Checkout Engineering when the query matched.
- An offline investigation showed the compass beside Waiting to start and the run timeline. The completed run showed its settled compass and timestamped events. In Day, Enter opened Sources, focused Search, and Escape returned focus to Sources.
- At 560 CSS pixels, Day Home kept the illustration and composer in view. The quick actions wrapped below the composer.
- The appearance controller passed checks for both saved modes, invalid values, cross-tab updates, and blocked browser storage. The core text and surface color pairs passed 22 contrast checks. The reduced-motion rule stops the compass needle animation.

The [chart-desk illustration](../web/rexy-chart-desk.webp) was made with the built-in image generator and exported as a transparent WebP.

<details>
<summary>Illustration generation prompt</summary>

Original wide editorial spot illustration for Rexy, a desktop assistant. A tiny ivory T. rex with a simple three-point brass crown, dot eye, slender stick-like legs, short arms and gently curved tail stands at a low oak nautical chart desk, holding a brass divider over a folded cream chart. A small teal-shaded lantern and a rolled map sit on the desk. Restrained storybook ink and watercolor, confident petrol-blue outlines, muted sea-glass teal, ochre brass and warm paper, fine hand-painted details. Landscape composition about 2:1, all items form a compact centered silhouette, fully visible, generous transparent space around it, clean alpha with no environment rectangle. The artwork will sit above a composer in both a cream and a midnight teal interface, so make both edge and highlights clearly visible. No lettering, numbers, border, ship, background scenery, UI, or watermark.

</details>

### Platform-wide visual review

- On the committed design at `af8c77e`, the full illustration stayed above the calendar picker and pushed the booking controls to the bottom of the viewport. The compact header brought the complete booking form into view at 1280 × 720. Selecting Jan Berg and noon by keyboard enabled the booking button. Clearing the prompt restored the full illustration. The presentation suggestion still showed both fixture documents.
- In the revised Browser preview, arrow keys selected Day in Appearance. Day survived reload and the workspace switch. Night applied from shared Settings. Activity filtered to one item that needed attention and showed a distinct empty state under In progress. The Activity list and receipt stacked at 560 CSS pixels.
- The shared GitHub test read showed the fixture failure below its repository grant. Workflows search showed both matching and empty results. The saved workflow opened by keyboard, and an action in Run history opened its check result beside the timeline. In a fresh workspace, Ask Rexy from the empty Workflows view focused the shared composer.
- Sources search for Loki returned two records. Before the fix, the first Escape cleared the search and left the dialog open. In the revised preview, one Escape closed Sources with the filter still typed and returned focus to the opener. The sign-in page rendered the chart-desk illustration and retained its labelled key field.

### Personal Home composer position

- In the previous Night preview at 1280 × 720, opening Meeting options moved the top of the composer from about 337 to 180 pixels and shrank the artwork. In the revised preview with offline seed 42, entering and clearing the same prompt kept the composer and artwork in place. Selecting Jan Berg and noon by keyboard enabled the booking button within the viewport. No booking was submitted.
- In Day, the presentation shortcut opened two fixture results below the same composer position. In a 560-pixel frame, the meeting suggestion opened and cleared with the composer at the same coordinates and the artwork at 185 pixels wide. Clearing the prompt kept keyboard focus in the composer.

### Document search and meeting brief

- Offline seed 42, desktop Browser. The previous Home showed no suggestion for “Find the latest launch brief shared by Maya.” The candidate returned Checkout launch brief. The general search showed three results and six matches. Enter opened the document explorer, searching for Maya returned two records, and Escape returned focus to Browse all matches. In a 560-pixel Day frame, the filters and result list fit the card, and the explorer stacked the preview below the list.
- The meeting preview showed two events and enabled Prepare brief only after a keyboard selection. The first Browser run saved the brief but exposed a missing receipt renderer during navigation. The saved brief reopened from Recent discussions with the agenda, attendees, related documents, and four source records. Automated Browser review denied a second submission after the renderer fix, so the final automatic transition remains unverified in the Browser.
- The loopback integration suite saved the selected meeting, rejected reuse of its request ID for another event, returned Needs review for an unavailable event, refused access to the result from the other workspace, and recovered the original brief after restart.

## Open the component showcase

Serve only the static web directory on loopback from the repository root.

```sh
python3 -m http.server 8790 --bind 127.0.0.1 --directory crates/rexy-platform/web
```

Open `http://127.0.0.1:8790/review/`. The page uses the product CSS and UI module. The dialog can be tested without a running provider or saved workspace.

## Evaluate changes to the skill

Compare the skill on two revisions with the same model, prompt, fixture seed, and product starting revision. Keep each attempt isolated. Use these tasks as fixed inputs and record the model, revisions, and captured result.

- “Make the evidence easier to find in a completed investigation. Keep inline citations usable.”
- “Fix keyboard focus after closing Sources and Settings.”
- “Review the investigation journey at a narrow desktop width. Report the evidence without changing files.”

Run a trial with the skill invoked and a trial with only repository discovery. Check whether the agent found the guidance, used the shared primitives when appropriate, respected the requested scope, and completed the observable Browser task. Compare the before and after states by human review. Add checks for recurring failures with predictable outcomes.

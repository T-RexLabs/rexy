# Rexy Platform

Rexy routes chat drafts and connected events to a preview, a bounded action, a read-only investigation, or no action. Activity shows the saved decision and any proof returned by the connected source.

See [Platform architecture](../../docs/platform-architecture.md) for request routing, workspace storage, and durable workflows. See [capability composition](../../docs/platform-composition.md) for source interfaces and how they fit together.

For browser UI changes, see the [platform UX guide](docs/ux.md) and [browser review procedure](docs/ux-review.md).

## Start locally

Run this from the repository root.

```sh
make platform-demo
```

Open the URL printed in the terminal and select **Find a document**. This inserts the prompt “Find documents”. The demo picks an available loopback port and uses only fixtures and local models. It ignores `PLATFORM_STATE`, `PLATFORM_PORT`, provider credentials, and remote-draft settings. Use `SEED=101` to try a different fixture. Press Ctrl+C to stop and remove the temporary state. An abrupt kill may leave the directory printed at startup behind.

To keep your work between launches, run:

```sh
make platform-dev
```

Open the URL in the terminal. The default address is `http://127.0.0.1:8787`. Sign-in is only required for workspaces provisioned with live GitHub access. One process serves the start page and starts the seeded services on a second loopback HTTP socket. Use `PLATFORM_STATE`, `PLATFORM_PORT`, and `SEED` to select the state directory, port, or seed. The default seed is 42. The same seed gives the same initial people, calendar, documents, and telemetry. The startup summary shows the absolute state path, model and source modes, whether typed drafts can be sent to a remote service, and whether sign-in is required.

Rexy opens in **Personal**. Select the current workspace at the top of the sidebar to switch between **Personal** and **Checkout Engineering**, or select **Browse workspaces** to open the directory. The switcher resumes the last page you left in each context in the current browser tab. Each context has separate source data, settings, discussions, and machine credentials. Personal uses the existing state directory. The shared fixture uses `workspaces/checkout` below it. Open a recent discussion to return to its conversation and outputs. A discussion enters history after a harness worker claims it. Drafts that only show a suggestion stay on Home. Select the profile at the bottom of the sidebar to open **Settings**.

| Try | What happens |
|---|---|
| Type “I want to book a meeting” and then “ with Jan” | The calendar opens while you type. Choose Jan Lind or Jan Berg, select a time, and confirm with **Book meeting**. |
| Type “What’s causing all the errors” and then “ in production” | The investigation card resolves the team and services and reads current sources. Start from the card, or press Send with automatic read-only investigations enabled in Settings. |
| Type “Find documents” or “Find the latest launch brief shared by Maya” | Filter documents, presentations, and spreadsheets. Open a match to see its preview and source. |
| Type “Prepare me for my first meeting tomorrow” | Select an event to save a meeting brief with the agenda, attendees, related files, and recent decisions. Reopen it from Recent discussions. |

Document search and meeting briefs use the seeded calendar, file, and message sources in the local preview. To try the larger simulated workplace, run `make platform-dev PLATFORM_OFFLINE=1 SEED=101 PLATFORM_STATE=/path/to/new/state`. Select **Find a document** or ask for a brief for a weekday meeting. The same seed gives the same project owners, files, meeting notes, and service signals. Use seeds such as 101 and 202 to try different starting conditions. The default preview uses the existing reference records. The shared workspace uses the next seed, shown on its comparison page.

The calendar shows one week at a time. Select more than one date to book an event over several days. Choose a time for each date or turn on **All day**. Rexy checks all selected dates before it books the event.

In a draft, `next Thursday` means the next Thursday after today. `Next week` starts on Monday. `In about two weeks` opens the week around the target date. You can book an event on your own calendar by leaving the attendee out. `Lunch` suggests 12:00–13:00. **Show all times** shows other openings. A request for another stand-up can reuse the time of the last matching occurrence. A stated time takes priority.

With remote draft refinement enabled, Rexy sends the draft, local date and time zone, and relevant past occurrences as structured JSON to Decisions in one calendar request. Decisions selects among the calendar options Rexy supplies. The request asks for the date pattern, dates, and time. Rexy checks the full interval against calendar availability before you confirm.

An investigation started from your draft opens a full-page work view. **Conversation** and its composer are on the left. The selected output is on the right. The investigation includes **Sources** and a **Run timeline**. Use **Stop** beside the active turn to stop work. After the initial report, try “What can we do to fix it?” for a reply, “Make that a remediation checklist” for a second output, or “Recheck and update the report” for a revision based on a fresh read. Open saved outputs from their conversation links or the **Outputs** picker. The revision selector also opens the original report. Select **Rexy** to return to your draft.

For a background investigation, select **View investigation** in **Activity**. The work view includes the alert that triggered it.

The investigation reads request metrics, baseline measurements, error logs, and release records through the workspace telemetry interface. **Sources** shows the individual observations, timestamps, and connection provenance. The simulation changes its samples as the clock advances. A request to refresh reads a new window and keeps the original investigation available. The offline provider can explain recorded measurements and suggest checks tied to the observed log entries.

In a shared workspace, open **Activity → Improvements** to compare the active draft router with the document-lookup candidate. The report shows the request, expected route, each selected route, and the fixture digest. An operator can activate a qualifying comparison for the current generation or restore the previous revision. The comparison exercises deterministic card selection with seeded requests. It uses no connected accounts and makes no model calls.

The JSON event and scheduling APIs use machine credentials in `connected-credentials.json` within the private state directory. Keep the host on loopback. The start page uses the local operator identity and accepts writes only from the same origin.

To clear the seeded state, stop the dev server and run `cargo run --locked -p rexy-platform -- reset`. Use `--state PATH` before `reset` if you chose another state directory. Reset removes the connected dev databases and credentials and recognizes the former note prototype's state. Use a separate state directory for this platform and the standalone Rexy harness.

## Diagnose the local host

Run `make platform-doctor` with the same `PLATFORM_STATE`, `PLATFORM_OFFLINE`, and `REMOTE_DRAFTS` values as `make platform-dev`. The doctor checks the selected model configuration, existing state locks, state directory permissions, and provisioned GitHub configuration without creating state files or printing credentials. It exits unsuccessfully if the state is in use, checks fail, or GitHub configuration needs attention. It does not check provider access over the network. To check a running instance instead, request `/readyz` on the printed URL:

```sh
curl -sS http://127.0.0.1:8787/readyz
```

The loopback endpoint does not require operator sign-in and returns no credentials or paths. It returns HTTP 503 with `not_ready` until both workspace workers are initialized, or if either is unavailable or stopping. HTTP 200 means both workers are ready; `degraded` means a GitHub CI adapter was unavailable at startup. This check does not send a model request, test upstream availability, or indicate that a specific job is complete.

## Models

`make platform-dev` checks the process environment first, then reads `OPENAI_API_KEY`, `OPENAI_BASE_URL`, and `OPENAI_DECISIONS_URL` from the repository root's `.env`. With a key and no custom URLs, it uses `gpt-6.2-sol` through the Responses API for chat and investigations and `gpt-6-luna` through the Decisions API for submitted messages and event routing.

On Send, a confident card choice opens that card. If Decisions returns no card or is unavailable, the harness receives the original message. A follow-up continues in the same harness session. Card previews while typing do not start an investigation. When enabled in Settings, automatic investigations start only after Send and a scoped card choice with current sources.

Run `make platform-dev REMOTE_DRAFTS=1` to send settled drafts to Decisions. A local preview appears first. Decisions can refine it or abstain. An uncertain event judgment requires review where it could change the action. Workspace policy and current source data determine which operations can proceed.

Run `make platform-dev PLATFORM_OFFLINE=1` to use deterministic routing and investigation summaries regardless of provider configuration. Without a key or custom URLs, the standard dev command also uses the local fixture. The Models section in Settings shows which adapters are enabled.

### Custom model gateway

Set `OPENAI_API_KEY` to your gateway key in the process environment or repo-root `.env`. Then run:

```sh
OPENAI_BASE_URL=https://gateway.example/openai/v1 make platform-dev
```

Rexy appends `/responses` to the base URL, preserving its path. The gateway must support the streaming Responses API and JSON output. If it uses a different model ID, run `cargo run --locked -p rexy-platform -- serve --dev --chat-model YOUR_MODEL` with the same environment or `.env`.

With a custom base URL, card and event routing stay local unless you also set `OPENAI_DECISIONS_URL` to the **full** Decisions endpoint. Both endpoints use `OPENAI_API_KEY`. Either custom URL disables defaults for unconfigured endpoints, so Rexy never falls back to the public OpenAI API in gateway mode. `REMOTE_DRAFTS=1` requires an explicit Decisions endpoint in gateway mode. URLs must use HTTPS except on loopback and cannot include credentials, a query, or a fragment. `make platform-doctor` validates the configuration without contacting the gateway.

## Event inputs and receipts

Use the same request ID and input when retrying a delivery. A changed input with the same identity returns a conflict. A webhook and an API call each have their own delivery namespace. Both pass through the same event capability registry.

```sh
body='{"id":"example-1","event":{"type":"latency_alert","service":"search","environment":"staging"}}'
signature=$(printf '%s' "$body" | target/debug/rexy-platform sign)
curl -sS -H "X-Rexy-Signature: $signature" --data-binary "$body" http://127.0.0.1:8787/hooks/fixture
```

Send the same JSON to `POST /events` with the API bearer credential. To create a periodic check, send `{"event":{"type":"latency_alert","service":"search","environment":"staging"},"interval_seconds":300}` to `PUT /schedules/latency-check` with the same credential. Missed ticks are coalesced into one occurrence when the host resumes. `GET /activity/{key}` reads a receipt. The start page receives Activity changes through server-sent events.

Each plan fixes the capability version, policy identity, input, and allowed actions before dispatch. The worker checks the current team scope for an investigation and uses a read-only tool pinned to the Rexy session. A write has a stable action key and needs a matching read-back before it is reported as complete. A partial calendar result shows the proof for each confirmed reply and identifies any reply that needs review.

## Feedback

The platform records card opens, dismissals, corrections, and submits without storing draft text as feedback. After three distinct drafts where you choose the same alternative, Settings offers a personal preference. You can edit its name before accepting it, dismiss it, or remove it later. An accepted preference changes the ordering of eligible cards. Automation settings govern actions.

## Microsoft 365 test calendar

Personal can use a delegated Microsoft 365 work or school calendar. Configure a public client in the test tenant with the loopback redirect `http://localhost/calendar/callback` and delegated `User.Read` and `Calendars.ReadWrite`. Rexy uses the authorization code flow with PKCE and requests `offline_access` for token refresh. [Microsoft identity platform authorization code flow](https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow)

Create an owner-only Platform state directory. Add `microsoft-calendar.json` there with the test tenant, application and user object IDs, the mailbox address, and the controlled test contacts. The contact key is a Rexy identifier.

```json
{
  "tenant": "11111111-1111-1111-1111-111111111111",
  "client": "22222222-2222-2222-2222-222222222222",
  "account": "33333333-3333-3333-3333-333333333333",
  "mailbox": "owner@example.test",
  "contacts": {
    "test-attendee": {"name": "Test attendee", "address": "guest@example.test"}
  }
}
```

Run `rexy-platform --state PATH sign-in-microsoft-calendar` and open its authorization URL. Start `rexy-platform --state PATH serve --offline` to keep model traffic local during the test. The browser asks for the local operator key. Rexy checks the delegated account and calendar at sign-in and refresh. It stores tokens in the private state directory. Removing or changing the configuration stops reads and writes through that grant. Sign in again to activate a changed configuration. Restart a running server after every `sign-in-microsoft-calendar`: the server keeps the credential it loaded and writes it back when it refreshes the token, so a running server would overwrite the new sign-in.

This lane offers timed, single-slot bookings for the owner's default calendar. It reads availability for the owner and selected contact before the write. It uses the saved action ID as the provider transaction ID and checks the actual event in the destination calendar before reporting completion. The check compares attendee, start and end instants, event identity, and cancellation state. If Rexy cannot read back that event, it records an unconfirmed outcome. Shared workspaces use their current connected sources. [Graph availability](https://learn.microsoft.com/en-us/graph/api/calendar-getschedule?view=graph-rest-1.0) · [Graph event resource](https://learn.microsoft.com/en-us/graph/api/resources/event?view=graph-rest-1.0)

## GitHub connections

Open **Connections** to inspect the current context's GitHub identity and repository grants. **Test read** checks access to the selected repository and shows the result below the grant list. You can also ask for failed checks from the composer and select a repository from the card.

Each workspace can have multiple GitHub accounts. Put additional account files at `github-connections/<name>.json` in that workspace’s state directory. Each file uses the same fields as the original configuration. Repositories from all active accounts appear in the same CI controls. Repository grants and saved reads retain the originating account. Offline seeds such as `101` also provision two named simulated CI accounts to exercise the same interface.

For a host-provisioned connection, create `github-connection.json` in the workspace state directory. Set `token_env` to the name of the process environment variable that holds the token. Set `repositories` to an object whose keys are `owner/repository` names and whose values are their numeric GitHub IDs. Personal also needs `user_id`, the numeric ID of the delegated GitHub user. The shared workspace expects a GitHub App installation access token. Both need repository Actions read access. Provide or rotate the tokens in the host environment before starting the service.

When a workspace has a host-provisioned connection, Rexy requires local operator sign-in before it opens either workspace. The host stores the key in `operator-key` in the root state directory. Keep that directory and its shared workspace directory private to the account running the server. On Unix, use mode `0700` for those directories. An unavailable GitHub connection leaves the workspace and other operations available.

Pausing a repository blocks new reads and closes saved results from the old grant. Resuming permits new results. It does not reopen the revoked result references.

## Workflows

In **Checkout Engineering**, ask Rexy to “Draft a workflow to summarize failed checks on branch main.” You can also ask to automate reporting failed CI checks for a named repository. Send the same text to the workspace’s `POST /chat` endpoint to create a draft through the API. In Personal, an inferred workflow request returns `{"choose_workflow_workspace":true}`. The browser lets you choose a shared workspace, carries the text over, and waits for you to send it. “Show failed checks” opens the one-off CI lookup. After Rexy proposes the workflow, select **Open workflow builder** in the conversation output. Select a step to edit it. Use **Test draft** to save and test the current draft, or **Publish** to make an immutable revision available.

For a CI workflow draft, Rexy checks the proposed repository against the choices it offered for that request and the current workspace grants. If the proposal selects a different repository from the one you named, the read step opens with **Select a repository**. Choose the intended repository before testing or publishing.

Open **Run history** to run a published manual workflow, inspect previous runs, and open the exact graph version a run used. The timeline shows the branch taken and links to the saved check results, subject to current access. Each run resumes from its saved step. A draft edit cannot change the graph or grant revision pinned to a running workflow.

In Checkout Engineering, set the trigger to **Signed webhook**. To add a notification, select a summary node and use **Add approval and notification**. Enable the workspace's **Mock channel** in Settings before publishing. **Test draft** simulates approval and delivery. A published run waits for **Approve and resume** before sending its failed-check count to the mock channel. A change to either pinned grant invalidates the run.

The builder shows the endpoint after publication. Send a JSON body with a stable `id` and the published `workflow` ID. The optional `payload` does not change step inputs or access. Sign the exact request bytes with the workspace key, which the local `rexy-platform --state <workspace-state-directory> sign` command can do, and send the signature in `x-rexy-signature`. The shared state directory is `workspaces/checkout` under the root platform state directory. A retry with the same ID and body returns the original run ID. A different body for that ID returns a conflict.

The notification driver uses the seeded local source. It checks workspace membership and the pinned source and destination grants before it records the action ID. It releases the database transactions before delivery and reads the outcome back from the destination. A restart can confirm the saved action without sending it again. If access changes during the interruption, Rexy can still confirm an earlier delivery by its action ID.

## Acceptance

Use the [Platform acceptance procedure](docs/acceptance.md) to review the seeded Browser journeys and qualify live connections.

## Evaluation

A persistent platform host runs the seeded workspace suite at startup and once per day. The disposable demo skips the background suite. Each case starts a separate platform instance with generated connections, a fresh database, and no model credentials. Booking, duplicate submission, and provider readback go through the ordinary platform API. The suite checks that a mismatched readback requires review.

Use the authenticated `GET /evaluation` endpoint to read the ten most recent reports. Calendar cases grade card and attendee selection and count provider writes. The workflow case grades the Personal workspace handoff, a one-off CI lookup, and a shared draft. It tests the draft and reads the saved result to check the originating simulated GitHub account, repository, branch, and failed check. The report retains the test run so the evaluator can check that it followed the failure branch and that the final summary links to the observed read. Reports include HTTP request counts, timing, and Bend evidence. Runs do not use or change the served workspace's data.

To repeat a suite by seed on macOS or Linux, run the following command from the repository root. The command stores the report under `evaluation.sqlite` in the supplied state directory and exits unsuccessfully if the suite does not pass.

```sh
mise exec -- cargo run --locked -p rexy-platform -- \
  --state /tmp/rexy-evaluation evaluate --seed 101
```

## Inspect a booking verification

Rexy queues a read-only shadow check when it records a booking outcome. The shadow worker reads the source again using the saved action ID. Bend compares the requested booking, the accepted observation, and the repeated observation. It checks that both observations refer to the same event, revision, and provider reference. It issues no calendar writes and leaves the booking outcome under the existing policy.

```sh
target/debug/rexy-platform --state "$platform_state" booking-verification --booking "$booking_id"
```

Add `--shared` for Checkout Engineering. The command reads the saved report. A Bend result includes the checker digest and the observation digests. A queued check, a missing or unavailable read-back, and an unconfirmed checker response have distinct states. An older booking can have an empty history.

## Checks

```sh
cargo test --locked -p rexy-platform
make check
```

The acceptance tests use isolated state and real loopback HTTP. They cover the original scenarios and workspace workflows, duplicate delivery, process loss after a write, partial outcomes, stale state, scope checks, schedule ingress, and saved feedback.

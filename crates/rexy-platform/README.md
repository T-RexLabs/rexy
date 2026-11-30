# Rexy Platform

Rexy routes chat drafts and connected events to a preview, a bounded action, a read-only investigation, or no action. Activity shows the saved decision and any proof returned by the connected source.

See [platform capability composition](../../docs/platform-composition.md) for the connection interfaces and the workflow design.

## Start locally

Run this from the repository root.

```sh
make platform-dev
```

Open the URL in the terminal. The default address is `http://127.0.0.1:8787`. No sign-in is required. One process opens the start page and starts the seeded services on a second loopback HTTP socket. Use `PLATFORM_STATE`, `PLATFORM_PORT`, and `SEED` to select an isolated state directory, port, or seed. The default seed is 42. The same seed gives the same initial people, calendar, documents, and telemetry.

| Try | What happens |
|---|---|
| Type “I want to book a meeting” and then “ with Jan” | The calendar opens while you type. Choose Jan Lind or Jan Berg, select a time, and confirm with **Book meeting**. |
| Run **Overlapping calendar invitations** under **Scenarios** | The seeded calendar policy marks the recorded tech meetup tentative and accepts the stakeholder review. Activity shows each confirmed response. Turn off automatic replies in Settings to review the saved plan first. |
| Type “What’s causing all the errors” and then “ in production” | The investigation card resolves the team and services and reads current sources. Start Rexy from the card or enable automatic read-only investigations in Settings. |
| Run **Recovered staging latency** and **Sustained staging latency** under **Scenarios** | The first alert records recovery. The second offers an investigation, or starts Rexy if enabled in Settings. Activity shows the outcome. Select the mock channel in Settings to also demonstrate delivery and proof. |
| Type “I’m looking for a presentation” and then “ sent by Mark” | Results appear in recent activity order and filter to presentations shared by Mark. |

The calendar shows one week at a time. Select more than one date to book an event over several days. Choose a time for each date or turn on **All day**. Rexy checks all selected dates before it books the event.

In a draft, `next Thursday` means the next Thursday after today. `Next week` starts on Monday. `In about two weeks` opens the week around the target date. You can book an event on your own calendar by leaving the attendee out. `Lunch` suggests 12:00–13:00. **Show all times** shows other openings. A request for another stand-up can reuse the time of the last matching occurrence. A stated time takes priority.

With remote draft refinement enabled, Rexy sends the draft, local date and time zone, and relevant past occurrences as structured JSON to Decisions in one calendar request. Decisions selects among the calendar options Rexy supplies. The request asks for the date pattern, dates, and time. Rexy checks the full interval against calendar availability before you confirm.

An investigation started from your draft opens a full-page work view. **Conversation** and its composer are on the left. The selected output is on the right. The investigation includes **Sources** and a **Run timeline**. Use **Stop** beside the active turn to stop work. After the initial report, try “What can we do to fix it?” for a reply, “Make that a remediation checklist” for a second output, or “Recheck and update the report” for a revision based on a fresh read. Open saved outputs from their conversation links or the **Outputs** picker. The revision selector also opens the original report. Select **Rexy** to return to your draft.

For a background investigation, select **View investigation** in **Activity**. The work view includes the alert that triggered it.

The JSON event and scheduling APIs use machine credentials in `connected-credentials.json` within the private state directory. Keep the host on loopback. The start page uses the local operator identity and accepts writes only from the same origin.

To clear the seeded state, stop the dev server and run `cargo run --locked -p rexy-platform -- reset`. Use `--state PATH` before `reset` if you chose another state directory. Reset removes the connected dev databases and credentials and recognizes the former note prototype's state. Use a separate state directory for this platform and the standalone Rexy harness.

## Models

`make platform-dev` checks the process environment first, then reads `OPENAI_API_KEY` from the repository root's `.env`. With a key, it uses `gpt-6.2-sol` through the Responses API for chat and investigation summaries and `gpt-6-luna` through the Decisions API for bounded event routing.

Run `make platform-dev REMOTE_DRAFTS=1` to send settled drafts to Decisions. A local preview appears first. Decisions can refine it or abstain. An uncertain event judgment requires review where it could change the action. Workspace policy and current source data determine which operations can proceed.

Run `make platform-dev PLATFORM_OFFLINE=1` to use deterministic routing and investigation summaries regardless of whether a key exists. With no key, the standard dev command also uses the local fixture. The models section in Settings shows the current mode.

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

## Checks

```sh
cargo test --locked -p rexy-platform
make check
```

The acceptance tests use isolated state and real loopback HTTP. They cover the five workflows, duplicate delivery, lost acknowledgements, partial outcomes, stale state, scope checks, schedule ingress, and saved feedback.

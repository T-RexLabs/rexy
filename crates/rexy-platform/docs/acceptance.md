# Platform acceptance

Run each lane in a separate state directory. Record the source revision, build digest, workspace, connection identity, and observed result. Use the built-in Browser for the UI checks. Keep credentials, raw mail or calendar contents, and private repository logs out of the acceptance report.

## Seeded workplace

Start `make platform-demo SEED=42`. Use Personal for booking, documents, meeting briefs, and investigations. Use Checkout Engineering for workspace grants and workflows.

| Journey | Observation |
|---|---|
| Calendar | Choose an attendee and time, then book. Check the same attendee and time in Activity. Reopen Activity after reload. |
| Documents and briefs | Search for a document. Prepare a brief for a selected meeting. Reopen the meeting brief from Recent discussions and inspect its sources. |
| Investigation | Open Sources by keyboard. Filter the list, close it with Escape, and check where focus returns. Ask a follow-up and reopen the first report from the conversation. |
| Repository access | Test the Personal and Checkout Engineering grants. Each view shows its identity and its own repository's check result. |
| Workflow | Draft a failed-check workflow with an approval step. Test the draft. Enable the workspace mock channel, publish the revision, and start the published run. It waits for approval. Approve once and check the recorded delivery in Run history. |

On 2 December 2026, the Browser run with seed 42 completed a booking with Jan Berg and reopened the receipt from Activity. Searching by Maya returned Checkout launch brief. The prepared release-review brief saved its agenda and four sources. The production investigation reported ten sources. The Loki filter returned two and Escape returned focus to Sources. A follow-up added a reply and the original report reopened from its conversation link.

Personal returned the simulated Rust tests failure for `personal-lab/rexy`. Checkout Engineering returned the simulated Checkout API test failure for `checkout/api`. A draft test simulated approval and notification. The published revision waited for approval and then recorded one delivery to the mock channel. A latency-alert workflow request could not produce a valid draft. The current workflow builder supports failed-check workflows for this journey.

## Live GitHub reads

Use a test repository with a recent failed Actions run for each identity. Choose different repositories so the cross-workspace check can detect incorrect access. Provision an existing delegated GitHub App user token for Personal and an installation access token for Checkout Engineering. Keep both in the host environment and put only their variable names in the configuration. [Configure GitHub connections](../README.md#github-connections)

1. Start the Platform in the isolated state directory. Sign in with its operator key. In each Connections view, check the identity, repository grant, and live connection status.
2. Run Test read and verify the same repository and run in GitHub as a reviewer with independent access. Record the repository and public run ID where disclosure is permitted.
3. Reopen the saved result in the originating workspace. Opening it from the other workspace must fail.
4. Pause the repository grant in the isolated workspace. A new read and reopening the saved result must fail. Restart the host and verify that access stays paused. Restore the grant and verify that a fresh read succeeds while the old result stays unavailable.
5. Rotate or expire the test credential through its existing provider setup. A connector error must stay visible. A live repository must never return fixture data.

The seeded Browser run qualifies the product paths in the first table. Live identity, current GitHub permissions, and expired-credential behavior require the provisioned test connections. The loopback integration suite exercises both identity types and enforces grant and saved-result boundaries.

## Live calendar

Use the delegated test mailbox with two controlled test attendees. Read availability, book once, and reopen the exact event in the provider. Compare the destination, attendees, time zone, start, and end with the approved booking. Audit event identifiers for duplicates. In the absence of a confirmed provider observation, record the outcome as unconfirmed.

Use the [natural work pilot](../../../docs/acceptance.md#natural-work-pilot) to assess the live acceptance results together with ordinary work.

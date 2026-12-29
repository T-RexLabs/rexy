//! Only publish the final requested patch when its recorded checks allow it.

use crate::edits::proposal_digest;
use harness_runtime::{
    model::{Content, Response},
    worker::Error,
};
use harness_store::{ActionState, Event, EventKind, Store};
use serde_json::Value;
use std::collections::BTreeSet;

type Issue = (&'static str, String);

/// The private worker has a bounded history. Check proposed calls as well as
/// results because a validation rejection never creates an action.
pub(super) fn issue(
    store: &Store,
    session: &str,
    patch: Option<&[u8]>,
) -> Result<Option<Issue>, Error> {
    let events = store.events(session, 0)?;
    let digest = patch.map(proposal_digest);
    let mut delivery = Delivery::default();
    for output in events
        .iter()
        .filter(|event| event.kind == EventKind::ModelOutput)
    {
        let response: Response = serde_json::from_slice(&store.payload(&output.payload_digest)?)?;
        let (Content::TurnTools { calls } | Content::Work { calls, .. }) = response.content else {
            continue;
        };
        for (index, call) in calls.iter().enumerate() {
            if !matches!(call.name.as_str(), "subagent.patch" | "subagent.test") {
                continue;
            }
            let id = format!("model:{session}:{}:{index}", output.sequence);
            let result = successful_result(store, &events, &id, &call.name)?;
            if call.name == "subagent.patch" {
                let matches = result.map(|event| {
                    digest.as_deref().is_some_and(|expected| {
                        event.payload_digest.strip_prefix("sha256:") == Some(expected)
                    })
                });
                delivery.patch(matches);
            } else if delivery.checking_final {
                let check = call.arguments["check"]
                    .as_str()
                    .filter(|name| {
                        name.len() <= 128 && !name.chars().any(crate::review_character_is_hidden)
                    })
                    .unwrap_or("unknown");
                let recorded = result
                    .map(|event| store.payload(&event.payload_digest))
                    .transpose()?;
                let outcome = recorded
                    .as_deref()
                    .map(serde_json::from_slice)
                    .transpose()?;
                delivery.check(check, digest.as_deref(), outcome.as_ref());
            }
        }
    }
    Ok(delivery.issue(patch.is_some()))
}

fn successful_result<'a>(
    store: &Store,
    events: &'a [Event],
    id: &str,
    name: &str,
) -> Result<Option<&'a Event>, Error> {
    let Some(action) = store.turn_action(id)? else {
        return Ok(None);
    };
    if action.tool != name || action.version != "1" || action.state != ActionState::Succeeded {
        return Ok(None);
    }
    Ok(events.iter().find(|event| {
        event.kind == EventKind::ToolResult && event.action_id.as_deref() == Some(id)
    }))
}

#[derive(Default)]
struct Delivery {
    final_attempt: Option<bool>,
    checking_final: bool,
    failed: BTreeSet<String>,
}

impl Delivery {
    fn patch(&mut self, matches_final_digest: Option<bool>) {
        // A failed replacement blocks delivery but leaves the previous
        // successful snapshot in place for subsequent private checks.
        if let Some(matches) = matches_final_digest {
            self.checking_final = matches;
        }
        self.final_attempt = Some(matches_final_digest == Some(true));
    }

    // Only a successful rerun of the same check on the same bytes clears
    // a failure. Repeating an identical patch cannot erase it.
    fn check(&mut self, name: &str, digest: Option<&str>, result: Option<&Value>) {
        let passed = result.is_some_and(|value| {
            value["check"] == name
                && value["state"] == "succeeded"
                && value["output"]["exit_code"] == 0
                && value["proposal_digest"].as_str() == digest
        });
        if passed {
            self.failed.remove(name);
        } else {
            self.failed.insert(name.into());
        }
    }

    fn issue(self, has_patch: bool) -> Option<Issue> {
        if !self.final_attempt.unwrap_or(!has_patch) {
            return Some((
                "patch_failed",
                "The final patch failed. No files were applied.".into(),
            ));
        }
        if self.failed.is_empty() {
            return None;
        }
        let checks = self.failed.into_iter().collect::<Vec<_>>().join(", ");
        Some((
            "check_failed",
            format!("Patch withheld. Checks did not pass: {checks}"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_a_matching_successful_rerun_clears_a_failed_check() {
        let mut delivery = Delivery::default();
        delivery.patch(Some(true));
        let result = |digest, exit| json!({"check":"range","state":"succeeded","proposal_digest":digest,"output":{"exit_code":exit}});
        delivery.check("range", Some("final"), Some(&result("final", 1)));
        delivery.patch(None);
        assert!(delivery.checking_final);
        delivery.patch(Some(true));
        assert!(delivery.failed.contains("range"));
        delivery.check("range", Some("final"), Some(&result("old", 0)));
        assert!(delivery.failed.contains("range"));
        delivery.check("lint", Some("final"), None);
        delivery.check("range", Some("final"), Some(&result("final", 0)));
        assert!(!delivery.failed.contains("range"));
        assert!(delivery.failed.contains("lint"));
        assert!(matches!(delivery.issue(true), Some(("check_failed", _))));
    }
}

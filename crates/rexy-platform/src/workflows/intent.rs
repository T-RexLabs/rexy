/// Classifies a new composer submission before the one-off capability router.
pub fn asks_for_draft(request: &str) -> bool {
    let lower = request.to_ascii_lowercase();
    let words: Vec<_> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect();
    let mut command = words.as_slice();
    loop {
        command = match command {
            ["please", rest @ ..]
            | ["can" | "could" | "would", "you", rest @ ..]
            | ["i", "want" | "need", "to", rest @ ..]
            | ["i", "d", "like", "to", rest @ ..] => rest,
            _ => break,
        };
    }

    match command {
        ["automate", ..] => crate::checks::mentions_failed_checks(&lower),
        ["create" | "draft" | "design" | "build" | "make" | "write", object @ ..]
        | ["set", "up", object @ ..] => workflow_object(object),
        ["turn" | "convert", rest @ ..] => rest
            .iter()
            .position(|word| *word == "into")
            .is_some_and(|into| workflow_object(&rest[into + 1..])),
        _ => false,
    }
}

fn workflow_object(words: &[&str]) -> bool {
    // A workflow mentioned in a secondary clause can be the subject of a
    // requested report or explanation. Only inspect the creation verb's object.
    words
        .iter()
        .take_while(|word| {
            !matches!(
                **word,
                "for"
                    | "about"
                    | "of"
                    | "from"
                    | "on"
                    | "in"
                    | "to"
                    | "that"
                    | "with"
                    | "how"
                    | "explaining"
            )
        })
        .any(|word| matches!(*word, "workflow" | "automation"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_authoring_from_questions_and_one_off_requests() {
        for request in [
            "Could you please build me a reusable workflow to list failed checks?",
            "I'd like to set up an automation for failed checks",
            "Turn failed CI reporting into a workspace workflow",
            "Please automate reporting CI failures",
            "Draft a failed checks workflow on branch release",
        ] {
            assert!(asks_for_draft(request), "{request}");
        }
        for request in [
            "How do I build a workflow?",
            "Could you explain how to automate failed checks?",
            "Please don't make a workflow",
            "Draft a report about our CI workflow",
            "Show failed workflow runs",
        ] {
            assert!(!asks_for_draft(request), "{request}");
        }
    }
}

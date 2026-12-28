//! Inspect model-reported progress without starting a turn or changing the session.

use super::{App, Call, Connection};
use serde_json::Value;
use std::{fmt::Write as _, io};

impl App {
    pub(super) fn show_roadmap(&mut self, goal: &Value) {
        let Some(source) = goal["source"].as_i64() else {
            self.show_task_result("");
            return;
        };
        let mut text = describe(goal);
        if let Some(history) = self.tasks.get(&source) {
            let _ = write!(text, "\nVerification\n{}", history.details());
        }
        self.show_result("Current task · Work roadmap", text);
        if let Some(view) = self.result.as_mut() {
            view.task_source = Some(source);
        }
    }

    pub(super) fn roadmap_command(
        &mut self,
        arguments: &str,
        connection: &Connection,
    ) -> io::Result<bool> {
        let input = arguments.trim();
        let source = if input.is_empty() {
            None
        } else if let Some(id) = input
            .strip_prefix('#')
            .unwrap_or(input)
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
        {
            Some(id)
        } else {
            self.error = Some("Use /roadmap or /roadmap ID.".into());
            return Ok(false);
        };
        self.session_call(
            |session| Call::SessionRoadmap { session, source },
            connection,
        )?;
        Ok(true)
    }
}

fn status(task: &Value) -> &str {
    if task["scope"] == "deferred" {
        "Deferred"
    } else if task["scope"] == "removed" {
        "Removed"
    } else {
        match task["status"].as_str() {
            Some("in_progress") => "In progress",
            _ if task["needs_review"] == true => "Needs review",
            Some("done") => "Done",
            Some("needs_decision") => "Needs decision",
            Some("blocked") => "Blocked",
            _ => "Pending",
        }
    }
}

fn describe_plan(text: &mut String, goal: &Value) {
    if let Some(steps) = goal["steps"].as_array() {
        text.push_str("\nPlan\n");
        for (index, step) in steps.iter().filter_map(Value::as_str).enumerate() {
            let _ = writeln!(text, "  {}. {step}", index + 1);
        }
    }
    if let Some(agents) = goal["agents"].as_array().filter(|items| !items.is_empty()) {
        text.push_str("\nSub-agents\n");
        for agent in agents {
            let label = agent["assignment"].as_str().unwrap_or("Sub-agent");
            let state = super::delegation::state(
                agent["status"].as_str().unwrap_or("unknown"),
                agent["suspension"].as_str(),
            );
            let _ = writeln!(text, "  #{}  {label} · {state}", agent["id"]);
        }
    }
}

pub(super) fn describe(goal: &Value) -> String {
    let Some(tasks) = goal["tasks"].as_array() else {
        return "No matching work roadmap in this session.".into();
    };
    let attempts = goal["attempts"].as_array().map_or(0, Vec::len);
    let count = |label: &str| tasks.iter().filter(|task| status(task) == label).count();
    let done = count("Done");
    let total = tasks.len() - count("Deferred") - count("Removed");
    let mut text = format!(
        "Goal #{}  {}\nAcceptance criteria · Reported done {done}/{}    Attempts {attempts}",
        goal["source"],
        goal["objective"].as_str().unwrap_or_default(),
        total
    );
    if goal["proposed"] == true {
        text.push_str("    Proposed");
    }
    for label in [
        "Pending",
        "In progress",
        "Blocked",
        "Needs decision",
        "Deferred",
        "Removed",
    ] {
        let n = count(label);
        if n > 0 {
            let _ = write!(text, "    {label} {n}");
        }
    }
    let warnings = tasks
        .iter()
        .filter(|task| {
            task["needs_review"] == true && !matches!(status(task), "Deferred" | "Removed")
        })
        .count();
    if warnings > 0 {
        let _ = write!(text, "    Needs review {warnings}");
    }
    text.push('\n');
    describe_plan(&mut text, goal);
    text.push_str("\nOutcomes\n");
    let priority = goal["priority"].as_array();
    let mut ordered: Vec<_> = tasks.iter().collect();
    ordered.sort_by_key(|task| {
        let group = match status(task) {
            "In progress" => 0,
            "Done" => 2,
            "Deferred" | "Removed" => 3,
            _ => 1,
        };
        let position = priority.and_then(|ids| ids.iter().position(|id| id == &task["id"]));
        (group, position.unwrap_or(usize::MAX))
    });
    let mut previous = "";
    for task in ordered {
        let milestone = task["milestone"].as_str().unwrap_or_default();
        if previous != milestone {
            let _ = writeln!(
                text,
                "\n{}",
                if milestone.is_empty() {
                    "Other tasks"
                } else {
                    milestone
                }
            );
            previous = milestone;
        }
        let status = status(task);
        let _ = writeln!(
            text,
            "  {status}  {}",
            task["outcome"].as_str().unwrap_or_default()
        );
        if let Some(issues) = task["review_issues"].as_array() {
            for reason in issues.iter().filter_map(Value::as_str) {
                let _ = writeln!(text, "     {reason}");
            }
        }
        if let Some(note) = task["note"].as_str() {
            let _ = write!(text, "     {note}");
            if let Some(evidence) = task["evidence"].as_array() {
                for reference in evidence {
                    let _ = write!(text, "  #{reference}");
                }
            }
            text.push('\n');
        }
    }
    if done < total {
        if let Some(next) = goal["next_step"].as_str().filter(|step| !step.is_empty()) {
            let _ = writeln!(text, "\nNext  {next}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::describe;
    use serde_json::json;

    #[test]
    fn roadmap_distinguishes_reported_progress_and_blockers() {
        let text = describe(&json!({
            "source": 13, "objective":"Ship", "attempts":[2,5],
            "tasks":[
                {"id":0,"milestone":"Build","status":"done","outcome":"Pack","note":"Saved","evidence":[18]},
                {"id":1,"milestone":"Build","status":"pending","outcome":"Check","needs_review":true,"review_issues":["#19 lookup, check original #18"]},
                {"id":2,"milestone":"Release","status":"blocked","outcome":"Upload","note":"Offline"},
                {"id":3,"milestone":"Release","status":"needs_decision","outcome":"Publish"},
                {"id":4,"milestone":"Release","status":"in_progress","outcome":"Audit","needs_review":true,"review_issues":["#23 lookup, check original #20"]}
            ]
        }));
        for part in [
            "Goal #13",
            "Reported done 1/5",
            "In progress 1",
            "In progress  Audit",
            "Needs review 2",
            "check original #20",
            "Attempts 2",
            "Build",
            "Release",
            "#18",
            "Needs review",
            "check original #18",
            "Blocked",
            "Offline",
            "Needs decision",
        ] {
            assert!(text.contains(part), "{text}");
        }
        assert_eq!(
            super::status(&json!({"status":"in_progress"})),
            "In progress"
        );
        assert!(describe(&json!(null)).contains("No matching"));
        assert_eq!(
            super::status(&json!({"status":"pending","needs_review":true})),
            "Needs review"
        );
    }
}

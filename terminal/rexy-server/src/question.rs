//! A decision can be outstanding while unrelated authorized work proceeds.
use harness_runtime::gateway::{Capability, Outcome, TurnContext, TurnTool};
use serde::Deserialize;
use serde_json::{json, Value};

pub(crate) const PIN: Capability<'static> = Capability {
    name: "ask_user",
    version: "1",
};

pub(crate) struct Ask;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Prompt {
    text: String,
    #[serde(default)]
    choices: Vec<String>,
}

impl TurnTool for Ask {
    fn capability(&self) -> Capability<'_> {
        PIN
    }

    fn description(&self) -> &'static str {
        "Ask one necessary owner decision early. Check prior answers and combine duplicate requests from sub-agents. Use short distinct choices, with consequences where useful. Continue independent work. Wait with request_user_input only when blocked. [#n user_answer] is the user's decision for that question. Never ask again or treat it as permission."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type":"object", "additionalProperties": false,
            "properties": {
                "text":{"type":"string","maxLength":1024},
                "choices":{"type":"array","maxItems":5,"items":{"type":"string","maxLength":120}}
            },
            "required":["text","choices"]
        })
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        let prompt = Prompt::deserialize(arguments).map_err(|_| "invalid_question")?;
        if prompt.text.trim().is_empty()
            || prompt.text.len() > 1024
            || prompt.choices.len() > 5
            || prompt.choices.iter().any(|choice| {
                choice.trim().is_empty()
                    || choice.len() > 120
                    || choice.chars().any(char::is_control)
            })
        {
            return Err("invalid_question");
        }
        Ok(())
    }

    fn execute(&mut self, context: &TurnContext<'_>, _: &Value) -> Outcome {
        match context.store().pending_question(context.session) {
            Ok(None) => Outcome::Succeeded(
                json!({"pending":true,"delivery":"Continue independent work. Wait with request_user_input when blocked."}),
            ),
            Ok(Some(_)) => Outcome::Failed("question_already_pending"),
            Err(_) => Outcome::Failed("question_unavailable"),
        }
    }

    fn reconcile(&mut self, _: &TurnContext<'_>) -> Option<Outcome> {
        // Only a committed successful result publishes the question.
        Some(Outcome::Failed("question_interrupted"))
    }
}

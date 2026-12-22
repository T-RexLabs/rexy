//! Independent, bounded classification of a new user message.

use super::{wire, Content, Error, Message, Provider, Request, Selection, Usage, SCHEMA};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

const POLICY: &str = "Classify the user's request as answer (a direct response), inspect (read relevant information), act (request a change or execution), or clarify (ask for missing details).";
const DECISIONS: &str = "https://api.openai.com/v1/decisions";

/// Classification supplied to the conversation model as context.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Route {
    /// A direct response is likely sufficient.
    Answer,
    /// The request likely needs information gathered first.
    Inspect,
    /// The request likely asks for an action.
    Act,
    /// More information is likely needed.
    Clarify,
}

impl Route {
    /// Stable name stored in the turn context.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::Inspect => "inspect",
            Self::Act => "act",
            Self::Clarify => "clarify",
        }
    }
}

/// Saved classifier input and provider selection.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    /// Exact adapter and model selected by the host.
    pub selection: Selection,
    /// Delivered user message to classify.
    pub message: Message,
    /// Output token cap available to the classifier.
    pub max_output_tokens: u32,
}

/// Saved classifier result and usage.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    /// Advisory classification.
    pub route: Route,
    /// Provider-reported token usage.
    pub usage: Usage,
}

/// A classifier uses a dedicated decision API or a conversation model.
pub struct Classifier {
    transport: Transport,
    selection: Selection,
}

enum Transport {
    Decisions {
        agent: ureq::Agent,
        endpoint: String,
        credential: String,
    },
    Structured(Box<dyn Provider + Send>),
}

impl Classifier {
    /// Bind a Decisions request to a stable, non-secret credential source.
    ///
    /// # Errors
    /// A structured classifier receives its identity from its provider.
    pub fn with_decision_connection_scope(mut self, scope: &str) -> Result<Self, Error> {
        if !matches!(self.transport, Transport::Decisions { .. }) {
            return Err(wire::invalid_configuration());
        }
        self.selection.provider = wire::scoped_revision(&self.selection.provider, scope);
        Ok(self)
    }

    /// Configures the `OpenAI` Decisions transport.
    /// # Errors
    /// Rejects invalid model configuration or an unsafe endpoint URL.
    pub fn decisions(
        model: String,
        credential: String,
        endpoint: Option<&str>,
    ) -> Result<Self, Error> {
        if !wire::valid_credential(&credential) || model.trim().is_empty() {
            return Err(wire::invalid_configuration());
        }
        let endpoint = wire::endpoint(endpoint.unwrap_or(DECISIONS))?;
        Ok(Self {
            selection: Selection {
                provider: wire::revision("openai-decisions-v1", &endpoint, POLICY),
                model,
                reasoning_effort: None,
            },
            transport: Transport::Decisions {
                agent: wire::agent(),
                endpoint,
                credential,
            },
        })
    }

    /// Uses a provider configured with the structured classifier instructions.
    #[must_use]
    pub fn structured(provider: Box<dyn Provider + Send>) -> Self {
        let source = provider.selection();
        Self {
            selection: Selection {
                provider: format!("triage-structured-v1:{}", source.provider),
                model: source.model,
                reasoning_effort: source.reasoning_effort,
            },
            transport: Transport::Structured(provider),
        }
    }

    /// Instruction suffix to apply when configuring a structured classifier.
    #[must_use]
    pub fn structured_instructions() -> String {
        format!("{POLICY} Return a reply with only the selected label as its text. Do not propose actions.")
    }

    /// Returns the provider selection to pin before classification.
    #[must_use]
    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub(crate) fn estimate_input_tokens(&self, input: &Input) -> u32 {
        match &self.transport {
            Transport::Decisions { .. } => {
                u32::try_from((input.message.text.len() + POLICY.len()).div_ceil(3))
                    .unwrap_or(u32::MAX)
                    .saturating_add(128)
            }
            Transport::Structured(provider) => provider
                .estimate_input_tokens(&structured_request(input, provider.as_ref()))
                .unwrap_or(0),
        }
    }

    /// Classifies a saved input within the supplied deadline.
    /// # Errors
    /// Rejects changed selections, transport errors, and invalid classifier output.
    pub fn classify(&mut self, input: &Input, timeout: Duration) -> Result<Output, Error> {
        if input.selection != self.selection {
            return Err(Error::new("triage_selection_changed"));
        }
        match &mut self.transport {
            Transport::Decisions {
                agent,
                endpoint,
                credential,
            } => {
                let choices =
                    ["answer", "inspect", "act", "clarify"].map(|value| json!({"value": value}));
                let fields = json!({"model": self.selection.model, "input": input.message.text,
                    "questions": [{"type": "choice", "name": "route", "instructions": POLICY,
                        "choices": choices}]});
                let bytes = serde_json::to_vec(&fields).map_err(|_| invalid())?;
                let response = agent
                    .post(endpoint.as_str())
                    .config()
                    .timeout_global(Some(timeout))
                    .build()
                    .header("authorization", &format!("Bearer {credential}"))
                    .header("content-type", "application/json")
                    .send(&bytes)
                    .map_err(wire::http_error)?;
                let response = wire::checked_response(response)?;
                decode(&wire::response_bytes(response.into_body().into_reader())?)
            }
            Transport::Structured(provider) => {
                let request = structured_request(input, provider.as_ref());
                let result = provider.complete(&request, timeout)?;
                let Content::Reply { text } = result.content else {
                    return Err(invalid());
                };
                let route = serde_json::from_value(json!(text.trim())).map_err(|_| invalid())?;
                Ok(Output {
                    route,
                    usage: result.usage,
                })
            }
        }
    }
}

fn structured_request(input: &Input, provider: &dyn Provider) -> Request {
    Request {
        schema: SCHEMA,
        session: "classifier".to_owned(),
        selection: provider.selection(),
        messages: vec![input.message.clone()],
        tools: Vec::new(),
        turn_tools: Vec::new(),
        memory: Vec::new(),
        max_output_tokens: input.max_output_tokens,
        images: std::collections::BTreeMap::new(),
        response_cache: None,
    }
}

#[derive(Deserialize)]
struct Decision {
    answers: [Answer; 1],
    usage: DecisionUsage,
}

#[derive(Deserialize)]
struct DecisionUsage {
    input_tokens: u32,
    output_tokens: u32,
}

#[derive(Deserialize)]
struct Answer {
    name: String,
    choice: Route,
}

fn decode(bytes: &[u8]) -> Result<Output, Error> {
    let decision: Decision = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let [answer] = decision.answers;
    if answer.name != "route" {
        return Err(invalid());
    }
    Ok(Output {
        route: answer.choice,
        usage: Usage {
            input_tokens: decision.usage.input_tokens,
            output_tokens: decision.usage.output_tokens,
            cached_input_tokens: 0,
            cache_write_tokens: None,
        },
    })
}

fn invalid() -> Error {
    Error::new("triage_response_shape")
}

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{io::Read, time::Duration};

const ENDPOINT: &str = "https://api.openai.com/v1/decisions";
const CRITERIA: &str = "platform-choice-v1";

#[derive(Clone)]
pub struct Decider {
    model: String,
    credential: String,
    drafts: bool,
    client: ureq::Agent,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Prediction {
    choice: Option<String>,
    reason: Option<String>,
    model: String,
    criteria: String,
    input_digest: String,
}

impl Prediction {
    pub fn choice(&self) -> Option<&str> {
        self.choice.as_deref()
    }
}

impl Decider {
    pub fn configured(model: String, credential: String, drafts: bool) -> Self {
        Self {
            model,
            credential,
            drafts,
            client: ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(3))
                .build(),
        }
    }

    pub fn accepts_drafts(&self) -> bool {
        self.drafts
    }

    pub fn predict(&self, input: &str, instructions: &str, choices: &[(&str, &str)]) -> Prediction {
        self.predict_at(ENDPOINT, input, instructions, choices)
    }

    fn predict_at(
        &self,
        endpoint: &str,
        input: &str,
        instructions: &str,
        choices: &[(&str, &str)],
    ) -> Prediction {
        let verdict = self.choice(endpoint, input, instructions, choices);
        let (choice, reason) = match verdict {
            Ok(Some(choice)) => (Some(choice), None),
            Ok(None) => (None, Some("uncertain")),
            Err(()) => (None, Some("provider_unavailable_or_invalid")),
        };
        Prediction {
            choice,
            reason: reason.map(str::to_owned),
            model: self.model.clone(),
            criteria: CRITERIA.to_owned(),
            input_digest: crate::digest(input.as_bytes()),
        }
    }

    fn choice(
        &self,
        endpoint: &str,
        input: &str,
        instructions: &str,
        choices: &[(&str, &str)],
    ) -> Result<Option<String>, ()> {
        let choices_json = choices
            .iter()
            .map(|(value, description)| json!({"value": value, "description": description}))
            .collect::<Vec<_>>();
        let body = json!({"model":self.model, "input":input, "questions":[{
            "name":"route", "type":"choice", "instructions":instructions, "choices":choices_json
        }]});
        let response = self
            .client
            .post(endpoint)
            .set("Authorization", &format!("Bearer {}", self.credential))
            .set("Content-Type", "application/json")
            .send_string(&body.to_string())
            .map_err(|_| ())?;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(65_537)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if bytes.len() > 65_536 {
            return Err(());
        }
        select_answer(&bytes, choices)
    }
}

#[derive(Deserialize)]
struct Reply {
    answers: [Answer; 1],
}

#[derive(Deserialize)]
struct Answer {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    choice: Option<String>,
    probabilities: Option<Vec<Probability>>,
}

#[derive(Deserialize)]
struct Probability {
    value: String,
    probability: f64,
}

fn select_answer(bytes: &[u8], choices: &[(&str, &str)]) -> Result<Option<String>, ()> {
    let Reply { answers: [answer] } = serde_json::from_slice(bytes).map_err(|_| ())?;
    if answer.name != "route" {
        return Err(());
    }
    if answer.kind == "refusal" {
        return Ok(None);
    }
    if answer.kind != "choice" {
        return Err(());
    }
    let choice = answer.choice.ok_or(())?;
    let scores = answer.probabilities.ok_or(())?;
    if scores.len() != choices.len() {
        return Err(());
    }
    let mut unique = std::collections::BTreeSet::new();
    for score in &scores {
        if !unique.insert(score.value.as_str())
            || !(0.0..=1.0).contains(&score.probability)
            || !choices.iter().any(|(name, _)| *name == score.value)
        {
            return Err(());
        }
    }
    let total = scores.iter().map(|score| score.probability).sum::<f64>();
    if (total - 1.0).abs() > 0.02 {
        return Err(());
    }
    let chosen = scores
        .iter()
        .find(|score| score.value == choice)
        .ok_or(())?
        .probability;
    let runner_up = scores
        .iter()
        .filter(|score| score.value != choice)
        .map(|score| score.probability)
        .fold(0.0, f64::max);
    Ok((choice != "other" && chosen >= 0.75 && chosen - runner_up >= 0.20).then_some(choice))
}

#[cfg(test)]
mod tests {
    use super::select_answer;

    const EVENTS: &[(&str, &str)] = &[
        ("summarize", "Summarize the signal."),
        ("ignore", "The signal is routine."),
        ("other", "The signal is ambiguous."),
    ];

    #[test]
    fn decision_response_routes_a_draft_to_a_registered_capability() -> crate::Result<()> {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            thread,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let url = format!("http://{}/v1/decisions", listener.local_addr()?);
        let fixture = thread::spawn(move || -> crate::Result<()> {
            let (mut socket, _) = listener.accept()?;
            socket.set_read_timeout(Some(std::time::Duration::from_secs(3)))?;
            let mut reader = BufReader::new(&socket);
            let mut line = String::new();
            reader.read_line(&mut line)?;
            assert!(line.starts_with("POST /v1/decisions "));
            let mut size = 0;
            loop {
                line.clear();
                reader.read_line(&mut line)?;
                if line.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = line.split_once(':') {
                    if name.eq_ignore_ascii_case("content-length") {
                        size = value.trim().parse::<usize>()?;
                    }
                }
            }
            assert!(size < 10_000);
            let mut bytes = vec![0; size];
            reader.read_exact(&mut bytes)?;
            let request: serde_json::Value = serde_json::from_slice(&bytes)?;
            assert_eq!(request["model"], "fixture");
            assert_eq!(request["input"], "I need some time with Jan");
            assert_eq!(
                request["questions"][0]["choices"][2]["value"],
                "calendar.availability"
            );
            let reply = r#"{"answers":[{"name":"route","type":"choice","choice":"calendar.availability","probabilities":[{"value":"documents.find","probability":0.04},{"value":"telemetry.investigate","probability":0.04},{"value":"calendar.availability","probability":0.9},{"value":"other","probability":0.02}]}]}"#;
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())?;
            Ok(())
        });
        let draft = "I need some time with Jan";
        let decider =
            super::Decider::configured("fixture".to_owned(), "test-only".to_owned(), true);
        let answer = decider.predict_at(
            &url,
            draft,
            "Choose a card.",
            &[
                ("documents.find", "Find a file"),
                ("telemetry.investigate", "Investigate errors"),
                ("calendar.availability", "Find a time"),
                ("other", "Unclear"),
            ],
        );
        assert_eq!(answer.choice(), Some("calendar.availability"));
        fixture
            .join()
            .map_err(|_| "Decision fixture terminated")??;
        Ok(())
    }

    #[test]
    fn malformed_and_ambiguous_decisions_abstain() {
        let confident = br#"{"answers":[{"name":"route","type":"choice","choice":"summarize","probabilities":[{"value":"summarize","probability":0.9},{"value":"ignore","probability":0.07},{"value":"other","probability":0.03}]}]}"#;
        assert_eq!(
            select_answer(confident, EVENTS).ok(),
            Some(Some("summarize".to_owned()))
        );
        let ambiguous = br#"{"answers":[{"name":"route","type":"choice","choice":"summarize","probabilities":[{"value":"summarize","probability":0.53},{"value":"ignore","probability":0.42},{"value":"other","probability":0.05}]}]}"#;
        assert_eq!(select_answer(ambiguous, EVENTS), Ok(None));
        let duplicate = br#"{"answers":[{"name":"route","type":"choice","choice":"summarize","probabilities":[{"value":"summarize","probability":0.9},{"value":"ignore","probability":0.08},{"value":"ignore","probability":0.02}]}]}"#;
        assert_eq!(select_answer(duplicate, EVENTS), Err(()));
        assert_eq!(
            select_answer(
                br#"{"answers":[{"name":"route","type":"refusal"}]}"#,
                EVENTS
            ),
            Ok(None)
        );
    }
}

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{io::Read, time::Duration};

const ENDPOINT: &str = "https://api.openai.com/v1/decisions";
const CRITERIA: &str = "platform-choice-v1";

#[derive(Clone)]
pub struct Decider {
    model: String,
    credential: String,
    drafts: bool,
    client: ureq::Agent,
    endpoint: String,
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
            endpoint: ENDPOINT.to_owned(),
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
        self.predict_at(&self.endpoint, input, instructions, choices)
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

    pub fn choose_many(
        &self,
        context: &Value,
        questions: &[ChoiceQuestion<'_>],
    ) -> Option<Vec<Option<String>>> {
        let input = json!([{"type":"input_json","data":context}]);
        let reply = self.request(&self.endpoint, &input, questions).ok()?;
        select_answers(&reply, questions).ok()
    }

    #[cfg(test)]
    pub(crate) fn at_fixture(mut self, endpoint: String) -> Self {
        self.endpoint = endpoint;
        self
    }

    fn choice(
        &self,
        endpoint: &str,
        input: &str,
        instructions: &str,
        choices: &[(&str, &str)],
    ) -> Result<Option<String>, ()> {
        let questions = [ChoiceQuestion {
            name: "route",
            instructions,
            choices,
        }];
        let reply = self.request(endpoint, &json!(input), &questions)?;
        Ok(select_answers(&reply, &questions)?.pop().flatten())
    }

    fn request(
        &self,
        endpoint: &str,
        input: &Value,
        questions: &[ChoiceQuestion<'_>],
    ) -> Result<Vec<u8>, ()> {
        let questions: Vec<_> = questions.iter().map(|question| {
            let choices: Vec<_> = question.choices.iter()
                .map(|(value, description)| json!({"value": value, "description": description}))
                .collect();
            json!({"name": question.name, "type": "choice", "instructions": question.instructions, "choices": choices})
        }).collect();
        let body = json!({"model":self.model, "input":input, "questions":questions});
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
        Ok(bytes)
    }
}

pub struct ChoiceQuestion<'a> {
    pub name: &'a str,
    pub instructions: &'a str,
    pub choices: &'a [(&'a str, &'a str)],
}

#[derive(Deserialize)]
struct Reply {
    answers: Vec<Answer>,
}

#[derive(Deserialize)]
struct Answer {
    name: Option<String>,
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

fn select_answers(
    bytes: &[u8],
    questions: &[ChoiceQuestion<'_>],
) -> Result<Vec<Option<String>>, ()> {
    let Reply { answers } = serde_json::from_slice(bytes).map_err(|_| ())?;
    if answers.len() != questions.len() {
        return Err(());
    }
    answers
        .into_iter()
        .zip(questions)
        .map(|(answer, question)| {
            if answer.name.as_deref() != Some(question.name) {
                return Err(());
            }
            select_answer(answer, question.choices)
        })
        .collect()
}

fn select_answer(answer: Answer, choices: &[(&str, &str)]) -> Result<Option<String>, ()> {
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
    use super::{select_answers, ChoiceQuestion};

    fn select_answer(bytes: &[u8], choices: &[(&str, &str)]) -> Result<Option<String>, ()> {
        let questions = [ChoiceQuestion {
            name: "route",
            instructions: "",
            choices,
        }];
        Ok(select_answers(bytes, &questions)?.pop().flatten())
    }

    const EVENTS: &[(&str, &str)] = &[
        ("summarize", "Summarize the signal."),
        ("ignore", "The signal is routine."),
        ("other", "The signal is ambiguous."),
    ];

    fn fixture(
        respond: impl FnOnce(serde_json::Value) -> crate::Result<serde_json::Value> + Send + 'static,
    ) -> crate::Result<(String, std::thread::JoinHandle<crate::Result<()>>)> {
        use std::{
            io::{BufRead, BufReader, Read, Write},
            net::TcpListener,
            thread,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let url = format!("http://{}/v1/decisions", listener.local_addr()?);
        let handle = thread::spawn(move || -> crate::Result<()> {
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
            let reply = serde_json::to_string(&respond(request)?)?;
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}", reply.len())?;
            Ok(())
        });
        Ok((url, handle))
    }

    fn answer(question: &serde_json::Value, selected: &str) -> crate::Result<serde_json::Value> {
        let choices = question["choices"].as_array().ok_or("Missing choices")?;
        assert!(choices.iter().any(|choice| choice["value"] == selected));
        let alternatives = u32::try_from(choices.len() - 1)?;
        let probabilities:Vec<_> = choices.iter().map(|choice| {
            serde_json::json!({"value":choice["value"],"probability":if choice["value"] == selected {0.97} else {0.03/f64::from(alternatives)}})
        }).collect();
        Ok(
            serde_json::json!({"name":question["name"],"type":"choice","choice":selected,"probabilities":probabilities}),
        )
    }

    #[test]
    fn one_decision_request_interprets_dates_and_uses_a_prior_occurrence() -> crate::Result<()> {
        use crate::{calendar::date, calendar_intent::Timing, sources::CalendarOccurrence};
        let message = "Book another stand-up with Jan Lind toward the end of this week";
        let (url, fixture) = fixture(move |request| {
            assert_eq!(request["input"][0]["type"], "input_json");
            let input = &request["input"][0]["data"];
            assert_eq!(input["message"], message);
            assert_eq!(input["today"], "2026-11-30");
            assert_eq!(input["time_zone"], "Europe/Stockholm");
            assert_eq!(input["previous_occurrences"][0]["start"], "09:15");
            let questions = request["questions"].as_array().ok_or("No questions")?;
            assert_eq!(questions.len(), 3);
            assert_eq!(questions[0]["name"], "day_count");
            assert_eq!(questions[1]["name"], "dates");
            assert_eq!(questions[2]["name"], "time");
            Ok(
                serde_json::json!({"answers":[answer(&questions[0],"single")?,answer(&questions[1],"2026-12-04")?,answer(&questions[2],"previous")?]}),
            )
        })?;
        let provider =
            super::Decider::configured("fixture".to_owned(), "test-only".to_owned(), true)
                .at_fixture(url);
        let today = date("2026-11-30").ok_or("Invalid fixture date")?;
        let history = [CalendarOccurrence {
            date: "2026-11-27".to_owned(),
            start: "09:15".to_owned(),
            end: "09:30".to_owned(),
        }];
        let mut timing = Timing::from_draft(message, today);
        timing.refine(&provider, message, today, "Europe/Stockholm", &history);
        assert_eq!(timing.dates.days.first().copied(), date("2026-12-04"));
        let time = serde_json::to_value(timing.time)?;
        assert_eq!(time["start"], "09:15");
        assert_eq!(time["end"], "09:30");
        assert_eq!(time["source"], "previous");
        fixture
            .join()
            .map_err(|_| "Decision fixture terminated")??;
        Ok(())
    }

    #[test]
    fn approximate_relative_week_is_an_available_decision_without_an_invented_day(
    ) -> crate::Result<()> {
        use crate::{calendar::date, calendar_intent::Timing};
        let message = "let's book a lunch and learn event in about two weeks";
        let (url, fixture) = fixture(move |request| {
            let input = &request["input"][0]["data"];
            assert_eq!(input["message"], message);
            assert_eq!(input["parsed_dates"]["week"], "2026-12-14");
            assert_eq!(input["parsed_dates"]["days"], serde_json::json!([]));
            assert_eq!(input["parsed_dates"]["flexible_week"], true);
            let questions = request["questions"].as_array().ok_or("No questions")?;
            let date_options = questions[1]["choices"]
                .as_array()
                .ok_or("No date choices")?;
            assert_eq!(date_options.len(), 2);
            assert_eq!(date_options[1]["description"], "Search week of 2026-12-14");
            Ok(
                serde_json::json!({"answers":[answer(&questions[0],"window")?,answer(&questions[1],"parsed")?,answer(&questions[2],"parsed")?]}),
            )
        })?;
        let provider =
            super::Decider::configured("fixture".to_owned(), "test-only".to_owned(), true)
                .at_fixture(url);
        let today = date("2026-11-30").ok_or("Invalid fixture date")?;
        let mut timing = Timing::from_draft(message, today);
        timing.refine(&provider, message, today, "Europe/Stockholm", &[]);
        assert_eq!(timing.dates.week, date("2026-12-14"));
        assert!(timing.dates.days.is_empty());
        fixture
            .join()
            .map_err(|_| "Decision fixture terminated")??;
        Ok(())
    }

    #[test]
    fn christmas_eve_outside_the_default_choice_window_is_available_to_decisions(
    ) -> crate::Result<()> {
        use crate::{calendar::date, calendar_intent::Timing};
        let message = "I want to book a meeting with Jan from design around lunch at christmas eve";
        let (url, fixture) = fixture(move |request| {
            let input = &request["input"][0]["data"];
            assert_eq!(input["message"], message);
            assert_eq!(input["today"], "2026-11-30");
            assert_eq!(
                input["parsed_dates"]["days"],
                serde_json::json!(["2026-12-24"])
            );
            let questions = request["questions"].as_array().ok_or("No questions")?;
            let choices = questions[1]["choices"]
                .as_array()
                .ok_or("No date choices")?;
            assert_eq!(choices[1]["description"], "2026-12-24");
            Ok(serde_json::json!({"answers":[
                answer(&questions[0],"single")?,
                answer(&questions[1],"parsed")?,
                answer(&questions[2],"parsed")?
            ]}))
        })?;
        let provider =
            super::Decider::configured("fixture".to_owned(), "test-only".to_owned(), true)
                .at_fixture(url);
        let today = date("2026-11-30").ok_or("Invalid fixture date")?;
        let mut timing = Timing::from_draft(message, today);
        timing.refine(&provider, message, today, "Europe/Stockholm", &[]);
        assert_eq!(timing.dates.days.first().copied(), date("2026-12-24"));
        fixture
            .join()
            .map_err(|_| "Decision fixture terminated")??;
        Ok(())
    }

    #[test]
    fn decision_response_routes_a_draft_to_a_registered_capability() -> crate::Result<()> {
        let (url, fixture) = fixture(|request| {
            assert_eq!(request["model"], "fixture");
            assert_eq!(request["input"], "I need some time with Jan");
            assert_eq!(
                request["questions"][0]["choices"][2]["value"],
                "calendar.availability"
            );
            Ok(
                serde_json::json!({"answers":[answer(&request["questions"][0], "calendar.availability")?]}),
            )
        })?;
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

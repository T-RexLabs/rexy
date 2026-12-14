//! A pending classification resumes with the exact saved model selection.

use harness_runtime::{
    gateway::Gateway,
    model::{self, triage::Classifier, Content, Response, Scripted, Usage},
    worker::{Limits, Outcome, RunOptions, Worker},
};
use harness_store::{EventKind, Message, Store};

fn reply(text: &str) -> Response {
    Response {
        prompt_revision: None,
        cache_trace: None,
        update: harness_runtime::model::ModelUpdate::default(),
        native_output: None,
        schema: model::SCHEMA,
        request_id: "fixture".to_owned(),
        model: "fixture".to_owned(),
        content: Content::Reply {
            text: text.to_owned(),
        },
        usage: Usage {
            input_tokens: 1,
            output_tokens: 1,
            cached_input_tokens: 0,
            cache_write_tokens: None,
        },
    }
}

#[test]
fn interrupted_classification_preserves_input_and_rejects_a_different_model(
) -> Result<(), Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    let database = root.path().join("sessions.sqlite");
    let mut store = Store::open(&database)?;
    store.open_session("project", "owner")?;
    store.enqueue_owned(
        &Message {
            session: "project",
            actor: "owner",
            id: "first",
            payload: b"Read the workspace file.",
        },
        1,
    )?;
    store.activate("project", 1)?;
    let worker = Worker::new(Limits::default())?;
    let mut provider = Scripted::new("conversation", [reply("Read the file.")]);
    let mut classify = |store: &mut Store, classifier: &mut Classifier, now| {
        worker.run_next_configured(
            store,
            &mut provider,
            &mut Gateway::new(),
            &|| now,
            RunOptions {
                finalizer: None,
                stopping: &|| false,
                on_draft: None,
            },
            Some(classifier),
        )
    };
    let mut empty = Classifier::structured(Box::new(Scripted::new("triage", [])));
    assert!(matches!(
        classify(&mut store, &mut empty, 2)?,
        Outcome::Suspended(_)
    ));
    let input = store
        .events("project", 0)?
        .into_iter()
        .find(|event| event.kind == EventKind::Message)
        .ok_or("missing delivered message")?
        .sequence;
    let pending = store
        .triage_record("project", input)?
        .ok_or("missing pending triage")?;
    assert!(pending.response_digest.is_none());
    drop(store);

    let mut store = Store::open(&database)?;
    store.resume_worker("project", 3)?;
    let mut changed =
        Classifier::structured(Box::new(Scripted::new("another-model", [reply("answer")])));
    assert_eq!(
        classify(&mut store, &mut changed, 4)?,
        Outcome::Suspended("triage_selection_changed")
    );
    assert!(store.latest_model_turn("project")?.is_none());
    store.resume_worker("project", 5)?;
    let mut restored =
        Classifier::structured(Box::new(Scripted::new("triage", [reply("inspect")])));
    assert_eq!(classify(&mut store, &mut restored, 6)?, Outcome::Finished);
    let saved = store
        .triage_record("project", input)?
        .ok_or("missing saved result")?;
    assert_eq!(saved.request_digest, pending.request_digest);
    let digest = saved.response_digest.ok_or("missing classification")?;
    let result: serde_json::Value = serde_json::from_slice(&store.payload(&digest)?)?;
    assert_eq!(result["output"]["route"], "inspect");
    let turn = store
        .latest_model_turn("project")?
        .ok_or("missing conversation model run")?;
    let event = store
        .events("project", turn.input_sequence - 1)?
        .into_iter()
        .next()
        .ok_or("missing saved input")?;
    let request: model::Request = serde_json::from_slice(&store.payload(&event.payload_digest)?)?;
    assert!(request
        .messages
        .iter()
        .any(|message| message.kind == "model_triage" && message.text == "inspect"));
    Ok(())
}

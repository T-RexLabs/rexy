//! Headless workers retrieve the same workspace memory as a client.

use harness_runtime::{
    gateway::Gateway,
    memory::MemoryContext,
    model::{self, Content, Response, Scripted, Usage},
    worker::{ContextOptions, Limits, Outcome, RunOptions, Worker},
};
use harness_store::{EventKind, MemoryScope, MemoryStore, Message, Store};

type Failure = Box<dyn std::error::Error>;

const OWNER: &str = "owner";
const A: MemoryScope<'static> = MemoryScope {
    actor: OWNER,
    workspace: "workspace-a",
};
const B: MemoryScope<'static> = MemoryScope {
    actor: OWNER,
    workspace: "workspace-b",
};

#[test]
fn memory_is_reused_across_sessions_and_requires_a_cross_workspace_grant() -> Result<(), Failure> {
    let root = tempfile::tempdir()?;
    let path = root.path().join("memory.sqlite");
    let mut memory = MemoryStore::open(&path)?;
    let mut sessions = Store::open(root.path().join("sessions.sqlite"))?;
    run(
        &mut sessions,
        &mut memory,
        A.workspace,
        "original",
        "Remember: Aurora uses the blue layout",
        true,
    )?;
    let items = memory.search(A, "Aurora", 5)?;
    let [item] = items.as_slice() else {
        return Err("Expected the captured memory".into());
    };
    let key = item.key.clone();
    drop(memory);

    let mut memory = MemoryStore::open(&path)?;
    let local = run(
        &mut sessions,
        &mut memory,
        A.workspace,
        "new-session",
        "What about Aurora?",
        false,
    )?;
    assert_eq!(local.memory, items);
    let isolated = run(
        &mut sessions,
        &mut memory,
        B.workspace,
        "different-workspace",
        "What about Aurora?",
        false,
    )?;
    assert!(isolated.memory.is_empty());
    assert!(memory.share(A, &key, B.workspace)?);
    let shared = run(
        &mut sessions,
        &mut memory,
        B.workspace,
        "explicit-share",
        "What about Aurora?",
        false,
    )?;
    assert_eq!(shared.memory, items);
    assert!(memory
        .search(
            MemoryScope {
                actor: "another-user",
                ..B
            },
            "Aurora",
            5
        )?
        .is_empty());
    assert!(!memory.forget(B, &key)?);
    assert!(memory.unshare(A, &key, B.workspace)?);
    assert!(memory.search(B, "Aurora", 5)?.is_empty());
    assert!(memory.forget(A, &key)?);
    assert!(memory.search(A, "Aurora", 5)?.is_empty());
    assert_eq!(request(&sessions, "explicit-share")?.memory, items);
    Ok(())
}

fn run(
    store: &mut Store,
    memory: &mut MemoryStore,
    workspace: &str,
    session: &str,
    text: &str,
    capture: bool,
) -> Result<model::Request, Failure> {
    store.open_session(session, OWNER)?;
    store.enqueue_owned(
        &Message {
            session,
            actor: OWNER,
            id: "one",
            payload: text.as_bytes(),
        },
        1,
    )?;
    store.activate(session, 1)?;
    let mut provider = Scripted::new(
        "memory-test",
        [Response {
            prompt_revision: None,
            cache_trace: None,
            update: harness_runtime::model::ModelUpdate::default(),
            native_output: None,
            schema: model::SCHEMA,
            request_id: "fixture".to_owned(),
            model: "memory-test".to_owned(),
            content: Content::Reply {
                text: "Observed.".to_owned(),
            },
            usage: Usage {
                input_tokens: 1,
                output_tokens: 1,
                cached_input_tokens: 0,
                cache_write_tokens: None,
            },
        }],
    );
    let result = Worker::new(Limits::default())?.run_next_with_context(
        store,
        &mut provider,
        &mut Gateway::new(),
        &|| 2,
        RunOptions {
            finalizer: None,
            stopping: &|| false,
            on_draft: None,
        },
        ContextOptions {
            triage: None,
            memory: Some(MemoryContext {
                store: memory,
                workspace,
                retrieve: 4,
                capture,
            }),
        },
    )?;
    assert_eq!(result, Outcome::Finished);
    request(store, session)
}

fn request(store: &Store, session: &str) -> Result<model::Request, Failure> {
    let event = store
        .events(session, 0)?
        .into_iter()
        .find(|event| event.kind == EventKind::ModelInput)
        .ok_or("Expected a recorded model input")?;
    Ok(serde_json::from_slice(
        &store.payload(&event.payload_digest)?,
    )?)
}

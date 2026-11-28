use crate::app::{rpc_error, store_error};
use harness_runtime::model;
use harness_store::{Event, EventKind, Store};
use rexy_protocol::{ActivityItem, ActivityRecord, EventItem, RemoteError, WorkStep};

pub(crate) fn current(
    store: &Store,
    session: &str,
    streaming: bool,
) -> Result<Option<WorkStep>, RemoteError> {
    let work = store
        .active_work(session, crate::now_ms())
        .map_err(|error| store_error(&error))?;
    Ok(work.map(|work| {
        if let Some(name) = work.tool {
            WorkStep::Tool { name }
        } else if streaming && work.awaiting_model {
            WorkStep::WritingReply
        } else if work.awaiting_model {
            WorkStep::WaitingForModel
        } else {
            WorkStep::Preparing
        }
    }))
}

pub(crate) fn project(
    store: &Store,
    session: &str,
    event: &Event,
    projected: Option<&EventItem>,
) -> Result<Option<ActivityRecord>, RemoteError> {
    let sequence = event.sequence;
    let (turn, item) = match event.kind {
        EventKind::ToolResult => {
            let (Some(id), Some(EventItem::Tool { name, outcome })) = (&event.action_id, projected)
            else {
                return Ok(None);
            };
            let turn = store
                .tool_source(session, id)
                .map_err(|error| store_error(&error))?;
            (
                turn.unwrap_or(sequence),
                ActivityItem::Tool {
                    name: name.clone(),
                    outcome: *outcome,
                },
            )
        }
        EventKind::MemoryCaptured => {
            let bytes = store
                .payload(&event.payload_digest)
                .map_err(|error| store_error(&error))?;
            let turn = std::str::from_utf8(&bytes)
                .ok()
                .and_then(|text| text.parse().ok())
                .ok_or_else(|| rpc_error(-32603, "Invalid memory save record"))?;
            (turn, ActivityItem::MemorySaved)
        }
        EventKind::ModelInput => return memory_context(store, event, session),
        _ => return Ok(None),
    };
    Ok(Some(ActivityRecord {
        sequence,
        turn: if turn > 0 { turn } else { sequence },
        item,
    }))
}

fn memory_context(
    store: &Store,
    event: &Event,
    session: &str,
) -> Result<Option<ActivityRecord>, RemoteError> {
    let Some(turn) = store
        .model_source(session, event.sequence)
        .map_err(|error| store_error(&error))?
    else {
        return Ok(None);
    };
    let bytes = store
        .payload(&event.payload_digest)
        .map_err(|error| store_error(&error))?;
    let Ok(request) = serde_json::from_slice::<model::Request>(&bytes) else {
        // Embedding hosts can record their own request formats.
        return Ok(None);
    };
    let count = request.memory.len();
    Ok((count > 0).then_some(ActivityRecord {
        sequence: event.sequence,
        turn: if turn > 0 { turn } else { event.sequence },
        item: ActivityItem::MemoryContext { count },
    }))
}

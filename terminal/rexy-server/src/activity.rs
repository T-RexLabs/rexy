use crate::app::{rpc_error, store_error};
use harness_runtime::model;
use harness_store::{Event, EventKind, Store};
use rexy_protocol::{
    ActivityItem, ActivityPage, ActivityRecord, EventItem, RemoteError, TaskStage,
    ToolCallActivity, ToolOutcome, WorkStep,
};
use serde_json::Value;

const OUTPUT_BYTES: u32 = 65_536;

#[derive(Default)]
struct CurrentWork {
    step: Option<WorkStep>,
    started_at_ms: Option<i64>,
    task_stage: Option<TaskStage>,
}

pub(crate) fn page(
    store: &Store,
    session: &str,
    streaming: Option<bool>,
    summarizing: bool,
    records: Vec<ActivityRecord>,
    tool_calls: Vec<ToolCallActivity>,
) -> Result<ActivityPage, RemoteError> {
    let active = match streaming {
        Some(streaming) => current(store, session, streaming)?,
        None => CurrentWork::default(),
    };
    Ok(ActivityPage {
        summarizing: summarizing && matches!(active.step, Some(WorkStep::Preparing)),
        work: active.step,
        task_stage: active.task_stage,
        work_started_at_ms: active.started_at_ms,
        records,
        tool_calls,
    })
}

fn current(store: &Store, session: &str, streaming: bool) -> Result<CurrentWork, RemoteError> {
    let work = store
        .active_work(session, crate::now_ms())
        .map_err(|error| store_error(&error))?;
    let Some(work) = work else {
        return Ok(CurrentWork::default());
    };
    let step = if let Some(name) = work.tool {
        WorkStep::Tool {
            name,
            id: work.tool_id,
        }
    } else if streaming && work.awaiting_model {
        WorkStep::WritingReply
    } else if work.awaiting_model {
        WorkStep::WaitingForModel
    } else {
        WorkStep::Preparing
    };
    let task_stage = if matches!(step, WorkStep::Preparing) {
        if work.handling_response.as_deref() == Some("task_request") {
            Some(TaskStage::Reviewing)
        } else if work.verifying_contract.as_deref() == Some(rexy_server::task_rules::CONTRACT) {
            Some(TaskStage::Verifying)
        } else {
            None
        }
    } else {
        None
    };
    let started = store
        .turn_started_at(session, i64::MAX)
        .map_err(|error| store_error(&error))?;
    Ok(CurrentWork {
        step: Some(step),
        started_at_ms: started,
        task_stage,
    })
}

pub(crate) fn elapsed(
    store: &Store,
    session: &str,
    event: &Event,
    item: &EventItem,
) -> Result<Option<u64>, RemoteError> {
    let reply = event.kind == EventKind::ModelOutput && matches!(item, EventItem::Assistant { .. });
    let paused = matches!(item, EventItem::Suspended { reason, .. } if reason == "user_paused");
    if !reply && !paused {
        return Ok(None);
    }
    let mut started = store
        .turn_started_at(session, event.sequence)
        .map_err(|error| store_error(&error))?;
    if paused && started.is_none() {
        // A provider can finish while the pause is in flight. If a reply
        // immediately precedes the stop, include the turn it just closed.
        started = store
            .turn_started_at(session, event.sequence - 1)
            .map_err(|error| store_error(&error))?;
    }
    Ok(started
        .and_then(|start| event.at_ms.checked_sub(start))
        .and_then(|elapsed| u64::try_from(elapsed).ok()))
}

pub(crate) fn project(
    store: &Store,
    edits: &crate::edits::Edits,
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
            let edit = if matches!(outcome, ToolOutcome::Succeeded)
                && matches!(
                    name.as_str(),
                    "workspace.edit" | "workspace.replace" | "workspace.apply_patch"
                ) {
                edits
                    .action_state(session, id)
                    .map_err(|_| rpc_error(-32603, "Cannot read edit status"))?
            } else {
                None
            };
            let (outcome, summary) = if let Some((_, state)) = edit {
                (*outcome, Some(state.label().to_owned()))
            } else {
                result_activity(store, event, name, *outcome)?
            };
            (
                turn.unwrap_or(sequence),
                ActivityItem::Tool {
                    name: name.clone(),
                    outcome,
                    call_id: Some(id.clone()),
                    edit_id: edit.map(|(id, _)| id),
                    summary,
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

pub(crate) fn dispatch(
    store: &Store,
    session: &str,
    event: &Event,
) -> Result<Option<ToolCallActivity>, RemoteError> {
    let Some(id) = &event.action_id else {
        return Ok(None);
    };
    let name = if event.goal_id.is_some() {
        store
            .action(id)
            .map(|action| action.map(|action| action.tool))
    } else {
        store
            .turn_action(id)
            .map(|action| action.map(|action| action.tool))
    };
    let Some(name) = name.map_err(|error| store_error(&error))? else {
        return Ok(None);
    };
    let turn = store
        .tool_source(session, id)
        .map_err(|error| store_error(&error))?;
    let label = call_label(store, event, &name)?;
    Ok(Some(ToolCallActivity {
        sequence: event.sequence,
        turn: turn.filter(|turn| *turn > 0).unwrap_or(event.sequence),
        id: id.clone(),
        name,
        label,
    }))
}

fn call_label(store: &Store, event: &Event, name: &str) -> Result<Option<String>, RemoteError> {
    if name == crate::program::PIN.name {
        return Ok(Some("Run Lua program".into()));
    }
    if !matches!(
        name,
        "workspace.list"
            | "workspace.read"
            | "workspace.search"
            | "library.query"
            | "library.write"
            | "knowledge.discover"
            | "knowledge.init"
            | "knowledge.list"
            | "knowledge.find"
            | "knowledge.search"
            | "knowledge.read"
            | "knowledge.outline"
            | "knowledge.edit"
            | "knowledge.save"
            | "knowledge.open"
            | "web.search"
            | "web.fetch"
            | "workspace.git"
            | "workspace.edit"
            | "workspace.replace"
            | "workspace.apply_patch"
            | "workspace.command"
            | "workspace.command_result"
            | "session.search_context"
            | "session.tool_result"
            | "session.task_draft"
    ) {
        return Ok(None);
    }
    let bytes = store
        .payload(&event.payload_digest)
        .map_err(|error| store_error(&error))?;
    let Ok(args) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok(None);
    };
    Ok(argument_label(name, &args))
}

fn argument_label(name: &str, args: &Value) -> Option<String> {
    let path = || args["path"].as_str().map(short_text);
    let collection = || args["name"].as_str().map(short_text);
    match name {
        "library.query" | "library.write" => Some(
            match args["operation"].as_str()? {
                "discover" => "List enabled knowledge bases",
                "tags" => "Count page tags",
                "links" => "Check page links",
                "outline" => "List subpages",
                "read" => "Read Library page",
                "save" => "Create Library page",
                "move" => "Move Library page",
                "metadata" => "Update page properties",
                "edit" => "Edit Library page",
                _ => "Search Library pages",
            }
            .into(),
        ),
        "knowledge.discover" => Some("Discover knowledge directories".into()),
        "knowledge.init" => Some("Workspace knowledge setup".into()),
        "knowledge.list" => Some(format!("List knowledge in {}", collection()?)),
        "knowledge.find" => {
            let mut target = collection()?;
            if let Some(path) = path() {
                target.push(':');
                target.push_str(&path);
            }
            let query = short_text(args["query"].as_str()?);
            Some(format!("Search {target} for \"{query}\""))
        }
        "knowledge.read" => Some(format!("Read {}:{}", collection()?, path()?)),
        "knowledge.outline" => Some(format!("Outline {}:{}", collection()?, path()?)),
        "knowledge.edit" => Some(format!("Edit {}:{}", collection()?, path()?)),
        "knowledge.save" => Some(format!("Save {}:{}", collection()?, path()?)),
        "knowledge.search" => Some(format!(
            "Search project docs for \"{}\"",
            short_text(args["query"].as_str()?)
        )),
        "knowledge.open" => Some(format!("Open {}", passage_location(args)?)),
        "workspace.list" => path().map(|path| format!("List {path}")),
        "workspace.read" if args["format"] == "revision" => {
            path().map(|path| format!("Check {path}"))
        }
        "workspace.read" => path().map(|path| format!("Read {path}")),
        "workspace.search" => path().map(|path| {
            args["query"].as_str().map_or_else(
                || format!("Search in {path}"),
                |query| format!("Search for \"{}\" in {path}", short_text(query)),
            )
        }),
        "web.search" => args["query"]
            .as_str()
            .map(|query| format!("Search web for \"{}\"", short_text(query))),
        "web.fetch" => args["url"]
            .as_str()
            .map(|url| format!("Read web page {}", short_text(url))),
        "workspace.git" => args["operation"].as_str().map(|operation| {
            let directory = args["directory"].as_str().unwrap_or(".");
            format!("Git {} in {}", short_text(operation), short_text(directory))
        }),
        "workspace.edit" | "workspace.replace" => path().map(|path| format!("Edit {path}")),
        "workspace.apply_patch" => Some("Apply workspace patch".into()),
        "workspace.command" => args["argv"][0].as_str().map(|program| {
            let program = short_text(program);
            if args["preview"] == false {
                format!("Run {program}")
            } else {
                format!("Request command review for {program}")
            }
        }),
        "workspace.command_result" => args["id"]
            .as_i64()
            .map(|id| format!("Read command #{id} result")),
        "session.search_context" => args["query"]
            .as_str()
            .map(|query| format!("Search saved context for \"{}\"", short_text(query))),
        "session.task_draft" => args["sequence"]
            .as_i64()
            .map(|sequence| format!("Read task proposal #{sequence}")),
        "session.tool_result" => args["sequence"]
            .as_i64()
            .map(|sequence| format!("Retrieve saved result #{sequence}"))
            .or_else(|| {
                args["tool"]
                    .as_str()
                    .map(|tool| format!("Retrieve saved result for {}", short_text(tool)))
            }),
        _ => None,
    }
}

fn result_activity(
    store: &Store,
    event: &Event,
    name: &str,
    outcome: ToolOutcome,
) -> Result<(ToolOutcome, Option<String>), RemoteError> {
    let workspace_read = matches!(
        name,
        "workspace.list" | "workspace.read" | "workspace.search"
    );
    if matches!(outcome, ToolOutcome::Succeeded)
        && !workspace_read
        && !matches!(
            name,
            "tools.execute"
                | "knowledge.find"
                | "knowledge.search"
                | "knowledge.save"
                | "knowledge.edit"
                | "workspace.command"
                | "workspace.command_result"
                | "workspace.edit"
                | "workspace.replace"
                | "workspace.apply_patch"
        )
    {
        return Ok((outcome, None));
    }
    let bytes = store
        .payload(&event.payload_digest)
        .map_err(|error| store_error(&error))?;
    let Ok(result) = serde_json::from_slice::<Value>(&bytes) else {
        return Ok((outcome, None));
    };
    if matches!(outcome, ToolOutcome::Succeeded) && name == "workspace.command" {
        return Ok(command_activity(&result));
    }
    let summary = match outcome {
        ToolOutcome::Failed | ToolOutcome::Unknown => {
            result["code"].as_str().map(|code| match code {
                "invalid_revision_use_64_lowercase_hex_from_workspace.read" => {
                    "Invalid file revision · read the file again".into()
                }
                "delegation_declined_continue_alone" => "Declined".into(),
                "program_source_changed" => "Use one data source per program".into(),
                "program_tool_denied" | "program_tool_not_offered" => {
                    "Read not permitted in this program".into()
                }
                "program_read_failed" => "A nested read failed".into(),
                "program_lua_syntax" => "Invalid Lua syntax".into(),
                "program_invalid_escape" => "Invalid Lua escape sequence".into(),
                "program_invalid_row" => "Invalid table header, quoting or field count".into(),
                "lua_script_failed" => "Lua execution error".into(),
                "program_instruction_limit" => "Lua instruction limit reached".into(),
                "program_call_limit" | "lua_call_limit" => "Read limit reached".into(),
                "program_output_limit" | "lua_output_limit" => "Result too large".into(),
                "superseded_by_new_instruction" => "Skipped after your correction".into(),
                "workspace_path_unavailable" => "Path unavailable".into(),
                "workspace_file_too_large" => "File exceeds the read limit".into(),
                "workspace_file_not_text" => "File is not supported text".into(),
                "workspace_read_interrupted" => "Read interrupted".into(),
                "workspace_staging_exceeds_16384_entries" => {
                    "Snapshot exceeds 16,384 entries".into()
                }
                "workspace_staging_file_exceeds_64_mib" => "Snapshot file exceeds 64 MiB".into(),
                "workspace_staging_total_exceeds_384_mib" => "Snapshot exceeds 384 MiB".into(),
                "workspace_staging_limit" => "Workspace exceeds snapshot limits".into(),
                "workspace_staging_interrupted" => "Workspace staging interrupted".into(),
                "workspace_staging_storage_full" => "Temporary storage is full".into(),
                _ => short_text(code).replace('_', " "),
            })
        }
        ToolOutcome::Succeeded if workspace_read => workspace_summary(name, &result),
        ToolOutcome::Succeeded => match name {
            "knowledge.find" | "knowledge.search" => knowledge_hits(&result),
            "knowledge.save" if result["created"] == true => Some("Note created".into()),
            "knowledge.save" | "knowledge.edit" => Some("Note updated".into()),
            "tools.execute" if result["reused"].is_i64() => Some("Reused verified result".into()),
            "tools.execute" => result["reads"].as_array().map(|reads| match reads.len() {
                1 => "1 read".into(),
                count => format!("{count} reads"),
            }),
            "workspace.edit" | "workspace.replace" if result["state"] == "applied" => {
                Some("Edit applied".into())
            }
            "workspace.edit" | "workspace.replace" | "workspace.apply_patch"
                if result["approval_required"] == true =>
            {
                Some("Review requested".into())
            }
            "workspace.apply_patch" if result["state"] == "applied" => Some("Patch applied".into()),
            "workspace.command_result" => result["state"].as_str().map(short_text),
            _ => None,
        },
    };
    Ok((outcome, summary))
}

fn command_activity(result: &Value) -> (ToolOutcome, Option<String>) {
    let output = &result["output"];
    let exit_code = output["exit_code"].as_i64();
    match (
        result["approval_required"].as_bool(),
        result["state"].as_str(),
    ) {
        (Some(true), _) => (ToolOutcome::Succeeded, Some("Review requested".into())),
        (Some(false), Some("failed")) => {
            let detail = output["detail"].as_str();
            let summary = match (exit_code, detail) {
                (Some(code), Some(crate::sandbox::COMMAND_EXIT_ERROR) | None) if code != 0 => {
                    let reason = match output["recovery"]["kind"].as_str() {
                        Some("cargo_offline_cache") => "Cargo dependency unavailable offline",
                        Some("missing_tool") => "Tool unavailable",
                        Some("dependency_cache") => "Dependency cache is read-only",
                        Some("sandbox_start") => "Sandbox startup denied",
                        Some("terminal_unavailable") => "Terminal creation denied",
                        Some("lua_confinement") => "Lua sandbox check failed",
                        _ => return (ToolOutcome::Failed, Some(format!("Exit code {code}"))),
                    };
                    Some(reason.into())
                }
                (_, detail) => detail.map(short_text),
            };
            (ToolOutcome::Failed, summary)
        }
        (Some(false), Some("cancelled")) => (ToolOutcome::Failed, Some("Command cancelled".into())),
        (Some(false), Some("rejected")) => (
            ToolOutcome::Failed,
            result["reason"]
                .as_str()
                .map(short_text)
                .or_else(|| Some("Command refused".into())),
        ),
        (Some(false), Some("succeeded")) => (ToolOutcome::Succeeded, Some("Exit code 0".into())),
        _ => (ToolOutcome::Succeeded, None),
    }
}

fn passage_location(citation: &Value) -> Option<String> {
    let path = short_text(citation["path"].as_str()?);
    let first = citation["first"].as_u64()?;
    let last = citation["last"].as_u64()?;
    if first == last {
        Some(format!("{path}:{first}"))
    } else {
        Some(format!("{path}:{first}–{last}"))
    }
}

fn knowledge_hits(result: &Value) -> Option<String> {
    let count = result["items"]
        .as_array()
        .or_else(|| result["citations"].as_array())?
        .len();
    let mut summary = if count == 1 {
        "1 hit".to_owned()
    } else {
        format!("{count} hits")
    };
    if result["incomplete"] == true {
        summary.push_str(" · partial coverage");
    }
    if result["truncated"] == true {
        summary.push_str(" · more hits omitted");
    }
    Some(summary)
}

fn workspace_summary(name: &str, result: &Value) -> Option<String> {
    if name == "workspace.read" && result["checked_revision"].is_string() {
        return Some("Checked file version".into());
    }
    let summary = if name == "workspace.read" && result["text"].is_string() {
        match (result["first"].as_u64(), result["last"].as_u64()) {
            (Some(first), Some(last)) if first != last => format!("Lines {first}–{last}"),
            (Some(line), Some(_)) => format!("Line {line}"),
            _ => "No lines returned".into(),
        }
    } else {
        item_summary(name, result["items"].as_array()?)?
    };
    if result["truncated"] == true {
        return Some(format!("{summary} (partial result)"));
    }
    Some(summary)
}

fn item_summary(name: &str, items: &[Value]) -> Option<String> {
    Some(match (name, items) {
        ("workspace.read", []) => "No lines returned".into(),
        ("workspace.read", [line]) => format!("Line {}", line["line"].as_u64()?),
        ("workspace.read", [first, .., last]) => {
            format!(
                "Lines {}–{}",
                first["line"].as_u64()?,
                last["line"].as_u64()?
            )
        }
        ("workspace.list", [_]) => "1 entry".into(),
        ("workspace.list", _) => format!("{} entries", items.len()),
        (_, [_]) => "1 match".into(),
        (_, _) => format!("{} matches", items.len()),
    })
}

fn short_text(text: &str) -> String {
    let mut chars = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch });
    let mut short: String = chars.by_ref().take(96).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

pub(crate) fn output(store: &Store, session: &str, sequence: i64) -> Result<String, RemoteError> {
    let Some((bytes, clipped)) = store
        .recorded_tool_output(session, sequence, OUTPUT_BYTES)
        .map_err(|error| store_error(&error))?
    else {
        return Err(rpc_error(-32002, "Recorded tool output is unavailable"));
    };
    let pretty = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| serde_json::to_string_pretty(&value).ok());
    let mut text = pretty.unwrap_or_else(|| String::from_utf8_lossy(&bytes).into_owned());
    if clipped || text.len() > OUTPUT_BYTES as usize {
        let mut end = text.len().min(OUTPUT_BYTES as usize);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str("\n[Display limit reached]");
    }
    Ok(text)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knowledge_activity_labels_show_query_and_location() {
        let query = serde_json::json!({"name":"team","query":"Ctrl+S"});
        let file_query = serde_json::json!({"name":"shared","path":"failover.md","query":"Ctrl+S"});
        let citation = serde_json::json!({"path":"docs/rexy.md","first":199,"last":201});
        assert_eq!(
            argument_label("knowledge.find", &query).as_deref(),
            Some("Search team for \"Ctrl+S\"")
        );
        assert_eq!(
            argument_label("knowledge.find", &file_query).as_deref(),
            Some("Search shared:failover.md for \"Ctrl+S\"")
        );
        assert_eq!(
            argument_label("knowledge.open", &citation).as_deref(),
            Some("Open docs/rexy.md:199–201")
        );
        assert_eq!(
            passage_location(&citation).as_deref(),
            Some("docs/rexy.md:199–201")
        );
    }

    #[test]
    fn knowledge_open_activity_shows_the_location_once() -> Result<(), Box<dyn std::error::Error>> {
        let store = Store::open(":memory:")?;
        let result = Event {
            sequence: 2,
            schema_version: 1,
            run_id: 1,
            kind: EventKind::ToolResult,
            actor: None,
            message_id: None,
            at_ms: 0,
            // A successful open does not need to load the result payload for its summary.
            payload_digest: String::new(),
            goal_id: None,
            action_id: None,
        };
        let (outcome, summary) =
            result_activity(&store, &result, "knowledge.open", ToolOutcome::Succeeded)
                .map_err(|error| error.message)?;
        assert!(matches!(outcome, ToolOutcome::Succeeded));

        for (first, last, expected) in [
            (3, 3, "Open docs/runbook.md:3 · Done"),
            (3, 5, "Open docs/runbook.md:3–5 · Done"),
        ] {
            let args = serde_json::json!({"path":"docs/runbook.md", "first":first, "last":last});
            let label = argument_label("knowledge.open", &args).ok_or("Missing call label")?;
            // Expanded activity appends the summary, or “Done” when there is none.
            let detail = format!("{label} · {}", summary.as_deref().unwrap_or("Done"));
            assert_eq!(detail, expected);
        }
        Ok(())
    }

    #[test]
    fn knowledge_activity_distinguishes_coverage_from_omitted_hits() {
        for (incomplete, truncated, expected) in [
            (false, false, "1 hit"),
            (true, false, "1 hit · partial coverage"),
            (false, true, "1 hit · more hits omitted"),
            (true, true, "1 hit · partial coverage · more hits omitted"),
        ] {
            let result =
                serde_json::json!({"items":[{}],"incomplete":incomplete,"truncated":truncated});
            assert_eq!(knowledge_hits(&result).as_deref(), Some(expected));
        }
    }

    #[test]
    fn verification_cache_miss_identifies_why_the_check_could_not_run() {
        let output = serde_json::json!({
            "approval_required": false,
            "state": "failed",
            "output": {
                "exit_code": 2,
                "detail": crate::sandbox::COMMAND_EXIT_ERROR,
                "recovery": {"kind":"cargo_offline_cache"}
            }
        });
        let (outcome, summary) = command_activity(&output);
        assert!(matches!(outcome, ToolOutcome::Failed));
        assert_eq!(
            summary.as_deref(),
            Some("Cargo dependency unavailable offline")
        );
    }

    #[test]
    fn command_failure_prefers_a_runner_diagnostic_to_an_exit_code() {
        let output = serde_json::json!({
            "approval_required": false,
            "state": "failed",
            "output": {
                "exit_code": 0,
                "detail": "Command completed but output publication stopped.",
            },
        });
        let (outcome, summary) = command_activity(&output);
        assert!(matches!(outcome, ToolOutcome::Failed));
        assert_eq!(
            summary.as_deref(),
            Some("Command completed but output publication stopped.")
        );
    }
}

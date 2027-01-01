//! A program runs inside one model proposal. Its reads have individual action
//! records, but only the parent's result belongs in the provider conversation.

mod previous;

use super::{refusal_code, turn_call, Error, Run, Screen};
use crate::{
    gateway::{self, Dispatch, Outcome, ProgramAccess, ProgramHost, ProgramLimits, ToolProgram},
    model::{Request, TurnProposal},
};
use harness_store::{ActionOutcome, ActionState, ModelTurn, TurnAction};
use serde_json::{json, Value};

struct Reads<'a, 'run, 'tool> {
    run: &'a mut Run<'run, 'tool>,
    request: &'a Request,
    turn: &'a ModelTurn,
    parent: &'a str,
    deadline: i64,
    limits: ProgramLimits,
    bytes_left: usize,
    source: Option<String>,
    sequences: Vec<i64>,
    failure: Option<Outcome>,
    details: Value,
    pending: Vec<Continuation>,
    checked_previous: bool,
    error: Option<Error>,
}

impl Run<'_, '_> {
    pub(super) fn execute_program(
        &mut self,
        parent: &str,
        request: &Request,
        turn: &ModelTurn,
        arguments: &Value,
        program: &dyn ToolProgram,
        argument_bytes: usize,
    ) -> Result<bool, Error> {
        let limits = program.limits().bounded();
        let deadline = self
            .deadline
            .min((self.clock)().saturating_add(i64::from(limits.duration_ms)));
        let mut reads = Reads {
            run: self,
            request,
            turn,
            parent,
            deadline,
            limits,
            bytes_left: limits.max_total_read_bytes,
            source: None,
            sequences: Vec::new(),
            failure: None,
            details: json!({}),
            pending: Vec::new(),
            checked_previous: false,
            error: None,
        };
        let start = reads.run.gateway.timings.start();
        let result = if reads.cancelled() {
            Outcome::Failed("program_cancelled")
        } else {
            program.run(arguments, &mut reads)
        };
        let sample = start.map(|start| {
            let mut sample = gateway::Timing::new(
                turn.input_sequence,
                gateway::Operation::Program,
                start,
                true,
            );
            sample.tool("program", argument_bytes, false);
            sample
        });
        if let Some(error) = reads.error {
            return Err(error);
        }
        let mut details = reads.details;
        if !reads.pending.is_empty() {
            details["pending_pages"] = Value::Array(
                reads
                    .pending
                    .into_iter()
                    .map(|page| page.position)
                    .collect(),
            );
        }
        let mut original_size = None;
        let outcome = match reads.failure.unwrap_or(result) {
            Outcome::Succeeded(value) => {
                let mut output = details.clone();
                output["result"] = value;
                output["reads"] = json!(reads.sequences);
                let size = serde_json::to_vec(&output)?.len();
                if size > gateway::MAX_PAYLOAD_BYTES {
                    original_size = Some(size);
                    Outcome::Failed("program_output_limit")
                } else {
                    Outcome::Succeeded(output)
                }
            }
            other => other,
        };
        if let Outcome::Failed(code) = outcome {
            details["code"] = json!(code);
            if matches!(code, "program_output_limit" | "lua_output_limit") {
                details["max_result_bytes"] = json!(limits.max_result_bytes);
            }
            if let Some(hint) = recovery_hint(code) {
                details["hint"] = json!(hint);
            }
            if !reads.sequences.is_empty() {
                details["reads"] = json!(reads.sequences);
            }
            let bytes = serde_json::to_vec(&details)?;
            let record = ActionOutcome::Failed(&bytes);
            self.gateway.timings.result(
                self.lease.session(),
                sample,
                original_size.unwrap_or(bytes.len()),
                record,
            );
            self.store
                .record_turn_action_outcome(&self.lease, parent, record, (self.clock)())?;
            return Ok(false);
        }
        let action = gateway::record_sized_outcome(outcome, |record, bytes| {
            self.gateway
                .timings
                .result(self.lease.session(), sample, bytes, record);
            self.store
                .record_turn_action_outcome(&self.lease, parent, record, (self.clock)())
        })?;
        Ok(action.state == ActionState::Unknown)
    }
}

/// Only static advice crosses the program boundary. Never echo interpreter errors.
fn recovery_hint(code: &str) -> Option<&'static str> {
    Some(match code {
        "program_invalid_row" => "Check format, unique nonempty column names, quoting and field count. Do not report a partial total.",
        "program_use_paged_read" => "Use rexy.each_line or rexy.rows to scan all pages.",
        "program_invalid_escape" => r"Use Lua long strings for regex escapes, e.g. [=[a\.b]=], or use a direct search.",
        "program_lua_syntax" => "Check delimiters and quotes. Split the Lua body into lines or use a direct tool.",
        "lua_script_failed" => "Check missing fields and types. workspace.search and workspace.list return .items. Use a direct call to inspect the shape.",
        "program_output_limit" | "lua_output_limit" => "Use session.tool_result with the saved read sequences. Return selected fields or counts instead of a full batch. Check #rexy.json.encode(result) against max_result_bytes.",
        "program_instruction_limit" | "program_memory_limit" | "lua_deadline" => "Reduce the number of lines processed. Search first and read only matching ranges.",
        "lua_call_limit" | "program_call_limit" | "program_read_byte_limit" => "Split the scan. Count each page and batch member as a read. Continue from saved pages.",
        "program_tool_denied" | "program_tool_not_offered" => "Check rexy.tools.describe for allowed reads. Use a direct tool outside Lua only if offered and authorized.",
        "program_read_failed" => "Check the failed read and its cause. Reuse earlier reads by sequence and isolate uncertain paths.",
        _ => return None,
    })
}

impl ProgramHost for Reads<'_, '_, '_> {
    fn discover(&mut self, query: gateway::ProgramQuery) -> Result<Value, &'static str> {
        if self.failure.is_some() || self.error.is_some() || self.cancelled() {
            return Err("program_stopped");
        }
        let catalog: Vec<_> = self
            .request
            .turn_tools
            .iter()
            .filter_map(|tool| {
                let adapter = self.eligible(tool)?;
                match adapter.program_access() {
                    ProgramAccess::Denied | ProgramAccess::Read("") => return None,
                    ProgramAccess::Read(source)
                        if self.source.as_deref().is_some_and(|s| s != source) =>
                    {
                        return None
                    }
                    _ => {}
                }
                Some(gateway::ToolSummary {
                    name: tool.name.clone(),
                    version: tool.version.clone(),
                    description: super::tools::describe(
                        adapter,
                        self.run.store,
                        self.run.lease.session(),
                    ),
                    arguments: adapter.argument_schema(),
                })
            })
            .collect();
        let value = gateway::program_catalog(&catalog, query)?;
        let size = value.to_string().len();
        if size > gateway::MAX_PAYLOAD_BYTES || size > self.bytes_left {
            self.failure = Some(Outcome::Failed("program_read_byte_limit"));
            return Err("program_read_byte_limit");
        }
        self.bytes_left -= size;
        Ok(value)
    }

    fn previous(&mut self) -> Result<Value, &'static str> {
        if self.checked_previous
            || self.failure.is_some()
            || self.error.is_some()
            || self.cancelled()
        {
            return Ok(Value::Null);
        }
        self.checked_previous = true;
        self.checked_result().map_err(|error| {
            self.error = Some(error);
            "program_stopped"
        })
    }

    fn failure_line(&mut self, line: u32) {
        self.details["line"] = json!(line);
    }

    fn nested_field_warning(&mut self) {
        self.details["warning"] = json!("A missing field was found inside a nested object. Verify the requested field paths before using this result.");
    }

    fn cancelled(&self) -> bool {
        (self.run.clock)() >= self.deadline || !matches!(self.run.stop_requested(), Ok(None))
    }

    fn read(&mut self, calls: &[TurnProposal]) -> Result<Vec<Value>, &'static str> {
        if self.failure.is_some() || self.error.is_some() {
            return Err("program_stopped");
        }
        match self.dispatch(calls) {
            Ok(values) if self.failure.is_none() => Ok(values),
            Ok(_) => Err("program_read_failed"),
            Err(error) => {
                self.error = Some(error);
                Err("program_stopped")
            }
        }
    }
}

impl Reads<'_, '_, '_> {
    // A name supplied by Lua cannot enlarge the saved request or replace its pin.
    fn eligible(&self, tool: &super::TurnToolDefinition) -> Option<&dyn gateway::TurnTool> {
        let adapter = self
            .run
            .gateway
            .approved_turn_adapter(gateway::Capability {
                name: &tool.name,
                version: &tool.version,
            })?;
        let store = &*self.run.store;
        let session = self.run.lease.session();
        let exposure = adapter.exposure(store, session);
        if matches!(
            exposure,
            gateway::Exposure::Hidden | gateway::Exposure::Discovery
        ) || !self.run.gateway.tool_allowed(store, session, &tool.name)
            || !adapter.available_for(store, session)
            || (tool.deferred
                && !(tool.program_deferred
                    && exposure == gateway::Exposure::Extension
                    && adapter.allow_deferred_program_calls()))
        {
            return None;
        }
        Some(adapter)
    }

    fn fail(&mut self, code: &'static str) -> Vec<Value> {
        self.failure = Some(Outcome::Failed(code));
        Vec::new()
    }

    fn dispatch(&mut self, calls: &[TurnProposal]) -> Result<Vec<Value>, Error> {
        if calls.is_empty()
            || calls.len() > self.limits.max_batch
            || self.sequences.len() + calls.len() > self.limits.max_reads
        {
            return Ok(self.fail("program_call_limit"));
        }
        if !self.run.continuous {
            let count = u32::try_from(calls.len()).map_err(|_| Error::Limits)?;
            let Some(left) = self.run.tools_left.checked_sub(count) else {
                return Ok(self.fail("tool_call_limit"));
            };
            self.run.tools_left = left;
        }

        // Screen the whole batch before dispatch. A concurrent adapter alone
        // does not grant access to data from another source.
        let ids: Vec<_> = (0..calls.len())
            .map(|index| format!("{}:read:{}", self.parent, self.sequences.len() + index))
            .collect();
        let mut batch = Vec::new();
        let mut concurrent = true;
        for (id, proposal) in ids.iter().zip(calls) {
            let Some(tool) = self
                .request
                .turn_tools
                .iter()
                .find(|tool| tool.name == proposal.name)
            else {
                return Ok(self.fail("program_tool_not_offered"));
            };
            let mut call = turn_call(
                id,
                self.turn.input_sequence,
                tool,
                proposal,
                self.run.discovery_source(),
            );
            call.grant.program_parent = Some(self.parent);
            let Some(adapter) = self.eligible(tool) else {
                return Ok(self.fail("program_tool_not_offered"));
            };
            concurrent &= adapter.concurrent_read().is_some();
            match adapter.program_access() {
                ProgramAccess::Denied | ProgramAccess::Read("") => {
                    return Ok(self.fail("program_tool_denied"));
                }
                ProgramAccess::Read(source) => {
                    let source = source.to_owned();
                    if self.source.get_or_insert_with(|| source.clone()) != &source {
                        return Ok(self.fail("program_source_changed"));
                    }
                }
                ProgramAccess::Pure => {}
            }
            if !concurrent && calls.len() > 1 {
                return Ok(self.fail("program_requires_sequential_reads"));
            }
            if let Screen::Refused(code, _) =
                self.run
                    .screen_selected_call(self.request, self.turn, proposal, &call)?
            {
                return Ok(self.fail(code));
            }
            batch.push(call);
        }
        if self.cancelled() {
            return Ok(self.fail("program_cancelled"));
        }

        let run = &mut *self.run;
        let results = if concurrent {
            run.gateway
                .execute_turn_reads(run.store, &run.lease, &batch, run.clock, self.deadline)
        } else {
            let call = &batch[0];
            let result = run.gateway.execute_turn_tool(
                run.store,
                &run.lease,
                &call.grant,
                &call.call,
                run.clock,
                self.deadline,
            );
            match result {
                Ok(Dispatch::Recorded(action)) => vec![Ok(action)],
                Ok(Dispatch::Program(..)) => return Err(Error::Protocol),
                Err(error) => vec![Err(error)],
            }
        };
        self.collect(calls, results)
    }

    fn collect(
        &mut self,
        calls: &[TurnProposal],
        results: Vec<Result<TurnAction, gateway::Error>>,
    ) -> Result<Vec<Value>, Error> {
        let mut values = Vec::new();
        let start = self.sequences.len() + 1;
        for (index, (call, result)) in calls.iter().zip(results).enumerate() {
            match result {
                Ok(action) if action.state == ActionState::Succeeded => {
                    let (sequence, bytes) = self
                        .run
                        .store
                        .program_read_result(self.parent, &action.id)?;
                    // The action is durable even if the remaining budget cannot deliver it.
                    let Some(remaining) = self.bytes_left.checked_sub(bytes.len()) else {
                        self.failure
                            .get_or_insert(Outcome::Failed("program_read_byte_limit"));
                        continue;
                    };
                    self.bytes_left = remaining;
                    self.sequences.push(sequence);
                    let page = serde_json::from_slice(&bytes)?;
                    if call.name == "workspace.read" {
                        Continuation::observe(&mut self.pending, &call.arguments, &page, sequence);
                    }
                    values.push(page);
                }
                Ok(action) if action.state == ActionState::Failed => {
                    if self.failure.is_none() {
                        let (sequence, bytes) = self
                            .run
                            .store
                            .program_read_result(self.parent, &action.id)?;
                        let failure: Value = serde_json::from_slice(&bytes)?;
                        self.details["read_index"] = json!(start + index);
                        self.details["sequence"] = json!(sequence);
                        if let Some(code) = failure["code"].as_str().filter(|s| {
                            s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
                        }) {
                            self.details["cause"] = json!(code);
                        }
                        self.failure = Some(Outcome::Failed("program_read_failed"));
                    }
                }
                Ok(_) => self.failure = Some(Outcome::Unknown("program_read_unknown")),
                Err(error) => {
                    self.failure
                        .get_or_insert(Outcome::Failed(refusal_code(error)?));
                }
            }
        }
        Ok(values)
    }
}

// Only a continuation at the exact position and revision closes a page.
// Expose its saved sequence, never a path or text selected by a child read.
struct Continuation {
    path: Value,
    position: Value,
}

impl Continuation {
    fn observe(pending: &mut Vec<Self>, args: &Value, page: &Value, sequence: i64) {
        pending.retain(|p| {
            !(p.path == args["path"]
                && p.position["revision"] == args["revision"]
                && p.position["first"] == args["first"]
                && p.position["offset"] == args["offset"].as_u64().unwrap_or(0))
        });
        if page["next"].is_object() {
            let mut position = page["next"].clone();
            position["sequence"] = json!(sequence);
            position["revision"] = page["revision"].clone();
            pending.push(Self {
                path: args["path"].clone(),
                position,
            });
        }
    }
}

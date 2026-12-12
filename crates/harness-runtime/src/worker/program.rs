//! A program runs inside one model proposal. Its reads have individual action
//! records, but only the parent's result belongs in the provider conversation.

use super::{advertised_turn_tool, refusal_code, turn_call, Error, Run, Screen};
use crate::{
    gateway::{self, Dispatch, Outcome, ProgramHost, ToolProgram},
    model::{Request, TurnProposal},
};
use harness_store::{ActionState, ModelTurn, TurnAction};
use serde_json::{json, Value};

const MAX_READS: usize = 32;
const MAX_BATCH: usize = 8;
const MAX_DURATION_MS: i64 = 10_000;

struct Reads<'a, 'run, 'tool> {
    run: &'a mut Run<'run, 'tool>,
    request: &'a Request,
    turn: &'a ModelTurn,
    parent: &'a str,
    deadline: i64,
    source: Option<String>,
    sequences: Vec<i64>,
    failure: Option<Outcome>,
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
    ) -> Result<bool, Error> {
        let deadline = self
            .deadline
            .min((self.clock)().saturating_add(MAX_DURATION_MS));
        let mut reads = Reads {
            run: self,
            request,
            turn,
            parent,
            deadline,
            source: None,
            sequences: Vec::new(),
            failure: None,
            error: None,
        };
        let result = program.run(arguments, &mut reads);
        if let Some(error) = reads.error {
            return Err(error);
        }
        let outcome = match reads.failure.unwrap_or(result) {
            Outcome::Succeeded(value) => {
                let output = json!({"result":value,"reads":reads.sequences});
                if serde_json::to_vec(&output)?.len() > gateway::MAX_PAYLOAD_BYTES {
                    Outcome::Failed("program_output_limit")
                } else {
                    Outcome::Succeeded(output)
                }
            }
            other => other,
        };
        let action = gateway::record_outcome(outcome, |record| {
            self.store
                .record_turn_action_outcome(&self.lease, parent, record, (self.clock)())
        })?;
        Ok(action.state == ActionState::Unknown)
    }
}

impl ProgramHost for Reads<'_, '_, '_> {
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
    fn fail(&mut self, code: &'static str) -> Vec<Value> {
        self.failure = Some(Outcome::Failed(code));
        Vec::new()
    }

    fn dispatch(&mut self, calls: &[TurnProposal]) -> Result<Vec<Value>, Error> {
        if calls.is_empty()
            || calls.len() > MAX_BATCH
            || self.sequences.len() + calls.len() > MAX_READS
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
            let Some(tool) = advertised_turn_tool(self.request, proposal) else {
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
            let Some(adapter) = self
                .run
                .gateway
                .approved_turn_adapter(call.grant.capability)
            else {
                return Ok(self.fail("program_tool_unavailable"));
            };
            let Some(source) = adapter.program_source() else {
                return Ok(self.fail("program_tool_denied"));
            };
            if self.source.get_or_insert_with(|| source.to_owned()) != source {
                return Ok(self.fail("program_source_changed"));
            }
            concurrent &= adapter.concurrent_read().is_some();
            if !concurrent && calls.len() > 1 {
                return Ok(self.fail("program_requires_sequential_reads"));
            }
            if let Screen::Refused(code) =
                self.run
                    .screen_turn_proposal(id, self.request, self.turn, proposal)?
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
                Ok(Dispatch::Program(_)) => return Err(Error::Protocol),
                Err(error) => vec![Err(error)],
            }
        };
        self.collect(results)
    }

    fn collect(
        &mut self,
        results: Vec<Result<TurnAction, gateway::Error>>,
    ) -> Result<Vec<Value>, Error> {
        let mut values = Vec::new();
        for result in results {
            match result {
                Ok(action) if action.state == ActionState::Succeeded => {
                    let (sequence, bytes) = self
                        .run
                        .store
                        .program_read_result(self.parent, &action.id)?;
                    self.sequences.push(sequence);
                    values.push(serde_json::from_slice(&bytes)?);
                }
                Ok(action) if action.state == ActionState::Failed => {
                    self.failure
                        .get_or_insert(Outcome::Failed("program_read_failed"));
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

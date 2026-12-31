//! Reuse only the selected value of a recent, complete file-only program.
//! Obtain dependencies from durable child results, never from Lua arguments.
use super::{gateway, json, Error, ProgramHost, Reads, TurnProposal, Value};
use std::collections::BTreeMap;

impl Reads<'_, '_, '_> {
    pub(super) fn checked_result(&mut self) -> Result<Value, Error> {
        let session = self.run.lease.session();
        let limit = u32::try_from(gateway::MAX_PAYLOAD_BYTES).map_err(|_| Error::Limits)?;
        let Some(saved) = self
            .run
            .store
            .recent_tool_outputs(session, "tools.execute", 1, limit)?
            .pop()
        else {
            return Ok(Value::Null);
        };
        let Ok(mut output) = serde_json::from_slice::<Value>(&saved.output) else {
            return Ok(Value::Null);
        };
        let Some(reads) = output["reads"].as_array() else {
            return Ok(Value::Null);
        };
        if reads.is_empty()
            || reads.len() > self.limits.max_reads
            || output.get("result").is_none()
            || output.get("warning").is_some()
            || output.get("pending_pages").is_some()
            || output.get("reused").is_some()
        {
            return Ok(Value::Null);
        }

        let mut files = BTreeMap::new();
        for read in reads {
            let Some(sequence) = read.as_i64() else {
                return Ok(Value::Null);
            };
            let Some(child) =
                self.run
                    .store
                    .tool_result_page(session, "tools.execute", sequence, 0, limit)?
            else {
                return Ok(Value::Null);
            };
            if child.tool != "workspace.read" || child.state != "succeeded" || self.cancelled() {
                return Ok(Value::Null);
            }
            let page: Value = serde_json::from_slice(&child.bytes)?;
            let path = page.get("path").unwrap_or(&page["items"][0]["path"]);
            let (Some(path), Some(revision)) = (path.as_str(), page["revision"].as_str()) else {
                return Ok(Value::Null);
            };
            if files
                .insert(path.to_owned(), revision.to_owned())
                .is_some_and(|prior| prior != revision)
            {
                return Ok(Value::Null);
            }
        }

        // Dispatch through normal pins, policy, hooks, budgets and activity.
        // No SQLite query or transaction spans a new workspace read.
        for (path, revision) in files {
            let result = self.dispatch(&[TurnProposal {
                name: "workspace.read".into(),
                arguments: json!({"path":path, "count":1, "format":"revision"}),
            }])?;
            if self.failure.is_some()
                || result
                    .first()
                    .is_none_or(|v| v["checked_revision"] != revision)
            {
                return Ok(Value::Null);
            }
        }
        let value = output["result"].take();
        let Some(remaining) = self.bytes_left.checked_sub(value.to_string().len()) else {
            self.fail("program_read_byte_limit");
            return Ok(Value::Null);
        };
        self.bytes_left = remaining;
        self.details["reused"] = json!(saved.sequence);
        Ok(json!({"result":value}))
    }
}

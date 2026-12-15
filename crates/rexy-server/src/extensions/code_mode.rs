//! User policy for model-generated programs. Plugins and configuration files
//! keep their own fixed allowances.
use harness_runtime::gateway::ProgramLimits;
use rexy_lua_runtime::LuaResources;
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    duration_ms: Option<u32>,
    cpu_seconds: Option<u64>,
    memory_bytes: Option<usize>,
    instructions: Option<u32>,
    max_reads: Option<usize>,
    max_batch: Option<usize>,
    max_source_bytes: Option<usize>,
    max_result_bytes: Option<usize>,
    max_total_read_bytes: Option<usize>,
}

impl Limits {
    pub(super) fn resolve(self) -> Result<(ProgramLimits, LuaResources), String> {
        let defaults = LuaResources::default();
        let resources = LuaResources {
            cpu_seconds: self.cpu_seconds.unwrap_or(defaults.cpu_seconds),
            memory_bytes: self.memory_bytes.unwrap_or(defaults.memory_bytes),
            instructions: self.instructions.unwrap_or(defaults.instructions),
        };
        resources.validate()?;

        let defaults = ProgramLimits::default();
        let duration_ms = self.duration_ms.unwrap_or(defaults.duration_ms);
        if !(1..=ProgramLimits::MAX_DURATION_MS).contains(&duration_ms) {
            return Err(format!(
                "duration_ms must be between 1 and {}",
                ProgramLimits::MAX_DURATION_MS
            ));
        }
        let max_reads = checked("max_reads", self.max_reads, defaults.max_reads)?;
        let limits = ProgramLimits {
            duration_ms,
            max_reads,
            max_batch: checked(
                "max_batch",
                self.max_batch,
                defaults.max_batch.min(max_reads),
            )?,
            max_source_bytes: checked(
                "max_source_bytes",
                self.max_source_bytes,
                defaults.max_source_bytes,
            )?,
            max_result_bytes: checked(
                "max_result_bytes",
                self.max_result_bytes,
                defaults.max_result_bytes,
            )?,
            max_total_read_bytes: checked(
                "max_total_read_bytes",
                self.max_total_read_bytes,
                defaults.max_total_read_bytes,
            )?,
        };
        Ok((limits, resources))
    }
}

fn checked(field: &str, value: Option<usize>, ceiling: usize) -> Result<usize, String> {
    let value = value.unwrap_or(ceiling);
    if !(1..=ceiling).contains(&value) {
        return Err(format!("{field} must be between 1 and {ceiling}"));
    }
    Ok(value)
}

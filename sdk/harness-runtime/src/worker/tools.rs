//! Chooses which of a session's pinned tools each model request offers.
//!
//! Manual and general routes always offer core tools. Extension tools are offered directly while there
//! are few, and are otherwise deferred behind `tool_search`. A deferred tool that a
//! search loaded follows the stable list in load order, so the tools before it keep
//! their bytes and the provider can reuse its cache of them.

use super::{Error, Run, MAX_TOOL_DEFINITIONS};
use crate::{
    gateway::{self, Capability, Exposure, TurnTool},
    model::{routing::ToolProfile, TurnToolDefinition},
};
use serde_json::Value;
use std::collections::BTreeMap;

/// More extension tools than this are deferred behind `tool_search`.
const DIRECT_EXTENSION_TOOLS: usize = 8;

/// More serialized definition bytes than this defer the extension tools.
const DIRECT_EXTENSION_BYTES: usize = 16 * 1024;

/// Code of the rejection for a call to a deferred tool that no search loaded.
pub(super) const NOT_LOADED: &str = "tool_not_loaded";

/// Tells the model how to reach a deferred tool.
pub(super) const NOT_LOADED_HINT: &str =
    "This tool is not loaded. Call tool_search with keywords for it; the tool is offered from your next step.";

/// The session's offered tools, grouped by how they reach the model.
#[derive(Default)]
struct Pinned {
    core: Vec<TurnToolDefinition>,
    extension: Vec<TurnToolDefinition>,
    search: Option<TurnToolDefinition>,
}

impl Run<'_, '_> {
    /// Builds the definitions for one request, or `None` if a pinned adapter is missing.
    pub(super) fn turn_tool_definitions(&self) -> Result<Option<Vec<TurnToolDefinition>>, Error> {
        let Some(pinned) = self.pinned_definitions()? else {
            return Ok(None);
        };
        if let (Some(source), Some(search)) = (self.discovery_source(), pinned.search.as_ref()) {
            let loaded = gateway::loaded_tools_for_route(self.store, self.lease.session(), source)?;
            return Ok(Some(routed_definitions(
                pinned.core,
                pinned.extension,
                search.clone(),
                self.tool_profile,
                &loaded,
            )));
        }
        let Pinned {
            mut core,
            extension,
            search,
        } = pinned;
        let defers = search.is_some() && defers(&core, &extension);
        let Some(search) = search.filter(|_| defers) else {
            offer_directly(&mut core, extension);
            return Ok(Some(core));
        };
        let extension_total = extension.len();
        core.push(describe_search(search, extension_total));
        let loaded = gateway::loaded_tools(self.store, self.lease.session())?;
        let (direct, deferred) = split_loaded(extension, &loaded, room(&core));
        core.extend(direct);
        core.extend(deferred.into_iter().map(deferred_stub));
        Ok(Some(core))
    }

    /// Scope discovery results to this classified request, not the whole session.
    pub(super) fn discovery_source(&self) -> Option<i64> {
        self.route_source
            .filter(|_| self.tool_profile != ToolProfile::General)
    }

    fn pinned_definitions(&self) -> Result<Option<Pinned>, Error> {
        let session = self.lease.session();
        let mut pinned = Pinned::default();
        for tool in self.store.session_tools(session)? {
            let pin = Capability {
                name: &tool.name,
                version: &tool.version,
            };
            if !self.gateway.tool_allowed(self.store, session, pin.name) {
                continue;
            }
            let Some(adapter) = self.gateway.approved_turn_adapter(pin) else {
                return Ok(None);
            };
            if !adapter.available_for(self.store, session) {
                continue;
            }
            let exposure = adapter.exposure(self.store, session);
            if exposure == Exposure::Hidden {
                continue;
            }
            let definition = TurnToolDefinition {
                name: tool.name,
                version: tool.version,
                description: describe(adapter, self.store, session),
                arguments: adapter.argument_schema(),
                deferred: false,
                program_deferred: exposure == Exposure::Extension
                    && adapter.allow_deferred_program_calls()
                    && matches!(
                        adapter.program_access(),
                        gateway::ProgramAccess::Pure | gateway::ProgramAccess::Read(_)
                    ),
            };
            match exposure {
                Exposure::Core => pinned.core.push(definition),
                Exposure::Extension => pinned.extension.push(definition),
                Exposure::Discovery => pinned.search = Some(definition),
                Exposure::Hidden => {}
            }
        }
        Ok(Some(pinned))
    }
}

/// Exposes one stable initial profile, followed by discovery and tools explicitly
/// loaded for this request. Keep the deferred identities for saved native calls.
fn routed_definitions(
    core: Vec<TurnToolDefinition>,
    extension: Vec<TurnToolDefinition>,
    mut search: TurnToolDefinition,
    profile: ToolProfile,
    loaded: &[gateway::LoadedTool],
) -> Vec<TurnToolDefinition> {
    let (mut offered, mut deferred): (Vec<_>, Vec<_>) = core
        .into_iter()
        .partition(|tool| profile.includes(&tool.name));
    deferred.extend(extension);
    if deferred.is_empty() {
        return offered;
    }
    search.description = format!(
        "Search the available tools omitted from this request's initial profile. Pass keywords in query and an optional limit (default 5). The result lists matches and loads them for this request; use a loaded tool from the next step. This profile defers {} tools. Search only when a needed tool is absent.",
        deferred.len()
    );
    offered.push(search);
    let (direct, deferred) = split_loaded(deferred, loaded, room(&offered));
    offered.extend(direct);
    offered.extend(deferred.into_iter().map(deferred_stub));
    offered
}

pub(super) fn describe(
    adapter: &dyn TurnTool,
    store: &harness_store::Store,
    session: &str,
) -> String {
    match adapter.session_description(store, session) {
        Some(extra) => format!("{}\n\n{extra}", adapter.description()),
        None => adapter.description().to_owned(),
    }
}

/// Reports whether the extension tools are too many or too large to offer directly.
fn defers(core: &[TurnToolDefinition], extension: &[TurnToolDefinition]) -> bool {
    let bytes: usize = extension
        .iter()
        .map(|tool| tool.description.len() + tool.arguments.to_string().len())
        .sum();
    extension.len() > DIRECT_EXTENSION_TOOLS
        || bytes > DIRECT_EXTENSION_BYTES
        || core.len() + extension.len() > MAX_TOOL_DEFINITIONS
}

/// Offers every extension tool the definition limit allows and defers the rest.
fn offer_directly(core: &mut Vec<TurnToolDefinition>, extension: Vec<TurnToolDefinition>) {
    let room = room(core);
    for (index, tool) in extension.into_iter().enumerate() {
        core.push(if index < room {
            tool
        } else {
            deferred_stub(tool)
        });
    }
}

fn room(core: &[TurnToolDefinition]) -> usize {
    MAX_TOOL_DEFINITIONS.saturating_sub(core.len())
}

/// Splits extension tools into those a search loaded, in load order, and the rest.
fn split_loaded(
    extension: Vec<TurnToolDefinition>,
    loaded: &[gateway::LoadedTool],
    room: usize,
) -> (Vec<TurnToolDefinition>, Vec<TurnToolDefinition>) {
    let mut remaining: BTreeMap<String, TurnToolDefinition> = extension
        .into_iter()
        .map(|tool| (tool.name.clone(), tool))
        .collect();
    let mut direct = Vec::new();
    for tool in loaded {
        if direct.len() == room {
            break;
        }
        if remaining
            .get(&tool.name)
            .is_some_and(|candidate| candidate.version == tool.version)
        {
            direct.extend(remaining.remove(&tool.name));
        }
    }
    (direct, remaining.into_values().collect())
}

fn deferred_stub(tool: TurnToolDefinition) -> TurnToolDefinition {
    TurnToolDefinition {
        name: tool.name,
        version: tool.version,
        description: String::new(),
        arguments: Value::Null,
        deferred: true,
        program_deferred: tool.program_deferred,
    }
}

/// States how many extension tools the search covers. The count is fixed for the
/// session, so the description does not change when a tool loads.
fn describe_search(mut search: TurnToolDefinition, extension_total: usize) -> TurnToolDefinition {
    search.description = format!(
        "{} This session has {extension_total} extension tools.",
        search.description
    );
    search
}

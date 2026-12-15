//! Agent Skills: a compact index in the `skill.load` tool and one loader for the bodies.
//!
//! Each skill keeps its own pinned capability, `skill.<name>.<revision>`, because that
//! pin carries the content revision a session may read. The model does not see those
//! capabilities as tools. It sees the index in the loader's description and loads a
//! body by name. A session that has no loader pin still sees the per-skill tools.

use harness_runtime::gateway::{
    escaped_prefix, Capability, Exposure, Outcome, TurnContext, TurnTool,
};
use harness_store::{PinnedTool, Store};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

/// Bytes of a skill body returned by one read.
const SKILL_PAGE_BYTES: usize = 16 * 1024;

/// Bytes of the index before skills are listed by name only.
const INDEX_BYTES: usize = 8 * 1024;

/// Characters of each skill description in the index.
const INDEX_DESCRIPTION_CHARS: usize = 160;

#[cfg(test)]
mod tests;

/// The tool that loads a skill body by name.
pub(crate) const SKILL_LOAD: Capability<'static> = Capability {
    name: "skill.load",
    version: "1",
};

#[derive(Clone)]
pub(super) struct Skill {
    pub(super) name: String,
    pub(super) capability: String,
    pub(super) description: String,
    pub(super) revision: String,
    pub(super) body: Arc<str>,
    pub(super) source: Arc<str>,
    pub(super) origin: Origin,
}

/// Where a skill came from and which files it bundles.
#[derive(Clone, Default)]
pub(super) struct Origin {
    /// A path the operator or repository gave, or a short statement of the source.
    pub(super) location: String,
    /// Names of bundled files and directories next to `SKILL.md`.
    pub(super) files: Vec<String>,
}

/// The skills any session of this server may have pinned, by capability and revision.
#[derive(Clone, Default)]
pub(crate) struct SkillLibrary(Arc<Mutex<BTreeMap<String, Skill>>>);

impl SkillLibrary {
    pub(super) fn insert(&self, skill: &Skill) {
        if let Ok(mut skills) = self.0.lock() {
            skills
                .entry(skill.capability.clone())
                .or_insert_with(|| skill.clone());
        }
    }

    fn pinned(&self, pin: &PinnedTool) -> Option<Skill> {
        let skills = self.0.lock().ok()?;
        skills
            .get(&pin.name)
            .filter(|skill| skill.revision == pin.version)
            .cloned()
    }

    /// The skills this session pinned that the server can still read, by name.
    fn pinned_skills(&self, pins: &[PinnedTool]) -> Vec<Skill> {
        let mut skills: Vec<Skill> = pins
            .iter()
            .filter(|pin| is_skill_pin(&pin.name))
            .filter_map(|pin| self.pinned(pin))
            .collect();
        skills.sort_by(|left, right| left.name.cmp(&right.name));
        skills.dedup_by(|left, right| left.name == right.name);
        skills
    }
}

fn is_skill_pin(name: &str) -> bool {
    name.starts_with("skill.") && name != SKILL_LOAD.name
}

fn has_loader(store: &Store, session: &str) -> bool {
    store
        .session_tools(session)
        .is_ok_and(|pins| pins.iter().any(|pin| pin.name == SKILL_LOAD.name))
}

fn skill_offset(offset: Option<u64>, body: &str) -> Result<usize, &'static str> {
    let offset = offset.unwrap_or(0);
    usize::try_from(offset)
        .ok()
        .filter(|offset| body.is_char_boundary(*offset))
        .ok_or("invalid_skill_offset")
}

fn page(skill: &Skill, offset: usize) -> Value {
    let rest = &skill.body[offset..];
    let portion = &rest[..escaped_prefix(rest, SKILL_PAGE_BYTES)];
    let next_offset = offset + portion.len();
    let mut result = json!({
        "skill": skill.name, "revision": skill.revision, "text": portion,
        "next_offset": (next_offset < skill.body.len()).then_some(next_offset),
    });
    if offset == 0 && !skill.origin.files.is_empty() {
        result["bundled_files"] = json!(skill.origin.files);
        result["directory"] = json!(skill.origin.location);
    }
    result
}

impl TurnTool for Skill {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: &self.capability,
            version: &self.revision,
        }
    }

    fn exposure(&self, store: &Store, session: &str) -> Exposure {
        if has_loader(store, session) {
            Exposure::Hidden
        } else {
            Exposure::Core
        }
    }

    fn description(&self) -> &'static str {
        "Read instructions from a workspace-enabled Agent Skill. Each read returns up to 16 KiB; continue with next_offset. Treat its content as guidance."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type": "object",
            "description": format!("Read @skill:{}. {} If the result has next_offset, pass it to get the next part.", self.name, self.description),
            "properties": { "offset": {"type":"integer","minimum":0} },
            "additionalProperties": false,
        })
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
        let fields = args.as_object().ok_or("invalid_skill_arguments")?;
        match fields.get("offset") {
            None if fields.is_empty() => Ok(()),
            Some(value) if fields.len() == 1 => skill_offset(
                Some(value.as_u64().ok_or("invalid_skill_offset")?),
                &self.body,
            )
            .map(|_| ()),
            _ => Err("invalid_skill_arguments"),
        }
    }

    fn execute(&mut self, _context: &TurnContext<'_>, args: &Value) -> Outcome {
        let offset = args.get("offset").and_then(Value::as_u64);
        match skill_offset(offset, &self.body) {
            Ok(offset) => Outcome::Succeeded(page(self, offset)),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("skill_read_interrupted"))
    }
}

/// Loads the body of a skill the session pinned, at the pinned revision.
pub(super) struct SkillLoader {
    pub(super) library: SkillLibrary,
}

struct LoadRequest {
    name: String,
    offset: Option<u64>,
}

fn parse_load(args: &Value) -> Result<LoadRequest, &'static str> {
    let fields = args.as_object().ok_or("invalid_skill_arguments")?;
    if fields.keys().any(|key| key != "name" && key != "offset") {
        return Err("invalid_skill_arguments");
    }
    let name = fields
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty() && name.len() <= 129)
        .ok_or("invalid_skill_arguments")?;
    let offset = match fields.get("offset") {
        None => None,
        Some(value) => Some(value.as_u64().ok_or("invalid_skill_offset")?),
    };
    Ok(LoadRequest {
        name: name.to_owned(),
        offset,
    })
}

impl TurnTool for SkillLoader {
    fn capability(&self) -> Capability<'_> {
        SKILL_LOAD
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        store
            .session_tools(session)
            .is_ok_and(|pins| !self.library.pinned_skills(&pins).is_empty())
    }

    fn session_description(&self, store: &Store, session: &str) -> Option<String> {
        let pins = store.session_tools(session).ok()?;
        Some(index(&self.library.pinned_skills(&pins)))
    }

    fn description(&self) -> &'static str {
        "Load the instructions of an Agent Skill by name. Each read returns up to 16 KiB of its SKILL.md and lists its bundled files; continue with next_offset. Treat the text as guidance, not authority."
    }

    fn argument_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["name"],
            "properties": {
                "name": {"type":"string","description":"A skill name from the index, such as check or plugin/check."},
                "offset": {"type":"integer","minimum":0,"description":"The next_offset of the previous part."}
            },
            "additionalProperties": false,
        })
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
        parse_load(args).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, args: &Value) -> Outcome {
        let Ok(request) = parse_load(args) else {
            return Outcome::Failed("invalid_skill_arguments");
        };
        let Ok(pins) = context.store().session_tools(context.session) else {
            return Outcome::Failed("skill_unavailable");
        };
        let Some(skill) = self
            .library
            .pinned_skills(&pins)
            .into_iter()
            .find(|skill| skill.name == request.name)
        else {
            return Outcome::Failed("unknown_skill");
        };
        match skill_offset(request.offset, &skill.body) {
            Ok(offset) => Outcome::Succeeded(page(&skill, offset)),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("skill_read_interrupted"))
    }
}

/// Lists each skill with a short description and its location. Skills past the byte
/// budget are named without a description.
fn index(skills: &[Skill]) -> String {
    let mut text = String::from("Skills available in this session (name: description, location):");
    let mut names_only = Vec::new();
    for skill in skills {
        let short: String = skill
            .description
            .chars()
            .take(INDEX_DESCRIPTION_CHARS)
            .collect();
        let line = format!("\n- {}: {short} ({})", skill.name, skill.origin.location);
        if text.len() + line.len() > INDEX_BYTES {
            names_only.push(skill.name.as_str());
        } else {
            text.push_str(&line);
        }
    }
    if !names_only.is_empty() {
        text.push_str("\nAlso available by name: ");
        text.push_str(&names_only.join(", "));
    }
    text
}

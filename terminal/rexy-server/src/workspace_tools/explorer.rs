use super::{Adapter, Arguments, Kind, Workspace};
use harness_runtime::gateway::{
    Capability, Error, Gateway, InvocationSource, Outcome, TurnContext, TurnTool,
};
use harness_runtime::model::Selection;
use harness_store::{Store, ToolPin, EXPLORER_TOOLS};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io, sync::Arc};

pub(crate) const MAX_CONTEXT_BYTES: usize = 16_384;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Profile {
    name: String,
    context_bytes: usize,
    tools: Vec<String>,
}

impl Profile {
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn parse(value: &str) -> io::Result<Self> {
        parse_profile(value).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid --explorer-profile: expected NAME:CONTEXT_BYTES:read,list,search (or none)",
            )
        })
    }

    pub(crate) fn description(&self) -> String {
        format!(
            "Profile {:?} allows tools {:?} and at most {} bytes of explicit context.",
            self.name, self.tools, self.context_bytes
        )
    }

    fn allows(&self, pin: ToolPin<'_>) -> bool {
        pin.name
            .strip_prefix("subagent.")
            .is_some_and(|name| self.tools.iter().any(|tool| tool == name))
    }
}

fn parse_profile(value: &str) -> Option<Profile> {
    let (name, policy) = value.split_once(':')?;
    let (context_bytes, tools) = policy.split_once(':')?;
    if name.is_empty()
        || name.len() > 32
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return None;
    }
    let context_bytes = context_bytes.parse().ok()?;
    if context_bytes > MAX_CONTEXT_BYTES {
        return None;
    }

    let mut allowed = Vec::new();
    if tools != "none" {
        for tool in tools.split(',') {
            if !matches!(tool, "read" | "list" | "search")
                || allowed.iter().any(|entry| entry == tool)
            {
                return None;
            }
            allowed.push(tool.to_owned());
        }
        allowed.sort_unstable();
    }
    Some(Profile {
        name: name.into(),
        context_bytes,
        tools: allowed,
    })
}

pub(crate) struct Scope {
    root: Arc<Workspace>,
    directory: Workspace,
    pub(crate) path: String,
    pub(crate) identity: String,
    pub(crate) selection: Selection,
    pub(crate) generation: Option<[u8; 16]>,
    profiles: Vec<Profile>,
}

impl Scope {
    pub(crate) fn open(
        root: &Arc<Workspace>,
        path: String,
        selection: Selection,
        generation: Option<[u8; 16]>,
    ) -> io::Result<Self> {
        let directory = root
            .scoped_to(&path, &|| false)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error.code()))?;
        let identity = directory.directory_identity()?;
        Ok(Self {
            root: root.clone(),
            directory,
            path,
            identity,
            selection,
            generation,
            profiles: Vec::new(),
        })
    }

    fn current_directory(&self, stop: &impl Fn() -> bool) -> Result<Workspace, &'static str> {
        let current = self
            .root
            .scoped_to(&self.path, stop)
            .map_err(super::workspace::Error::code)?;
        // Keep the original handle open to prevent its identity being reused while serving.
        let original = self
            .directory
            .directory_identity()
            .map_err(|_| "explorer_scope_unavailable")?;
        if current.directory_identity().ok().as_deref() != Some(&original) {
            return Err("explorer_scope_unavailable");
        }
        Ok(current)
    }

    pub(crate) fn is_current(&self) -> bool {
        self.current_directory(&|| false).is_ok()
    }

    pub(crate) fn with_profiles(mut self, profiles: Vec<Profile>) -> io::Result<Self> {
        let mut names = std::collections::HashSet::new();
        for profile in &profiles {
            if !names.insert(profile.name()) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("duplicate --explorer-profile name: {:?}", profile.name()),
                ));
            }
        }
        self.profiles = profiles;
        Ok(self)
    }

    pub(crate) fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    pub(crate) fn select_profile(
        &self,
        name: Option<&str>,
    ) -> Result<Option<&Profile>, &'static str> {
        match (name, self.profiles.as_slice()) {
            (None, []) => Ok(None),
            (None, [profile]) => Ok(Some(profile)),
            (None, _) => Err("explorer_profile_required"),
            (Some(name), profiles) => profiles
                .iter()
                .find(|profile| profile.name() == name)
                .map(Some)
                .ok_or("explorer_profile_unavailable"),
        }
    }
}

pub(crate) fn context_bytes(profile: Option<&Profile>) -> usize {
    profile.map_or(MAX_CONTEXT_BYTES, |profile| profile.context_bytes)
}

pub(crate) fn tool_pins(profile: Option<&Profile>) -> Vec<ToolPin<'static>> {
    EXPLORER_TOOLS
        .into_iter()
        .filter(|pin| profile.is_none_or(|profile| profile.allows(*pin)))
        .collect()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Request<S> {
    pub(crate) question: S,
    pub(crate) context: S,
    pub(crate) scope: S,
    pub(crate) directory_identity: S,
    pub(crate) selection: Selection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) generation: Option<[u8; 16]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) profile: Option<Profile>,
}

fn matching_request(payload: &[u8], allowed: &Scope) -> Option<Request<String>> {
    let request = serde_json::from_slice::<Request<String>>(payload).ok()?;
    let policy_matches = match &request.profile {
        Some(profile) => allowed.profiles.contains(profile),
        None => allowed.profiles.is_empty(),
    };
    let matches = request.scope == allowed.path
        && request.directory_identity == allowed.identity
        && request.selection == allowed.selection
        && request.generation == allowed.generation
        && policy_matches
        && request.context.len() <= context_bytes(request.profile.as_ref());
    matches.then_some(request)
}

fn authorized_request(
    store: &Store,
    session: &str,
    allowed: &Scope,
) -> Result<Option<Request<String>>, harness_store::Error> {
    Ok(store
        .explorer_request(session)?
        .and_then(|payload| matching_request(&payload, allowed))
        .filter(|_| allowed.is_current()))
}

pub(crate) fn scope_authorized(
    store: &Store,
    session: &str,
    allowed: &Scope,
) -> Result<bool, harness_store::Error> {
    Ok(authorized_request(store, session, allowed)?.is_some())
}

pub(crate) fn register(gateway: &mut Gateway<'_>, scope: Option<&Arc<Scope>>) -> Result<(), Error> {
    let Some(scope) = scope else {
        return Ok(());
    };
    for (kind, pin) in [Kind::Read, Kind::List, Kind::Search]
        .into_iter()
        .zip(EXPLORER_TOOLS)
    {
        if !scope.profiles.is_empty() && !scope.profiles.iter().any(|profile| profile.allows(pin)) {
            continue;
        }
        gateway.register_turn_tool(Explorer {
            base: Adapter {
                workspace: scope.root.clone(),
                kind,
            },
            pin,
            scope: scope.clone(),
        })?;
    }
    Ok(())
}

struct Explorer {
    base: Adapter,
    pin: ToolPin<'static>,
    scope: Arc<Scope>,
}

impl Explorer {
    fn authorized(&self, store: &Store, session: &str) -> bool {
        authorized_request(store, session, &self.scope)
            .ok()
            .flatten()
            .is_some_and(|request| {
                request
                    .profile
                    .is_none_or(|profile| profile.allows(self.pin))
            })
    }

    fn parse(&self, arguments: &Value) -> Result<Arguments, &'static str> {
        let parsed = self.base.kind.parse(arguments)?;
        if matches!(&parsed, Arguments::Search { options, .. } if options.include_ignored) {
            return Err("explorer_search_option_unavailable");
        }
        Ok(parsed)
    }

    fn read_scope(
        &self,
        arguments: &Value,
        stop: &impl Fn() -> bool,
    ) -> Result<Value, &'static str> {
        let parsed = self.parse(arguments)?;
        let directory = self.scope.current_directory(stop)?;
        Kind::perform_parsed(&directory, parsed, stop)
    }
}

impl TurnTool for Explorer {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: self.pin.name,
            version: self.pin.version,
        }
    }

    fn available_for(&self, store: &Store, session: &str) -> bool {
        self.authorized(store, session)
    }

    fn description(&self) -> &'static str {
        match self.base.kind {
            Kind::Read => "Read numbered lines from a UTF-8 file inside your assigned directory. Use first, count, offset and revision for pagination.",
            Kind::List => "List files inside your assigned directory. Use . for that directory, and pattern for recursive matching.",
            Kind::Search => "Search UTF-8 text inside your assigned directory. Use . for that directory, and next as after to continue. Git ignore metadata is not consulted.",
        }
    }

    fn session_description(&self, store: &Store, session: &str) -> Option<String> {
        if !self.authorized(store, session) {
            return None;
        }
        let scope = &self.scope.path;
        Some(format!(
            "Paths are relative to the assigned directory {scope:?}."
        ))
    }

    fn argument_schema(&self) -> Value {
        let mut schema = self.base.argument_schema();
        if let Some(properties) = schema["properties"].as_object_mut() {
            properties.remove("include_ignored");
            properties["path"]["description"] = "Path relative to your assigned directory.".into();
        }
        schema
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        self.parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        if context.source != InvocationSource::Model {
            return Outcome::Failed("explorer_model_required");
        }
        if !self.authorized(context.store(), context.session) {
            return Outcome::Failed("explorer_scope_unavailable");
        }
        let stop = || crate::now_ms() >= context.deadline_ms || context.pause_requested();
        match self.read_scope(arguments, &stop) {
            Ok(value) => Outcome::Succeeded(value),
            Err(code) => Outcome::Failed(code),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        Some(Outcome::Failed("workspace_read_interrupted"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, path::Path};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn scope_matches(payload: &[u8], scope: &Scope) -> bool {
        matching_request(payload, scope).is_some()
    }

    #[test]
    fn explorer_profile_normalizes_tool_order_and_allows_no_tools() -> TestResult {
        assert_eq!(
            Profile::parse("review:2:search,read")?,
            Profile::parse("review:2:read,search")?
        );
        let empty = Profile::parse("review:0:none")?;
        assert!(EXPLORER_TOOLS.into_iter().all(|pin| !empty.allows(pin)));
        Ok(())
    }

    #[test]
    fn explorer_profile_rejects_invalid_policy() {
        for value in [
            "review:16385:read",
            "review:1:read,read",
            "review:1:edit",
            "review:1:",
            "bad name:2:read",
        ] {
            assert!(Profile::parse(value).is_err(), "accepted {value}");
        }
    }

    fn selection() -> Selection {
        Selection {
            provider: "offline".into(),
            model: "Offline".into(),
            reasoning_effort: None,
        }
    }

    #[test]
    fn explorer_scope_rejects_duplicate_policy_names() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("scope"))?;
        let workspace = Arc::new(Workspace::open(root.path())?);
        let scope = Scope::open(&workspace, "scope".into(), selection(), None)?;
        let result = scope.with_profiles(vec![
            Profile::parse("review:2:read")?,
            Profile::parse("review:0:none")?,
        ]);
        assert!(matches!(result, Err(error) if error.kind() == io::ErrorKind::InvalidInput));
        Ok(())
    }

    fn tool(root: &Path, kind: Kind, pin: ToolPin<'static>) -> std::io::Result<Explorer> {
        let workspace = Arc::new(Workspace::open(root)?);
        let scope = Arc::new(Scope::open(&workspace, "scope".into(), selection(), None)?);
        Ok(Explorer {
            base: Adapter { workspace, kind },
            pin,
            scope,
        })
    }

    #[test]
    fn saved_scope_rejects_replacement_at_the_same_path() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("scope"))?;
        let read = tool(root.path(), Kind::Read, EXPLORER_TOOLS[0])?;
        let payload = serde_json::to_vec(&Request {
            question: "Inspect the report",
            context: "First line\nSecond line",
            scope: read.scope.path.as_str(),
            directory_identity: read.scope.identity.as_str(),
            selection: selection(),
            generation: None,
            profile: None,
        })?;
        assert!(scope_matches(&payload, &read.scope));
        let reopened = tool(root.path(), Kind::Read, EXPLORER_TOOLS[0])?;
        assert!(scope_matches(&payload, &reopened.scope));
        let legacy = br#"{"question":"inspect","context":"","scope":"scope"}"#;
        assert!(!scope_matches(legacy, &read.scope));

        fs::rename(root.path().join("scope"), root.path().join("old"))?;
        fs::create_dir(root.path().join("scope"))?;
        fs::write(root.path().join("scope/report.txt"), "replacement")?;
        assert!(!read.scope.is_current());
        assert!(read
            .read_scope(&json!({"path":"report.txt"}), &|| false)
            .is_err());
        let restarted = tool(root.path(), Kind::Read, EXPLORER_TOOLS[0])?;
        assert!(!scope_matches(&payload, &restarted.scope));
        Ok(())
    }

    #[test]
    fn api_explorer_request_requires_the_same_server_generation() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("scope"))?;
        let workspace = Arc::new(Workspace::open(root.path())?);
        let scope = Scope::open(&workspace, "scope".into(), selection(), Some([1; 16]))?;
        let mut request = Request {
            question: "Inspect the report",
            context: "",
            scope: &scope.path,
            directory_identity: &scope.identity,
            selection: selection(),
            generation: scope.generation,
            profile: None,
        };
        assert!(scope_matches(&serde_json::to_vec(&request)?, &scope));

        let restarted = Scope::open(&workspace, "scope".into(), selection(), Some([2; 16]))?;
        assert!(!scope_matches(&serde_json::to_vec(&request)?, &restarted));

        request.generation = None;
        assert!(!scope_matches(&serde_json::to_vec(&request)?, &scope));
        Ok(())
    }

    #[test]
    fn explorer_reads_relative_to_the_assigned_directory() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("scope"))?;
        fs::write(root.path().join("scope/report.txt"), "scoped report")?;
        fs::write(root.path().join("report.txt"), "parent report")?;
        let read = tool(root.path(), Kind::Read, EXPLORER_TOOLS[0])?;
        let page = read.read_scope(&json!({"path":"report.txt"}), &|| false)?;
        assert!(page.to_string().contains("scoped report"));
        assert!(!page.to_string().contains("parent report"));
        assert!(read
            .read_scope(&json!({"path":"../report.txt"}), &|| false)
            .is_err());
        Ok(())
    }

    #[test]
    fn explorer_search_stays_in_scope_and_validates_the_cursor() -> TestResult {
        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("scope"))?;
        fs::write(root.path().join("scope/inside.txt"), "match")?;
        fs::write(root.path().join("outside.txt"), "match")?;
        let search = tool(root.path(), Kind::Search, EXPLORER_TOOLS[2])?;
        let page = search.read_scope(&json!({"path":".", "query":"match"}), &|| false)?;
        assert_eq!(page["items"].as_array().map(Vec::len), Some(1));
        assert_eq!(page["items"][0]["path"], "inside.txt");
        let cursor =
            json!({"path":".", "query":"match", "after":{"path":"../outside.txt", "line":1}});
        assert!(search.read_scope(&cursor, &|| false).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn explorer_refuses_symlinks_at_and_below_the_scope() -> TestResult {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir()?;
        fs::create_dir(root.path().join("scope"))?;
        fs::write(root.path().join("outside.txt"), "outside")?;
        symlink(root.path(), root.path().join("scope/link"))?;
        symlink(root.path(), root.path().join("redirect"))?;
        let read = tool(root.path(), Kind::Read, EXPLORER_TOOLS[0])?;
        assert!(read
            .read_scope(&json!({"path":"link/outside.txt"}), &|| false)
            .is_err());
        let list = tool(root.path(), Kind::List, EXPLORER_TOOLS[1])?;
        assert!(Scope::open(&read.scope.root, "redirect".into(), selection(), None).is_err());
        let page = list.read_scope(&json!({"path":".", "pattern":"**/*.txt"}), &|| false)?;
        assert_eq!(page["items"].as_array().map(Vec::len), Some(0));
        Ok(())
    }
}

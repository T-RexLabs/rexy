pub(crate) mod code_mode;
pub(crate) mod lua;
mod mcp;
mod skills;
mod web;
pub(crate) use web::desktop_image;

use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, OpenOptions},
};
use harness_runtime::gateway::{self, Capability, Gateway, TurnTool};
use rexy_protocol::Extension;
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use skills::{Origin, Skill, SkillLoader};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Read},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(crate) use skills::SkillLibrary;

const MAX_COMPONENT_BYTES: u64 = 256 * 1024;
const MAX_EXTENSIONS: usize = 64;
const MAX_DISCOVERY_ENTRIES: usize = 256;
const MAX_BUNDLED_FILES: usize = 32;
type Failure = super::Failure;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Settings {
    pub(crate) code_mode: Option<bool>,
    pub(crate) code_mode_limits: Option<code_mode::Limits>,
    skills: Vec<PathBuf>,
    plugins: Vec<PathBuf>,
    mcp: BTreeMap<String, mcp::Config>,
    lua: Vec<lua::Grant>,
    web: web::Settings,
    allow: BTreeMap<String, Vec<String>>,
    #[serde(skip)]
    discover_workspace_skills: bool,
}

impl Settings {
    pub(crate) fn restrict_web(&mut self, user: &Self) {
        self.web.enabled &= user.web.enabled;
        self.web.search &= user.web.search;
    }

    pub(crate) fn discover_workspace_skills(&mut self) {
        self.discover_workspace_skills = true;
    }

    pub(crate) fn skip_workspace_skills(&mut self) {
        self.skills.clear();
        self.discover_workspace_skills = false;
    }
}

#[derive(Default)]
pub(crate) struct Registry {
    pub(crate) code_mode_disabled: bool,
    pub(crate) program_limits: gateway::ProgramLimits,
    pub(crate) lua_resources: rexy_lua_runtime::LuaResources,
    catalog: Vec<Extension>,
    skills: BTreeMap<String, Skill>,
    library: SkillLibrary,
    remotes: Vec<mcp::RemoteTool>,
    lua: Vec<Arc<lua::Plugin>>,
    web: Vec<web::Tool>,
}

#[derive(Deserialize)]
struct PluginManifest {
    name: String,
    #[serde(rename = "$schema")]
    schema: Option<String>,
    description: Option<String>,
    skills: Option<SkillPaths>,
    #[serde(rename = "mcpServers")]
    mcp_servers: Option<McpSource>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SkillPaths {
    Path(PathBuf),
    Paths(Vec<PathBuf>),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum McpSource {
    Path(PathBuf),
    Servers(BTreeMap<String, mcp::Imported>),
}

#[derive(Deserialize)]
struct McpManifest {
    #[serde(rename = "$schema")]
    schema: Option<String>,
    #[serde(alias = "mcpServers")]
    servers: BTreeMap<String, mcp::Imported>,
}

#[derive(Deserialize)]
struct SkillMetadata {
    name: String,
    description: String,
}

impl Registry {
    pub(crate) fn load(
        settings: Settings,
        workspace: &Path,
        offline: bool,
    ) -> Result<Self, Failure> {
        if settings.skills.len() + settings.plugins.len() + settings.mcp.len() + settings.lua.len()
            > MAX_EXTENSIONS
            || settings.allow.len() > MAX_EXTENSIONS
        {
            return Err("Workspace extension limit exceeded.".into());
        }
        let (program_limits, lua_resources) = settings
            .code_mode_limits
            .unwrap_or_default()
            .resolve()
            .map_err(|error| format!("Invalid extensions.code_mode_limits.{error}."))?;
        let mut registry = Self {
            program_limits,
            lua_resources,
            code_mode_disabled: settings.code_mode == Some(false),
            ..Self::default()
        };
        let root = Dir::open_ambient_dir(workspace, ambient_authority())?;
        for path in settings.skills {
            let directory = configured_dir(&root, &path)?;
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("Invalid skill directory.")?;
            registry.add_skill(None, name, &directory, path.display().to_string())?;
        }
        if settings.discover_workspace_skills {
            registry.add_workspace_skills(&root)?;
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        for path in settings.plugins {
            let directory = configured_dir(&root, &path)?;
            registry.add_plugin(&directory, &settings.allow, offline, deadline)?;
        }
        for (name, configuration) in settings.mcp {
            if !mcp::valid_name(&name) {
                return Err("Invalid MCP server name.".into());
            }
            let group: BTreeSet<_> = configuration.program_tools.iter().collect();
            if group.len() != configuration.program_tools.len()
                || !group.iter().all(|tool| configuration.tools.contains(tool))
            {
                return Err("MCP program_tools must be a unique subset of tools.".into());
            }
            let start = registry.remotes.len();
            registry.add_mcp(
                &name,
                Some(&configuration.url),
                configuration.token_env.as_deref(),
                &configuration.tools,
                offline,
                deadline,
            )?;
            // Each configured name owns exactly one initialized client.
            // Imported plugins and other accounts never join this group.
            for remote in &mut registry.remotes[start..] {
                if configuration
                    .program_tools
                    .iter()
                    .any(|t| t == remote.label())
                {
                    remote.share_reads(&name);
                }
            }
        }
        for grant in &settings.lua {
            let directory = configured_dir(&root, &grant.path)?;
            registry.add_lua(&directory, grant)?;
        }
        registry.web = settings.web.tools(offline);
        if !offline {
            registry.catalog.push(Extension {
                kind: "builtin".into(),
                name: "web".into(),
                detail: if registry.web.is_empty() {
                    "Disabled".into()
                } else if registry.web.len() == 1 {
                    "Direct public page reading".into()
                } else {
                    "Public search and direct page reading".into()
                },
            });
        }
        Ok(registry)
    }

    fn add_workspace_skills(&mut self, workspace: &Dir) -> Result<(), Failure> {
        let Some(agents) = discover_dir(workspace, ".agents")? else {
            return Ok(());
        };
        let Some(skills) = discover_dir(&agents, "skills")? else {
            return Ok(());
        };
        let mut names = BTreeSet::new();
        for (index, entry) in skills.entries()?.enumerate() {
            if index == MAX_DISCOVERY_ENTRIES {
                return Err("Repository skill directory entry limit exceeded.".into());
            }
            let entry = entry?;
            let name = entry.file_name();
            if let Some(name) = name.to_str().filter(|name| skill_name(name)) {
                if !self.skills.contains_key(name) && entry.file_type()?.is_dir() {
                    names.insert(name.to_owned());
                }
            }
        }
        for name in names {
            let directory = skills.open_dir_nofollow(&name)?;
            if let Some(source) = read_optional(&directory, Path::new("SKILL.md"))? {
                let origin = Origin {
                    location: format!(".agents/skills/{name}"),
                    files: bundled_files(&directory)?,
                };
                self.add_skill_source(None, &name, &source, origin)
                    .map_err(|error| {
                        format!("Cannot load .agents/skills/{name}/SKILL.md. {error}")
                    })?;
            }
        }
        Ok(())
    }

    fn add_plugin(
        &mut self,
        dir: &Dir,
        allow: &BTreeMap<String, Vec<String>>,
        offline: bool,
        deadline: Instant,
    ) -> Result<(), Failure> {
        let (manifest, format, version) = plugin_manifest(dir)?;
        if !mcp::valid_name(&manifest.name)
            || self
                .catalog
                .iter()
                .any(|entry| entry.kind == "plugin" && entry.name == manifest.name)
        {
            return Err("Invalid or duplicate plugin name.".into());
        }
        let detail = manifest.description.as_deref().map_or_else(
            || format.to_owned(),
            |text| format!("{format} · {}", crop(text, 200)),
        );
        self.push(Extension {
            kind: "plugin".into(),
            name: manifest.name.clone(),
            detail,
        })?;
        self.add_plugin_skills(dir, &manifest, version.is_some())?;
        for (id, imported) in plugin_servers(dir, manifest.mcp_servers, version)? {
            if !mcp::valid_name(&id) {
                return Err("Invalid MCP server name in a plugin.".into());
            }
            let name = format!("{}/{id}", manifest.name);
            let allowed = allow.get(&name).map_or(&[][..], Vec::as_slice);
            self.add_mcp(&name, imported.endpoint(), None, allowed, offline, deadline)?;
        }
        Ok(())
    }

    fn add_plugin_skills(
        &mut self,
        dir: &Dir,
        manifest: &PluginManifest,
        portable: bool,
    ) -> Result<(), Failure> {
        let defaults = [PathBuf::from("skills")];
        let paths = match manifest.skills.as_ref().filter(|_| !portable) {
            Some(SkillPaths::Path(path)) => std::slice::from_ref(path),
            Some(SkillPaths::Paths(paths)) => paths.as_slice(),
            None => &defaults,
        };
        if paths.len() > MAX_EXTENSIONS {
            return Err("Plugin skill path limit exceeded.".into());
        }
        for path in paths {
            let Some(skills) = optional_dir(dir, path)? else {
                continue;
            };
            if let Some(name) = path
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| skill_name(name))
            {
                if !portable && read_optional(&skills, Path::new("SKILL.md"))?.is_some() {
                    self.add_skill(
                        Some(&manifest.name),
                        name,
                        &skills,
                        plugin_location(manifest),
                    )?;
                    continue;
                }
            }
            for entry in skills.entries()?.take(MAX_EXTENSIONS + 1) {
                let entry = entry?;
                let name = entry.file_name();
                let Some(name) = name.to_str().filter(|name| skill_name(name)) else {
                    continue;
                };
                if entry.file_type()?.is_dir() {
                    let skill = skills.open_dir_nofollow(name)?;
                    if read_optional(&skill, Path::new("SKILL.md"))?.is_some() {
                        self.add_skill(
                            Some(&manifest.name),
                            name,
                            &skill,
                            plugin_location(manifest),
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    fn add_mcp(
        &mut self,
        id: &str,
        url: Option<&str>,
        token_env: Option<&str>,
        names: &[String],
        offline: bool,
        deadline: Instant,
    ) -> Result<(), Failure> {
        if names.len() > 16 || names.iter().any(|name| !mcp::valid_name(name)) {
            return Err("Invalid MCP tool allow list.".into());
        }
        let detail = match url {
            None => "Unsupported transport".into(),
            Some(_) if names.is_empty() => "No tools authorized".into(),
            Some(url) => match connect_tools(id, url, token_env, names, offline, deadline) {
                Ok(remotes) => {
                    let names: Vec<_> = remotes.iter().map(mcp::RemoteTool::label).collect();
                    let detail = if names.is_empty() {
                        "No matching read-only tools".into()
                    } else {
                        format!("Read-only tools: {}", names.join(", "))
                    };
                    if self.remotes.len() + remotes.len() > MAX_EXTENSIONS {
                        return Err("Workspace MCP tool limit exceeded.".into());
                    }
                    self.remotes.extend(remotes);
                    detail
                }
                Err(reason) => format!("Unavailable ({reason})"),
            },
        };
        self.push(Extension {
            kind: "mcp".into(),
            name: id.into(),
            detail,
        })
    }

    fn add_lua(&mut self, dir: &Dir, grant: &lua::Grant) -> Result<(), Failure> {
        let loaded = lua::load(dir, grant)?;
        if self
            .catalog
            .iter()
            .any(|entry| entry.kind == "lua" && entry.name == loaded.id)
        {
            return Err("Duplicate Lua plugin.".into());
        }
        self.push(Extension {
            kind: "lua".into(),
            name: loaded.id,
            detail: loaded.detail,
        })?;
        self.lua.extend(loaded.plugin.map(Arc::new));
        Ok(())
    }

    fn add_skill(
        &mut self,
        plugin: Option<&str>,
        name: &str,
        dir: &Dir,
        location: String,
    ) -> Result<(), Failure> {
        let source = read_file(dir, Path::new("SKILL.md"))?;
        let origin = Origin {
            location,
            files: bundled_files(dir)?,
        };
        self.add_skill_source(plugin, name, &source, origin)
    }

    fn add_skill_source(
        &mut self,
        plugin: Option<&str>,
        name: &str,
        source: &str,
        origin: Origin,
    ) -> Result<(), Failure> {
        let (metadata, body) = frontmatter(source).ok_or("Invalid SKILL.md frontmatter.")?;
        let metadata: SkillMetadata = yaml_serde::from_str(metadata)?;
        if !skill_name(name)
            || metadata.name != name
            || metadata.description.trim().is_empty()
            || metadata.description.chars().count() > 1_024
        {
            return Err("Invalid Agent Skills metadata.".into());
        }
        let qualified = plugin.map_or_else(|| name.to_owned(), |plugin| format!("{plugin}/{name}"));
        if self.skills.contains_key(&qualified) {
            return Err("Duplicate skill.".into());
        }
        let revision = format!("{:x}", Sha256::digest(source.as_bytes()));
        let capability = format!("skill.{}.{}", qualified.replace('/', "."), &revision[..12]);
        self.push(Extension {
            kind: "skill".into(),
            name: qualified.clone(),
            detail: metadata.description.clone(),
        })?;
        self.skills.insert(
            qualified.clone(),
            Skill {
                name: qualified,
                capability,
                description: metadata.description,
                revision,
                body: Arc::from(body),
                source: Arc::from(source),
                origin,
            },
        );
        Ok(())
    }

    fn push(&mut self, entry: Extension) -> Result<(), Failure> {
        if self.catalog.len() >= MAX_EXTENSIONS {
            return Err("Workspace extension limit exceeded.".into());
        }
        self.catalog.push(entry);
        Ok(())
    }

    pub(crate) fn catalog(&self) -> &[Extension] {
        &self.catalog
    }

    pub(crate) fn workspace_skill_sources(&self) -> BTreeMap<String, String> {
        self.skills
            .iter()
            .filter(|(name, _)| !name.contains('/'))
            .map(|(name, skill)| (name.clone(), skill.source.to_string()))
            .collect()
    }

    pub(crate) fn remove_workspace_skills(&mut self) {
        self.skills.retain(|name, _| name.contains('/'));
        self.catalog
            .retain(|entry| entry.kind != "skill" || entry.name.contains('/'));
    }

    pub(crate) fn from_sources(sources: &BTreeMap<String, String>) -> Result<Self, Failure> {
        let mut registry = Self::default();
        for (name, source) in sources {
            let origin = Origin {
                location: "approved guidance revision".into(),
                files: Vec::new(),
            };
            registry.add_skill_source(None, name, source, origin)?;
        }
        Ok(registry)
    }

    /// Shares this registry's skills with the loader of the gateway that registered it.
    pub(crate) fn library(&self) -> SkillLibrary {
        self.library.clone()
    }

    pub(crate) fn register_new(
        &self,
        gateway: &mut Gateway<'_>,
        registered: &mut std::collections::BTreeSet<String>,
        library: &SkillLibrary,
    ) -> Result<(), gateway::Error> {
        for skill in self.skills.values() {
            library.insert(skill);
            if registered.insert(skill.capability.clone()) {
                gateway.register_turn_tool(skill.clone())?;
            }
        }
        Ok(())
    }

    pub(crate) fn pins(&self) -> Vec<Capability<'_>> {
        let loader = (!self.skills.is_empty()).then_some(skills::SKILL_LOAD);
        self.skills
            .values()
            .map(TurnTool::capability)
            .chain(loader)
            .chain(self.remotes.iter().map(TurnTool::capability))
            .chain(self.lua.iter().map(|plugin| plugin.capability()))
            .chain(self.web.iter().map(TurnTool::capability))
            .collect()
    }

    pub(crate) fn register(
        &self,
        gateway: &mut Gateway<'_>,
        workspace: &Arc<crate::workspace::Workspace>,
    ) -> Result<(), gateway::Error> {
        for skill in self.skills.values() {
            self.library.insert(skill);
            gateway.register_turn_tool(skill.clone())?;
        }
        gateway.register_turn_tool(SkillLoader {
            library: self.library.clone(),
        })?;
        for tool in &self.remotes {
            gateway.register_turn_tool(tool.clone())?;
        }
        for plugin in &self.lua {
            gateway.register_turn_tool(lua::Tool {
                plugin: Arc::clone(plugin),
                workspace: Arc::clone(workspace),
            })?;
        }
        for tool in &self.web {
            gateway.register_turn_tool(tool.clone())?;
        }
        Ok(())
    }
}

fn plugin_location(manifest: &PluginManifest) -> String {
    format!("plugin {}", manifest.name)
}

/// Names the files and directories that sit next to a skill's `SKILL.md`.
fn bundled_files(dir: &Dir) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in dir.entries()?.take(MAX_DISCOVERY_ENTRIES) {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == "SKILL.md" {
            continue;
        }
        names.push(if entry.file_type()?.is_dir() {
            format!("{name}/")
        } else {
            name
        });
    }
    names.sort();
    names.truncate(MAX_BUNDLED_FILES);
    Ok(names)
}

fn plugin_manifest(
    dir: &Dir,
) -> Result<(PluginManifest, &'static str, Option<&'static str>), Failure> {
    if let Some(root) = read_optional(dir, Path::new("plugin.json"))? {
        let manifest: PluginManifest = serde_json::from_str(&root)?;
        return match manifest.schema.as_deref() {
            Some("https://agent-plugins.org/schemas/1.0.0/plugin.schema.json") => {
                Ok((manifest, "Agent Plugins 1.0", Some("1.0.0")))
            }
            Some("https://agent-plugins.org/schemas/1.1.0/plugin.schema.json") => {
                Ok((manifest, "Agent Plugins 1.1", Some("1.1.0")))
            }
            Some(schema) if schema.starts_with("https://agent-plugins.org/schemas/") => {
                Err("Unsupported Agent Plugins schema.".into())
            }
            _ => Ok((manifest, "Copilot compatibility", None)),
        };
    }
    for (path, format) in [
        (".codex-plugin/plugin.json", "Codex compatibility"),
        (".github/plugin/plugin.json", "Copilot compatibility"),
        (".github/plugin.json", "Copilot compatibility"),
        (".plugin/plugin.json", "Legacy plugin"),
    ] {
        if let Some(source) = read_optional(dir, Path::new(path))? {
            return Ok((serde_json::from_str(&source)?, format, None));
        }
    }
    Err("Plugin manifest was not found.".into())
}

fn plugin_servers(
    dir: &Dir,
    legacy: Option<McpSource>,
    version: Option<&str>,
) -> Result<BTreeMap<String, mcp::Imported>, Failure> {
    if let Some(version) = version {
        return match read_optional(dir, Path::new("mcp.json"))? {
            Some(source) => {
                let config: McpManifest = serde_json::from_str(&source)?;
                let expected =
                    format!("https://agent-plugins.org/schemas/{version}/mcp.schema.json");
                if config.schema.as_deref() != Some(&expected) {
                    return Err("The plugin and MCP configuration schemas must match.".into());
                }
                Ok(config.servers)
            }
            None => Ok(BTreeMap::new()),
        };
    }
    match legacy {
        Some(McpSource::Path(path)) => read_mcp(&read_file(dir, &path)?),
        Some(McpSource::Servers(servers)) => Ok(servers),
        None => {
            for path in [".mcp.json", ".github/mcp.json"] {
                if let Some(source) = read_optional(dir, Path::new(path))? {
                    return read_mcp(&source);
                }
            }
            Ok(BTreeMap::new())
        }
    }
}

fn read_mcp(source: &str) -> Result<BTreeMap<String, mcp::Imported>, Failure> {
    let value: Value = serde_json::from_str(source)?;
    if value.get("mcpServers").is_some() || value.get("servers").is_some() {
        let parsed: McpManifest = serde_json::from_value(value)?;
        Ok(parsed.servers)
    } else {
        Ok(serde_json::from_value(value)?)
    }
}

fn connect_tools(
    id: &str,
    endpoint: &str,
    token_env: Option<&str>,
    names: &[String],
    offline: bool,
    deadline: Instant,
) -> Result<Vec<mcp::RemoteTool>, &'static str> {
    let mut client = mcp::Client::initialize(endpoint, token_env, offline, deadline)?;
    let tools = client.tools(names, deadline)?;
    let client = Arc::new(Mutex::new(client));
    let mut by_name = BTreeMap::new();
    for tool in tools {
        let remote = mcp::RemoteTool::create(id, &client, tool, endpoint);
        if by_name.insert(remote.label().to_owned(), remote).is_some() {
            return Err("duplicate MCP tool");
        }
    }
    Ok(by_name.into_values().collect())
}

fn configured_dir(workspace: &Dir, path: &Path) -> io::Result<Dir> {
    if path.is_absolute() {
        Dir::open_ambient_dir(path, ambient_authority())
    } else {
        relative_dir(workspace, path)
    }
}

fn relative_dir(dir: &Dir, path: &Path) -> io::Result<Dir> {
    let mut result = dir.try_clone()?;
    for component in path.components() {
        match component {
            Component::Normal(name) => result = result.open_dir_nofollow(name)?,
            Component::CurDir => {}
            _ => {
                return Err(io::Error::other(
                    "Extension paths must stay inside the selected directory.",
                ))
            }
        }
    }
    Ok(result)
}

fn optional_dir(dir: &Dir, path: &Path) -> io::Result<Option<Dir>> {
    match relative_dir(dir, path) {
        Ok(result) => Ok(Some(result)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn discover_dir(parent: &Dir, name: &str) -> io::Result<Option<Dir>> {
    match parent.symlink_metadata(name) {
        Ok(metadata) if metadata.is_dir() => parent.open_dir_nofollow(name).map(Some),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_file(dir: &Dir, path: &Path) -> io::Result<String> {
    let parent = relative_dir(dir, path.parent().unwrap_or_else(|| Path::new(".")))?;
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("Expected an extension file."))?;
    if !parent.symlink_metadata(name)?.is_file() {
        return Err(io::Error::other("Expected a regular extension file."));
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    let mut file = parent
        .open_with(name, &options)?
        .take(MAX_COMPONENT_BYTES + 1);
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    if text.len() as u64 > MAX_COMPONENT_BYTES {
        return Err(io::Error::other("Extension file exceeds its size limit."));
    }
    Ok(text)
}

fn read_optional(dir: &Dir, path: &Path) -> io::Result<Option<String>> {
    match read_file(dir, path) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn skill_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
}

fn frontmatter(source: &str) -> Option<(&str, &str)> {
    let source = source
        .strip_prefix("---\r\n")
        .or_else(|| source.strip_prefix("---\n"))?;
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Some((&source[..offset], &source[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

fn crop(text: &str, bytes: usize) -> &str {
    let mut limit = text.len().min(bytes);
    while !text.is_char_boundary(limit) {
        limit -= 1;
    }
    &text[..limit]
}

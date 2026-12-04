//! `rexy plugin check` and `rexy hooks check`: try Lua plugins and hooks from a
//! terminal before Rexy loads them, with the full Lua error text.

use crate::{
    extensions::lua::{self, Package},
    policy,
    workspace::Workspace,
    Failure,
};
use cap_std::{ambient_authority, fs::Dir};
use rexy_server::lua_runner::{Failure as RunFailure, Runner};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

/// Options for checking one plugin directory.
#[derive(clap::Args)]
pub(crate) struct PluginOptions {
    /// Plugin directory that holds rexy-plugin.json.
    directory: PathBuf,
    /// Call the plugin's run function with these JSON arguments, granting every
    /// capability it declares.
    #[arg(long, value_name = "JSON")]
    run: Option<String>,
    /// Workspace the plugin reads during --run.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
}

/// Options for creating a plugin directory.
#[derive(clap::Args)]
pub(crate) struct NewOptions {
    /// Directory to create. Its name becomes the plugin ID.
    directory: PathBuf,
}

/// Options for checking the configured hooks against one tool call.
#[derive(clap::Args)]
pub(crate) struct HookOptions {
    /// Tool name of the call, such as workspace.read or workspace.command.
    #[arg(long)]
    tool: String,
    /// JSON arguments of the call.
    #[arg(long, value_name = "JSON", default_value = "{}")]
    arguments: String,
    /// Load user settings from this Lua file instead of the default init.lua.
    #[arg(long)]
    config: Option<PathBuf>,
    /// Workspace whose .rexy/config.lua to include with --workspace-config.
    #[arg(long, default_value = ".")]
    workspace: PathBuf,
    /// Include the workspace's .rexy/config.lua hooks.
    #[arg(long)]
    workspace_config: bool,
}

/// A starting plugin that reads one workspace file, so `--run` works right away.
const TEMPLATE: &str = r#"-- Called with the arguments the model sends, as described by "arguments"
-- in rexy-plugin.json. Return any JSON-compatible value.
return {
  run = function(input)
    local page = rexy.call("workspace.read", { path = input.path, format = "items" })
    local words = 0
    for _, item in ipairs(page.items) do
      for _ in string.gmatch(item.text, "%S+") do
        words = words + 1
      end
    end
    return { path = input.path, words = words }
  end,
}
"#;

/// Creates a plugin directory with a manifest whose digest matches its entry point.
pub(crate) fn new(options: &NewOptions) -> Result<(), Failure> {
    let id = options
        .directory
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("Name the plugin directory, such as plugins/word-count.")?;
    std::fs::create_dir_all(&options.directory)?;
    if std::fs::read_dir(&options.directory)?.next().is_some() {
        return Err(format!("{} is not empty.", options.directory.display()).into());
    }
    let entry = format!("{id}.lua");
    let manifest = serde_json::json!({
        "schema": 1,
        "plugin_id": id,
        "version": "0.1.0",
        "api_version": rexy_server::lua_runner::API_VERSION,
        "digest": format!("sha256:{:x}", Sha256::digest(TEMPLATE.as_bytes())),
        "entry_point": entry,
        "capabilities": ["workspace.read"],
        "owner": "local",
        "description": "Count the words in a workspace file.",
        "arguments": {
            "type": "object",
            "properties": {"path": {"type": "string", "description": "Workspace-relative file."}},
            "required": ["path"],
        },
    });
    std::fs::write(options.directory.join(&entry), TEMPLATE)?;
    std::fs::write(
        options.directory.join("rexy-plugin.json"),
        serde_json::to_string_pretty(&manifest)? + "\n",
    )?;
    let directory = options.directory.display();
    println!("Created {directory}/{entry} and {directory}/rexy-plugin.json.");
    println!("Try it:    rexy plugin check {directory} --run '{{\"path\": \"README.md\"}}'");
    println!("After an edit, the check prints the new digest to put in rexy-plugin.json.");
    Ok(())
}

/// Validates a plugin, prints how to approve it, and optionally runs it.
pub(crate) fn plugin(options: &PluginOptions) -> Result<(), Failure> {
    let directory = options
        .directory
        .canonicalize()
        .map_err(|error| format!("Cannot open {}: {error}", options.directory.display()))?;
    let package = Package::read(&Dir::open_ambient_dir(&directory, ambient_authority())?)?;
    let runner = Runner::installed()?;
    println!(
        "{} {} · {} · {}",
        package.id(),
        package.version(),
        package.owner(),
        lua::isolation(&runner)
    );
    let entry = package.entry_point().display();
    if !package.matches_manifest() {
        return Err(format!(
            "{entry} has digest {}, but rexy-plugin.json declares {}. Set \"digest\" to the \
             first value after reviewing the change.",
            package.digest(),
            package.declared_digest()
        )
        .into());
    }
    let grantable = package.grantable();
    println!("✓ {entry} matches the manifest digest.\n");
    println!("To approve this revision, add it to extensions.lua in init.lua:\n");
    println!("{}\n", pin(&directory, package.digest(), &grantable));
    let Some(arguments) = &options.run else {
        return Ok(());
    };
    let arguments: Value = serde_json::from_str(arguments)
        .ok()
        .filter(Value::is_object)
        .ok_or("--run takes a JSON object, such as '{\"path\": \"README.md\"}'.")?;
    let workspace = Workspace::open(&options.workspace)?;
    let plugin = package.into_plugin(grantable, runner);
    let report = plugin.run(
        &workspace,
        &arguments,
        Instant::now() + Duration::from_secs(10),
        &|| false,
    );
    for capability in &report.denied {
        println!("✗ The plugin called {capability}, which it does not declare.");
    }
    match report.outcome {
        Ok(value) => {
            println!("Result:\n{}", serde_json::to_string_pretty(&value)?);
            if report.denied.is_empty() {
                Ok(())
            } else {
                Err("The plugin called undeclared capabilities.".into())
            }
        }
        Err(RunFailure::Script(error)) => Err(format!("Lua error: {error}").into()),
        Err(failure) => Err(format!("The plugin stopped: {}.", failure.code()).into()),
    }
}

/// The `extensions.lua` entry that approves this revision.
fn pin(directory: &std::path::Path, digest: &str, capabilities: &[String]) -> String {
    let capabilities = capabilities
        .iter()
        .map(|name| format!("{name:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "lua = {{\n  {{\n    path = {:?},\n    digest = {digest:?},\n    capabilities = {{ {capabilities} }},\n  }},\n}},",
        directory.display().to_string()
    )
}

/// Runs every configured hook on one call and prints each decision.
pub(crate) fn hooks(options: &HookOptions) -> Result<(), Failure> {
    let arguments: Value = serde_json::from_str(&options.arguments)
        .ok()
        .filter(Value::is_object)
        .ok_or("--arguments takes a JSON object, such as '{\"path\": \"README.md\"}'.")?;
    let hooks = crate::config::hooks(
        options.config.as_deref(),
        &options.workspace,
        options.workspace_config,
    )?;
    if hooks.is_empty() {
        println!("No configuration file defines hooks.tool_call, so Rexy allows the call.");
        return Ok(());
    }
    let runner = Runner::installed()?;
    let mut refusal = None;
    let mut failed = false;
    for verdict in hooks.explain(&runner, &options.tool, &arguments) {
        let code = match &verdict.decision {
            Ok(decision) => {
                println!("{}: {decision}", verdict.file.display());
                policy::refusal(*decision, &options.tool, &arguments)
            }
            Err(problem) => {
                println!("{}: error: {problem}", verdict.file.display());
                failed = true;
                Some(policy::UNAVAILABLE)
            }
        };
        refusal = refusal.or(code);
    }
    match refusal {
        None => println!("Rexy allows this call."),
        Some(code) => println!("Rexy refuses this call with {code}."),
    }
    if failed {
        return Err("A hook failed, so Rexy refuses calls like this one until it is fixed.".into());
    }
    Ok(())
}

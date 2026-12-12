mod schema;

use harness_runtime::gateway::{
    Capability, Exposure, Outcome, TurnContext, TurnTool, MAX_PAYLOAD_BYTES,
};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, BufReader, Read},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use url::{Host, Url};

const VERSION: &str = "2025-11-25";
const MAX_RESPONSE: u64 = 256 * 1024;
const MAX_TIMEOUT: Duration = Duration::from_secs(6);
type Error = &'static str;

#[derive(Deserialize, Default)]
pub(super) struct Imported {
    #[serde(rename = "type")]
    kind: Option<String>,
    url: Option<String>,
    command: Option<String>,
}

impl Imported {
    pub(super) fn endpoint(&self) -> Option<&str> {
        let kind = self.kind.as_deref().unwrap_or("streamable-http");
        (matches!(kind, "streamable-http" | "http") && self.command.is_none())
            .then_some(self.url.as_deref())
            .flatten()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub(super) url: String,
    pub(super) token_env: Option<String>,
    pub(super) tools: Vec<String>,
    #[serde(default)]
    pub(super) program_tools: Vec<String>,
}

#[derive(Deserialize)]
pub(super) struct ToolInfo {
    name: String,
    #[serde(default)]
    description: String,
    #[serde(rename = "inputSchema")]
    input_schema: Value,
    #[serde(default)]
    annotations: Annotations,
}

#[derive(Default, Deserialize)]
struct Annotations {
    #[serde(default, rename = "readOnlyHint")]
    read_only: bool,
}

pub(super) struct Client {
    address: Url,
    credential: Option<String>,
    session: Option<String>,
    protocol: String,
    next_id: u64,
    agent: ureq::Agent,
}

impl Client {
    pub(super) fn initialize(
        address: &str,
        token_env: Option<&str>,
        offline: bool,
        deadline: Instant,
    ) -> Result<Self, Error> {
        let address = address.parse::<Url>().map_err(|_| "invalid MCP endpoint")?;
        let local = match address.host() {
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            Some(Host::Domain(_)) | None => false,
        };
        if !(address.scheme() == "https" || (address.scheme() == "http" && local))
            || !address.username().is_empty()
            || address.password().is_some()
            || address.fragment().is_some()
            || address.query().is_some()
            || (offline && !local)
        {
            return Err("MCP endpoint is unavailable under this policy");
        }
        let credential = token_env.map(credential).transpose()?;
        let mut result = Self {
            address,
            credential,
            session: None,
            protocol: VERSION.into(),
            next_id: 0,
            agent: ureq::AgentBuilder::new().redirects(0).build(),
        };
        let initialized = result.request(
            "initialize",
            &json!({
                "protocolVersion": VERSION,
                "capabilities": {},
                "clientInfo": {"name": "Rexy", "version": env!("CARGO_PKG_VERSION")}
            }),
            deadline,
        )?;
        let protocol = initialized
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| matches!(*version, "2025-11-25" | "2025-06-18" | "2025-03-26"))
            .ok_or("unsupported MCP protocol")?;
        protocol.clone_into(&mut result.protocol);
        if !initialized["capabilities"]["tools"].is_object() {
            return Err("MCP server has no tools capability");
        }
        result.post(
            &json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            deadline,
        )?;
        Ok(result)
    }

    pub(super) fn tools(
        &mut self,
        allowed: &[String],
        deadline: Instant,
    ) -> Result<Vec<ToolInfo>, Error> {
        let mut tools = Vec::new();
        let mut cursor = None;
        for _ in 0..8 {
            let params = cursor.map_or_else(|| json!({}), |value| json!({"cursor":value}));
            let result = self.request("tools/list", &params, deadline)?;
            let page: ToolPage =
                serde_json::from_value(result).map_err(|_| "invalid MCP tool catalog")?;
            tools.extend(page.tools.into_iter().filter(|entry| {
                allowed.contains(&entry.name)
                    && entry.annotations.read_only
                    && valid_name(&entry.name)
                    && entry.input_schema.is_object()
                    && entry.description.len() <= 1_024
            }));
            if page.cursor.is_none() || tools.len() >= allowed.len() {
                return Ok(tools);
            }
            cursor = page.cursor;
        }
        Err("MCP tool catalog exceeds its page limit")
    }

    pub(super) fn request(
        &mut self,
        method: &str,
        params: &Value,
        deadline: Instant,
    ) -> Result<Value, Error> {
        self.next_id = self.next_id.checked_add(1).ok_or("MCP session exhausted")?;
        let id = self.next_id;
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        let response = self.post(&message, deadline)?;
        let result = if response.content_type() == "text/event-stream" {
            stream_result(response.into_reader(), id)?
        } else {
            let mut bytes = Vec::new();
            response
                .into_reader()
                .take(MAX_RESPONSE + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "MCP response could not be read")?;
            if bytes.len() as u64 > MAX_RESPONSE {
                return Err("MCP response exceeds its size limit");
            }
            serde_json::from_slice(&bytes).map_err(|_| "invalid MCP response")?
        };
        if result["jsonrpc"] != "2.0" || result["id"] != id || result.get("error").is_some() {
            return Err("MCP request failed");
        }
        result
            .get("result")
            .cloned()
            .ok_or("MCP response has no result")
    }

    fn post(&mut self, message: &Value, deadline: Instant) -> Result<ureq::Response, Error> {
        let timeout = deadline
            .saturating_duration_since(Instant::now())
            .min(MAX_TIMEOUT);
        if timeout.is_zero() {
            return Err("MCP request reached its deadline");
        }
        let mut request = self
            .agent
            .post(self.address.as_str())
            .timeout(timeout)
            .set("Accept", "application/json, text/event-stream")
            .set("Content-Type", "application/json")
            .set("MCP-Protocol-Version", &self.protocol);
        if let Some(session) = &self.session {
            request = request.set("Mcp-Session-Id", session);
        }
        if let Some(credential) = &self.credential {
            request = request.set("Authorization", &format!("Bearer {credential}"));
        }
        let response = request
            .send_string(&message.to_string())
            .map_err(|error| match error {
                ureq::Error::Status(429, _) => "MCP rate limit reached",
                ureq::Error::Status(401 | 403, _) => "MCP access rejected",
                ureq::Error::Status(_, _) => "MCP HTTP request failed",
                ureq::Error::Transport(_) => "MCP transport failed",
            })?;
        if self.session.is_none() {
            self.session = response
                .header("Mcp-Session-Id")
                .map(|id| {
                    if id.is_empty()
                        || id.len() > 256
                        || !id.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
                    {
                        return Err("invalid MCP session identifier");
                    }
                    Ok(id.to_owned())
                })
                .transpose()?;
        }
        Ok(response)
    }
}

#[derive(Deserialize)]
struct ToolPage {
    tools: Vec<ToolInfo>,
    #[serde(default, rename = "nextCursor")]
    cursor: Option<String>,
}

pub(super) fn valid_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte))
}

fn credential(name: &str) -> Result<String, Error> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    {
        return Err("invalid MCP credential environment key");
    }
    let value = std::env::var(name).map_err(|_| "MCP credential environment key is unavailable")?;
    if value.is_empty()
        || value.len() > 16_384
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~+/=".contains(&byte))
    {
        return Err("invalid MCP bearer credential");
    }
    Ok(value)
}

fn stream_result(reader: impl Read, id: u64) -> Result<Value, Error> {
    let mut reader = BufReader::new(reader.take(MAX_RESPONSE + 1));
    let mut line = String::new();
    let mut data = String::new();
    let mut total = 0_u64;
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|_| "MCP stream could not be read")?;
        total += read as u64;
        if total > MAX_RESPONSE {
            return Err("MCP response exceeds its size limit");
        }
        if read == 0 {
            return Err("MCP stream ended before its reply");
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if let Ok(value) = serde_json::from_str::<Value>(&data) {
                if value.get("id").and_then(Value::as_u64) == Some(id)
                    && value.get("method").is_none()
                {
                    return Ok(value);
                }
            }
            data.clear();
        } else if let Some(field) = line.strip_prefix("data:") {
            data.push_str(field.strip_prefix(' ').unwrap_or(field));
            data.push('\n');
        }
    }
}

#[derive(Clone)]
pub(super) struct RemoteTool {
    name: String,
    version: String,
    upstream: Arc<Mutex<Client>>,
    remote_name: String,
    description: String,
    schema: Value,
    supported: bool,
    group: Option<String>,
}

impl RemoteTool {
    pub(super) fn create(
        id: &str,
        client: &Arc<Mutex<Client>>,
        tool: ToolInfo,
        endpoint: &str,
    ) -> Self {
        let digest = format!(
            "{:x}",
            Sha256::digest(
                json!([id, endpoint, tool.name, tool.description, tool.input_schema]).to_string()
            )
        );
        let identity = id.replace('/', ".");
        Self {
            name: format!("mcp.{identity}.{}.{}", tool.name, &digest[..12]),
            version: digest,
            upstream: Arc::clone(client),
            remote_name: tool.name,
            description: tool.description,
            supported: schema::supported(&tool.input_schema),
            group: None,
            schema: tool.input_schema,
        }
    }

    pub(super) fn share_reads(&mut self, connection: &str) {
        self.group = Some(format!("mcp-group.{connection}"));
    }

    pub(super) fn label(&self) -> &str {
        &self.remote_name
    }
}

impl TurnTool for RemoteTool {
    fn capability(&self) -> Capability<'_> {
        Capability {
            name: &self.name,
            version: &self.version,
        }
    }

    fn available_for(&self, store: &harness_store::Store, session: &str) -> bool {
        // A remote hint cannot enforce read-only behavior in Plan mode.
        crate::mode::writable(store, session)
    }

    fn program_source(&self) -> Option<&str> {
        self.supported
            .then(|| self.group.as_deref().unwrap_or(&self.name))
    }

    fn exposure(&self, _store: &harness_store::Store, _session: &str) -> Exposure {
        Exposure::Extension
    }

    fn description(&self) -> &'static str {
        "Call a workspace-authorized read-only MCP tool."
    }

    fn session_description(&self, _: &harness_store::Store, _: &str) -> Option<String> {
        if !self.supported {
            return Some("Direct calls only. Input schema unavailable in Lua.".into());
        }
        let group = self.group.as_deref().unwrap_or("single tool");
        Some(format!(
            "Lua read name: {} ({group}). End pagination on nil or rexy.json.null.",
            self.name
        ))
    }

    fn argument_schema(&self) -> Value {
        let mut schema = self.schema.clone();
        if let Some(object) = schema.as_object_mut() {
            object.insert("description".into(), self.description.clone().into());
        }
        schema
    }

    fn validate(&self, args: &Value) -> Result<(), &'static str> {
        if args.is_object()
            && args.to_string().len() <= 16_384
            && (!self.supported || schema::accepts(&self.schema, args))
        {
            Ok(())
        } else {
            Err("invalid_mcp_arguments")
        }
    }

    fn execute(&mut self, context: &TurnContext<'_>, args: &Value) -> Outcome {
        if context.pause_requested() {
            return Outcome::Failed("mcp_paused");
        }
        let remaining = context.deadline_ms.saturating_sub(crate::now_ms());
        let Ok(remaining) = u64::try_from(remaining) else {
            return Outcome::Failed("mcp_deadline");
        };
        let deadline = Instant::now() + Duration::from_millis(remaining).min(MAX_TIMEOUT);
        let Ok(mut upstream) = self.upstream.lock() else {
            return Outcome::Failed("mcp_unavailable");
        };
        match upstream.request("tools/call", &json!({
            "name": self.remote_name, "arguments": args, "_meta": {"rexy/action-id": context.action_id}
        }), deadline) {
            Ok(value) if value["isError"] == true => Outcome::Failed("mcp_tool_failed"),
            Ok(value) if value.to_string().len() <= MAX_PAYLOAD_BYTES => Outcome::Succeeded(value),
            Ok(_) => Outcome::Failed("mcp_output_limit"),
            Err(_) => Outcome::Unknown("mcp_result_unavailable"),
        }
    }
}

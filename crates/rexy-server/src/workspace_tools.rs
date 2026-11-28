use crate::workspace::{self, Page, Workspace};
use harness_runtime::gateway::{Capability, Gateway, Outcome, TurnContext, TurnTool};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    sync::Arc,
    time::{Duration, Instant},
};

const VERSION: &str = "1";
const OUTPUT_BYTES: usize = 3_600;

pub(crate) const PINS: [Capability<'static>; 3] = [
    Capability {
        name: "workspace.list",
        version: VERSION,
    },
    Capability {
        name: "workspace.read",
        version: VERSION,
    },
    Capability {
        name: "workspace.search",
        version: VERSION,
    },
];

pub(crate) fn register(
    gateway: &mut Gateway<'_>,
    workspace: &Arc<Workspace>,
) -> Result<(), harness_runtime::gateway::Error> {
    for kind in [Kind::List, Kind::Read, Kind::Search] {
        gateway.register_turn_tool(Adapter {
            workspace: workspace.clone(),
            kind,
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Kind {
    List,
    Read,
    Search,
}

struct Adapter {
    workspace: Arc<Workspace>,
    kind: Kind,
}

impl TurnTool for Adapter {
    fn capability(&self) -> Capability<'_> {
        match self.kind {
            Kind::List => PINS[0],
            Kind::Read => PINS[1],
            Kind::Search => PINS[2],
        }
    }

    fn description(&self) -> &'static str {
        match self.kind {
            Kind::List => "List files and subdirectories in one workspace directory.",
            Kind::Read => {
                "Read a UTF-8 workspace file. For a user reference such as @src/main.rs or @\"path with spaces\", pass the relative path without @ or quotes. Returns paths, line numbers, and text."
            }
            Kind::Search => {
                "Search UTF-8 files in a workspace directory for a literal, case-sensitive string."
            }
        }
    }

    fn argument_schema(&self) -> Value {
        let directory = json!({"type":"string","description":"Workspace-relative directory. Use . for the workspace root."});
        match self.kind {
            Kind::List => json!({
                "type":"object","properties":{"path":directory},"required":["path"],"additionalProperties":false,
            }),
            Kind::Read => json!({
                "type":"object",
                "properties":{
                    "path":{"type":"string","description":"Workspace-relative file path."},
                    "first":{"type":"integer","minimum":1,"default":1},
                    "count":{"type":"integer","minimum":1,"maximum":40,"default":12}
                },
                "required":["path"],"additionalProperties":false,
            }),
            Kind::Search => json!({
                "type":"object",
                "properties":{"path":directory,"query":{"type":"string","minLength":1,"maxLength":256}},
                "required":["path","query"],"additionalProperties":false,
            }),
        }
    }

    fn validate(&self, arguments: &Value) -> Result<(), &'static str> {
        self.kind.parse(arguments).map(|_| ())
    }

    fn execute(&mut self, context: &TurnContext<'_>, arguments: &Value) -> Outcome {
        let next_check = Cell::new(Instant::now());
        let interrupted = Cell::new(false);
        let stop = || {
            let now = Instant::now();
            if now >= next_check.get() {
                next_check.set(now + Duration::from_millis(20));
                interrupted
                    .set(context.pause_requested() || crate::now_ms() >= context.deadline_ms);
            }
            interrupted.get()
        };
        let arguments = match self.kind.parse(arguments) {
            Ok(arguments) => arguments,
            Err(code) => return Outcome::Failed(code),
        };
        let result = match arguments {
            Arguments::List { path } => self.workspace.list(&path, &stop).and_then(fit),
            Arguments::Read { path, first, count } => self
                .workspace
                .read(&path, first, count, &stop)
                .and_then(fit),
            Arguments::Search { path, query } => {
                self.workspace.search(&path, &query, &stop).and_then(fit)
            }
        };
        match result {
            Ok(value) => Outcome::Succeeded(value),
            Err(error) => Outcome::Failed(error.code()),
        }
    }

    fn reconcile(&mut self, _context: &TurnContext<'_>) -> Option<Outcome> {
        // No durable external effect may be left by these read-only adapters.
        Some(Outcome::Failed("workspace_read_interrupted"))
    }
}

impl Kind {
    fn parse(self, value: &Value) -> Result<Arguments, &'static str> {
        const INVALID: &str = "invalid_workspace_arguments";
        match self {
            Self::List => {
                let input: List = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                directory(&input.path)?;
                Ok(Arguments::List { path: input.path })
            }
            Self::Read => {
                let input: Read = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                if !workspace::valid_path(&input.path) {
                    return Err("invalid_workspace_path");
                }
                if input.first == 0 || !(1..=40).contains(&input.count) {
                    return Err(INVALID);
                }
                Ok(Arguments::Read {
                    path: input.path,
                    first: input.first,
                    count: input.count,
                })
            }
            Self::Search => {
                let input: Search = serde_json::from_value(value.clone()).map_err(|_| INVALID)?;
                directory(&input.path)?;
                if input.query.is_empty()
                    || input.query.len() > 256
                    || input.query.chars().any(char::is_control)
                {
                    return Err(INVALID);
                }
                Ok(Arguments::Search {
                    path: input.path,
                    query: input.query,
                })
            }
        }
    }
}

fn directory(path: &str) -> Result<(), &'static str> {
    if path == "." || workspace::valid_path(path) {
        return Ok(());
    }
    Err("invalid_workspace_path")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    path: String,
    #[serde(default = "first_line")]
    first: usize,
    #[serde(default = "read_count")]
    count: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    path: String,
    query: String,
}

fn first_line() -> usize {
    1
}
fn read_count() -> usize {
    12
}

enum Arguments {
    List {
        path: String,
    },
    Read {
        path: String,
        first: usize,
        count: usize,
    },
    Search {
        path: String,
        query: String,
    },
}

fn fit<T: Serialize>(mut page: Page<T>) -> Result<Value, workspace::Error> {
    loop {
        let bytes = serde_json::to_vec(&page).map_err(|_| workspace::Error::Unavailable)?;
        if bytes.len() <= OUTPUT_BYTES {
            return serde_json::from_slice(&bytes).map_err(|_| workspace::Error::Unavailable);
        }
        page.items.pop();
        page.truncated = true;
    }
}

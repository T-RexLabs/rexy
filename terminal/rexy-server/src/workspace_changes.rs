use crate::workspace::{Error, Workspace};
use harness_store::Store;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

const MAX_READS: u32 = 64;
const MAX_FILES: usize = 12;
/// Large enough to hold a whole `workspace.read` result, which carries the revision this check compares.
const MAX_PAYLOAD_BYTES: u32 = 24 * 1024;
const CHECK_BUDGET: Duration = Duration::from_millis(100);

#[derive(Default, Serialize)]
pub(crate) struct WorkspaceChanges {
    checked: usize,
    partial: bool,
    paths: Vec<PathChange>,
}

#[derive(Serialize)]
struct PathChange {
    path: String,
    read_sequence: i64,
    state: Change,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Modified,
    Unavailable,
}

#[derive(Deserialize)]
struct ReadArguments {
    path: String,
    format: Option<String>,
}

#[derive(Deserialize)]
struct ReadOutput {
    revision: String,
}

pub(crate) fn observe(
    workspace: &Workspace,
    store: &Store,
    session: &str,
) -> Option<WorkspaceChanges> {
    let started = Instant::now();
    let stop = || started.elapsed() >= CHECK_BUDGET;
    let mut report = WorkspaceChanges::default();
    let Ok(reads) =
        store.recent_tool_outputs(session, "workspace.read", MAX_READS + 1, MAX_PAYLOAD_BYTES)
    else {
        report.partial = true;
        return Some(report);
    };
    if reads.is_empty() {
        return None;
    }

    report.partial = reads.len() > MAX_READS as usize;
    let mut seen = HashSet::new();
    for read in reads.into_iter().take(MAX_READS as usize) {
        let Ok(arguments) = serde_json::from_slice::<ReadArguments>(&read.arguments) else {
            report.partial = true;
            continue;
        };
        // A version check must not replace the last read of the actual contents.
        if arguments.format.as_deref() == Some("revision") || !seen.insert(arguments.path.clone()) {
            continue;
        }
        if report.checked == MAX_FILES || stop() {
            report.partial = true;
            break;
        }
        let Ok(output) = serde_json::from_slice::<ReadOutput>(&read.output) else {
            report.partial = true;
            continue;
        };
        let state = match workspace.file_digest_until(&arguments.path, &stop) {
            Ok(revision) if revision == output.revision => None,
            Ok(_) => Some(Change::Modified),
            Err(Error::Interrupted) => {
                report.partial = true;
                break;
            }
            Err(_) => Some(Change::Unavailable),
        };
        report.checked += 1;
        if let Some(state) = state {
            report.paths.push(PathChange {
                path: arguments.path,
                read_sequence: read.sequence,
                state,
            });
        }
    }
    Some(report)
}

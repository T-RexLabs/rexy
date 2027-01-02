use crate::workspace::{Error, Workspace};
use harness_store::Store;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    unchanged_reads: Vec<i64>,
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
    include_matches: bool,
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
    // A paged read can produce many results for one file. Compare each page
    // with the same live revision without opening the file again.
    let mut seen = HashMap::<String, Option<String>>::new();
    for read in reads.into_iter().take(MAX_READS as usize) {
        let Ok(arguments) = serde_json::from_slice::<ReadArguments>(&read.arguments) else {
            report.partial = true;
            continue;
        };
        // A version check must not replace the last read of the actual contents.
        if arguments.format.as_deref() == Some("revision") {
            continue;
        }
        if stop() {
            report.partial = true;
            break;
        }
        let output = || serde_json::from_slice::<ReadOutput>(&read.output);
        if let Some(verified) = seen.get(&arguments.path) {
            if include_matches
                && verified
                    .as_ref()
                    .is_some_and(|revision| output().is_ok_and(|page| page.revision == *revision))
            {
                report.unchanged_reads.push(read.sequence);
            }
            continue;
        }
        if seen.len() == MAX_FILES {
            report.partial = true;
            break;
        }
        let verified = seen.entry(arguments.path.clone()).or_default();
        let Ok(output) = output() else {
            report.partial = true;
            continue;
        };
        let state = match workspace.file_digest_until(&arguments.path, &stop) {
            Ok(revision) if revision == output.revision => {
                if include_matches {
                    *verified = Some(revision);
                    report.unchanged_reads.push(read.sequence);
                }
                None
            }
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

//! The line a supervised workspace server prints when startup ends.

use rexy_protocol::RemoteError;
use serde::{Deserialize, Serialize};
use std::io::{self, Write};

/// How startup ended for a server that keeps running or stops for setup.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Report {
    /// The socket accepts clients.
    Ready,
    /// Settings must change before the server can start.
    Issue(RemoteError),
}

pub(crate) fn report(report: &Report) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, report)?;
    output.write_all(b"\n")?;
    output.flush()
}

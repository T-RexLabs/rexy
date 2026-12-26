//! Deliver explicit user copies to the local Mac or the enclosing terminal.

use std::io::{self, Write};

pub(crate) fn remote() -> bool {
    ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|name| std::env::var_os(name).is_some())
}

/// A terminal can consume Cmd+C before Rexy sees it. Only copy on release
/// when the client can address the local pasteboard directly.
pub(crate) fn copy_on_release() -> bool {
    cfg!(target_os = "macos") && !remote()
}

pub(crate) fn copy(text: &str) -> io::Result<&'static str> {
    #[cfg(target_os = "macos")]
    if copy_on_release() {
        let mut command = std::process::Command::new("/usr/bin/pbcopy");
        command.env("LC_ALL", "en_US.UTF-8");
        write_clipboard(&mut command, text)?;
        return Ok("Copied to clipboard.");
    }

    // OSC 52 has no acknowledgement from the receiving terminal.
    let mut out = io::stdout().lock();
    write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes()))?;
    out.flush()?;
    Ok("Sent copy request to terminal.")
}

#[cfg(target_os = "macos")]
fn write_clipboard(command: &mut std::process::Command, text: &str) -> io::Result<()> {
    use std::process::Stdio;

    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("Missing clipboard input"))
        .and_then(|mut input| input.write_all(text.as_bytes()));

    // Close stdin before waiting and reap the child even if the write failed.
    let status = child.wait()?;
    written?;
    if !status.success() {
        return Err(io::Error::other(format!("pbcopy failed ({status})")));
    }
    Ok(())
}

fn base64(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        encoded.push(char::from(DIGITS[usize::from(a >> 2)]));
        encoded.push(char::from(DIGITS[usize::from((a & 3) << 4 | b >> 4)]));
        encoded.push(if chunk.len() > 1 {
            char::from(DIGITS[usize::from((b & 15) << 2 | c >> 6)])
        } else {
            '='
        });
        encoded.push(if chunk.len() > 2 {
            char::from(DIGITS[usize::from(c & 63)])
        } else {
            '='
        });
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn clipboard_helper_receives_exact_text_and_reports_failure() -> io::Result<()> {
        use std::process::Command;

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("received");
        let text = "Rexy 界\nsecond line\n".repeat(8192);
        write_clipboard(Command::new("/usr/bin/tee").arg(&path), &text)?;
        assert_eq!(std::fs::read_to_string(path)?, text);
        assert!(write_clipboard(&mut Command::new("/usr/bin/false"), "").is_err());
        Ok(())
    }

    #[test]
    fn clipboard_payload_encoding() {
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64("界".as_bytes()), "55WM");
    }
}

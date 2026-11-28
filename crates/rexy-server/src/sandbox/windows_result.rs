use super::output::{RunOutput, Termination};
use std::io;

pub(super) const OUTPUT_LIMIT: usize = 32 * 1024;
const HEADER_LIMIT: usize = 128;
#[cfg(windows)]
pub(super) const FRAME_LIMIT: usize = HEADER_LIMIT + 2 * OUTPUT_LIMIT;

pub(super) fn decode(frame: &[u8]) -> io::Result<RunOutput> {
    let newline = frame
        .iter()
        .take(HEADER_LIMIT)
        .position(|byte| *byte == b'\n')
        .ok_or_else(invalid_result)?;
    let header = std::str::from_utf8(&frame[..newline]).map_err(|_| invalid_result())?;
    let mut fields = header.split_ascii_whitespace();
    if fields.next() != Some("REXY/1") {
        return Err(invalid_result());
    }
    let termination = match fields.next() {
        Some("exit") => Termination::Exited,
        Some("cancelled") => Termination::Cancelled,
        Some("time_limit") => Termination::TimedOut,
        Some("output_limit") => Termination::OutputLimit,
        _ => return Err(invalid_result()),
    };
    let code = fields
        .next()
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(invalid_result)?;
    let mut sizes = fields.map(|value| {
        value
            .parse::<usize>()
            .ok()
            .filter(|length| *length <= OUTPUT_LIMIT)
    });
    let stdout = sizes.next().flatten().ok_or_else(invalid_result)?;
    let stderr = sizes.next().flatten().ok_or_else(invalid_result)?;
    let output = &frame[newline + 1..];
    if output.len() != stdout + stderr || sizes.next().is_some() {
        return Err(invalid_result());
    }
    let (stdout, stderr) = output.split_at(stdout);
    Ok(RunOutput {
        termination,
        exit_code: (termination == Termination::Exited)
            .then(|| i32::from_ne_bytes(code.to_ne_bytes())),
        stdout: String::from_utf8_lossy(stdout).into_owned(),
        stderr: String::from_utf8_lossy(stderr).into_owned(),
    })
}

fn invalid_result() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid Windows sandbox result")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_windows_exit_codes_and_preserves_both_output_boundaries() -> io::Result<()> {
        let result = decode(b"REXY/1 exit 4294967295 3 2\na\0\xffbc")?;
        assert_eq!(result.termination, Termination::Exited);
        assert_eq!(result.exit_code, Some(-1));
        assert_eq!(result.stdout, "a\0\u{fffd}");
        assert_eq!(result.stderr, "bc");
        Ok(())
    }

    #[test]
    fn rejects_extra_truncated_and_oversize_frames() {
        assert!(decode(b"REXY/1 exit 0 2 0\nx").is_err());
        assert!(decode(b"REXY/1 exit 0 0 0\nx").is_err());
        assert!(decode(b"REXY/1 exit 0 32769 0\n").is_err());
        assert!(decode(b"REXY/1 exit 0 0 0 1\n").is_err());
    }
}

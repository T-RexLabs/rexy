//! Shared lexical rules for workspace file references. The server still checks each open.

use std::path::Path;

/// Maximum number of relative path components.
pub const MAX_DEPTH: usize = 24;
/// Maximum UTF-8 length of a workspace reference.
pub const MAX_PATH_BYTES: usize = 512;

/// Whether a relative name is eligible for workspace lookup.
pub fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_PATH_BYTES
        && path.split('/').count() <= MAX_DEPTH
        && path.split('/').all(allowed_name)
}

fn allowed_name(name: &str) -> bool {
    if name.is_empty()
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, ':' | '\\' | '~'))
    {
        return false;
    }
    let lower = name.to_uppercase().to_lowercase();
    let before_dot = lower.split('.').next().unwrap_or_default();
    let dos_device = matches!(
        before_dot,
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || (before_dot.starts_with("com") || before_dot.starts_with("lpt"))
        && before_dot[3..].chars().count() == 1
        && before_dot[3..]
            .chars()
            .all(|ch| ch.is_ascii_digit() || matches!(ch, '¹' | '²' | '³'));
    if dos_device
        || matches!(lower.as_str(), ".env" | ".envrc")
        || lower.starts_with(".env.")
        || lower.starts_with(".env-")
    {
        return false;
    }
    let private_name = matches!(
        lower.as_str(),
        ".aws"
            | ".codex"
            | ".docker"
            | ".git"
            | ".git-credentials"
            | ".rexy-input"
            | ".gnupg"
            | ".kube"
            | ".netrc"
            | ".npmrc"
            | ".pypirc"
            | ".ssh"
            | "credentials"
            | "credentials.json"
            | "secrets.json"
            | "secrets.yaml"
            | "secrets.yml"
            | "id_dsa"
            | "id_ecdsa"
            | "id_ed25519"
            | "id_rsa"
    );
    let private_extension = Path::new(&lower).extension().is_some_and(|extension| {
        ["env", "pem", "key", "p12", "pfx"]
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    });
    let rexy_state = (lower.starts_with("offline-") || lower.starts_with("workspace-"))
        && lower.split_once('-').is_some_and(|(_, suffix)| {
            suffix.len() >= 72
                && suffix.as_bytes()[..64].iter().all(u8::is_ascii_hexdigit)
                && suffix[64..].starts_with(".sqlite3")
        });
    let shared_state = [
        "offline.sqlite3",
        "workspace.sqlite3",
        "rexy-shares-offline.sqlite3",
        "rexy-shares-workspace.sqlite3",
    ]
    .iter()
    .any(|filename| {
        lower == *filename
            || lower
                .strip_prefix(filename)
                .is_some_and(|suffix| matches!(suffix, "-wal" | "-shm" | "-journal"))
    });
    !(private_name
        || shared_state
        || private_extension
        || rexy_state
        || lower.starts_with("rexy-stage-")
        || lower.starts_with("rexy-edit-")
        || lower.starts_with("rexy-vm-")
        || lower.starts_with("rexy-win-")
        || matches!(
            lower.as_str(),
            "rexy-macos-sandbox" | "rexy-macos-dev-sandbox" | "rexy-windows-sandbox"
        ))
}

use serde_json::json;
use std::path::Path;

pub fn write_file_goal_registry(
    path: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    use sha2::{Digest, Sha256};
    std::fs::create_dir(path)?;
    let checker = r#"#!/bin/sh
input=$(/bin/cat)
field() { printf '%s' "$input" | /usr/bin/sed -nE 's/.*"'"$1"'":"([^"]+)".*/\1/p'; }
goal=$(printf '%s' "$input" | /usr/bin/sed -nE 's/.*"goal_id":([0-9]+).*/\1/p')
result=fail
[ "$(field expected)" != "$(field observed)" ] || result=pass
printf '{"schema":1,"goal_id":%s,"contract_digest":"%s","evidence_digest":"%s","verifier_digest":"%s","verdict":"%s","checks":[{"id":"content_matches","result":"%s"}],"diagnostic":null}' \
  "$goal" "$(field contract_digest)" "$(field evidence_digest)" "$(field verifier_digest)" "$result" "$result"
"#;
    std::fs::write(path.join("checker"), checker)?;
    let digest = format!("sha256:{:x}", Sha256::digest(checker.as_bytes()));
    let registry = json!({
        "schema": 1,
        "contracts": [{
            "schema": 1, "id": "workspace.file", "revision": "1",
            "goal_kind": "workspace.file",
            "collector": { "id": "workspace-file", "version": "1" },
            "evidence_schema": "workspace-file-v1",
            "required_checks": ["content_matches"],
            "executable": "checker", "verifier_digest": digest,
            "approval": { "owner": "test host", "reference": "fixture" }
        }],
        "active": [{ "id": "workspace.file", "revision": "1" }]
    });
    std::fs::write(path.join("registry.json"), serde_json::to_vec(&registry)?)?;
    Ok(())
}

//! `/permissions`: show host command permissions and remove saved rules.

use rexy_protocol::{Call, PermissionsInfo};

/// Usage shown when the arguments are not understood.
const USAGE: &str = "Use /permissions, or /permissions forget RULE to remove a saved rule.";

/// The server call for `/permissions` with these arguments.
pub(crate) fn call(arguments: &str) -> Result<Call, String> {
    let arguments = arguments.trim();
    if arguments.is_empty() {
        return Ok(Call::Permissions);
    }
    match arguments.split_once(char::is_whitespace) {
        Some(("forget", rule)) if !rule.trim().is_empty() => Ok(Call::PermissionsForget {
            rule: rule.split_whitespace().collect::<Vec<_>>().join(" "),
        }),
        _ => Err(USAGE.into()),
    }
}

/// The permissions as the result panel shows them.
pub(crate) fn text(info: &PermissionsInfo) -> String {
    let mut lines = Vec::new();
    if info.host {
        let network = if info.network { "on" } else { "off" };
        lines.push(format!(
            "Commands run on this machine in the workspace · network {network}"
        ));
    } else {
        lines.push("Commands run in the native sandbox, not on this machine.".to_owned());
    }
    for (heading, rules) in [
        ("Allow", &info.allow),
        ("Ask", &info.ask),
        ("Deny", &info.deny),
        ("Always allowed here", &info.saved),
    ] {
        lines.push(String::new());
        if rules.is_empty() {
            lines.push(format!("{heading}  none"));
        } else {
            lines.push(heading.to_owned());
            lines.extend(rules.iter().map(|rule| format!("  {rule}")));
        }
    }
    lines.push(String::new());
    lines.push("Read-only commands such as ls, rg, and git status need no rule.".to_owned());
    lines.push("High-risk commands always ask, even when a rule allows them.".to_owned());
    if !info.saved.is_empty() {
        lines.push("Remove a saved rule with /permissions forget RULE.".to_owned());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_list_and_forget() {
        assert!(matches!(call(""), Ok(Call::Permissions)));
        assert!(matches!(
            call("forget  cargo   test *"),
            Ok(Call::PermissionsForget { rule }) if rule == "cargo test *"
        ));
        assert!(call("forget").is_err());
        assert!(call("forgetful x").is_err());
    }

    #[test]
    fn shows_every_rule_group() {
        let info = PermissionsInfo {
            host: true,
            network: false,
            allow: vec!["cargo test *".into()],
            saved: vec!["touch *".into()],
            ..PermissionsInfo::default()
        };
        let text = text(&info);
        assert!(text.contains("network off"), "{text}");
        assert!(text.contains("Allow\n  cargo test *"), "{text}");
        assert!(text.contains("Deny  none"), "{text}");
        assert!(text.contains("Always allowed here\n  touch *"), "{text}");
        assert!(text.contains("/permissions forget RULE"), "{text}");
    }
}

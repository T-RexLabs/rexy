//! `/permissions`: show host command permissions and remove saved rules.

use rexy_protocol::{Call, PermissionProfile, PermissionsInfo};

/// Usage shown when the arguments are not understood.
const USAGE: &str =
    "Use /permissions [restricted|standard|trusted|clear|untrust TOOL|forget RULE].";

/// The server call for `/permissions` with these arguments.
pub(crate) fn call(session: &str, arguments: &str) -> Result<Call, String> {
    let arguments = arguments.trim();
    let profile = match arguments {
        "restricted" => Some(PermissionProfile::Restricted),
        "standard" => Some(PermissionProfile::Standard),
        "trusted" => Some(PermissionProfile::Trusted),
        _ => None,
    };
    if matches!(arguments, "" | "clear") || profile.is_some() {
        return Ok(Call::SessionPermissions {
            session: session.into(),
            profile,
            clear: arguments == "clear",
        });
    }
    match arguments.split_once(char::is_whitespace) {
        Some(("untrust", program)) if program.split_whitespace().count() == 1 => {
            Ok(Call::PermissionsUntrust {
                program: program.trim().into(),
            })
        }
        Some(("forget", rule)) if !rule.trim().is_empty() => Ok(Call::PermissionsForget {
            rule: rule.split_whitespace().collect::<Vec<_>>().join(" "),
        }),
        _ => Err(USAGE.into()),
    }
}

pub(crate) const PROFILES: [(PermissionProfile, &str); 3] = [
    (
        PermissionProfile::Restricted,
        "Review unclassified commands",
    ),
    (PermissionProfile::Standard, "Run confined commands offline"),
    (
        PermissionProfile::Trusted,
        "Use configured network and trusted tools",
    ),
];

pub(crate) fn choices(prefix: &str) -> Vec<crate::ui::Choice> {
    PROFILES
        .iter()
        .filter(|(profile, _)| profile.name().starts_with(prefix))
        .map(|(profile, description)| crate::ui::Choice {
            value: profile.name().into(),
            description: (*description).into(),
        })
        .collect()
}

/// The permissions as the result panel shows them.
pub(crate) fn text(info: &PermissionsInfo) -> String {
    let mut lines = Vec::new();
    if info.host {
        let network = match (info.network, info.profile) {
            (false, _) => "off",
            (true, Some(PermissionProfile::Restricted)) => "off except reviewed remote Git writes",
            (true, Some(PermissionProfile::Standard)) => "by request",
            (true, _) => "on for ordinary commands",
        };
        lines.push(format!(
            "Commands run on this machine in the workspace · network {network}"
        ));
        if !info.reviewer.is_empty() {
            lines.push(format!("Command review · {}", info.reviewer));
        }
        if matches!(
            info.profile,
            Some(PermissionProfile::Standard | PermissionProfile::Trusted)
        ) {
            lines.push(if info.network {
                "User configuration · review in F2 · ! --user-config [--network] COMMAND".into()
            } else {
                "User configuration · review in F2 · ! --user-config COMMAND".into()
            });
        }
    } else {
        lines.push("Commands run in the native sandbox, not on this machine.".to_owned());
    }
    for (heading, rules) in [
        ("Session grants", &info.session_grants),
        (
            "Workspace tools · Trusted only · /permissions untrust TOOL",
            &info.trusted_tools,
        ),
        (
            "User tools · Trusted only · edit init.lua",
            &info.user_tools,
        ),
        (
            if info.profile == Some(PermissionProfile::Restricted)
                || (!info.network && !info.services_only)
            {
                "Services · disabled"
            } else {
                "Services · ask each time"
            },
            &info.services,
        ),
        ("Allow", &info.allow),
        ("Ask", &info.ask),
        ("Deny", &info.deny),
        ("Always allowed here", &info.saved),
    ] {
        if rules.is_empty() && matches!(heading, "Allow" | "Ask" | "Deny") {
            lines.push(format!("{heading}  none"));
        } else if !rules.is_empty() {
            lines.push(String::new());
            lines.push(heading.to_owned());
            lines.extend(rules.iter().map(|rule| format!("  {rule}")));
        }
    }
    lines.push(String::new());
    lines.push("Read-only commands such as ls, rg, and git status need no rule.".to_owned());
    lines.push("High-risk commands always ask, even when a rule allows them.".to_owned());
    if !info.session_grants.is_empty() {
        lines.push("Revoke session grants with /permissions clear.".to_owned());
    }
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
        assert!(matches!(
            call("main", ""),
            Ok(Call::SessionPermissions {
                profile: None,
                clear: false,
                ..
            })
        ));
        assert!(matches!(
            call("main", "forget  cargo   test *"),
            Ok(Call::PermissionsForget { rule }) if rule == "cargo test *"
        ));
        assert!(call("main", "forget").is_err());
        assert!(call("main", "forgetful x").is_err());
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

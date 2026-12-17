//! Decide how to admit a command after the scanner and operator rules.
//! The profile selects resources. It never grants access to a saved login.
use super::{is_service, AccessRequest, Arguments, Host};
use rexy_protocol::PermissionProfile;
use rexy_server::permissions::{git, Decision, Verdict};
use serde::Deserialize;

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reviewer {
    #[default]
    Profile,
    Automatic,
    Manual,
}

impl Reviewer {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Automatic => "automatic",
            Self::Manual => "manual",
        }
    }
}

/// A network request must never silently turn into an offline execution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Rule,
    Confined,
    Review,
    Ask,
    Resources,
}

pub(super) fn route(
    profile: PermissionProfile,
    host: &Host,
    args: &Arguments,
    verdict: &Verdict,
) -> Result<Route, &'static str> {
    if verdict.decision == Decision::Deny {
        return Err("operator_command_denied");
    }
    let service = is_service(&args.argv);
    let additional = args.user_config || service || args.access.is_some();
    let trusted = profile == PermissionProfile::Trusted;
    if (additional && profile == PermissionProfile::Restricted)
        || (args.access.is_some() && !host.network)
        || (service && !host.services_enabled)
    {
        return Err("command_access_disabled");
    }
    let manual = args.preview == Some(true)
        || (verdict.decision == Decision::Ask && !verdict.review_eligible);
    if args.user_config || args.multiline() || service {
        return Ok(Route::Resources);
    }
    if let Some(access) = args.access {
        return Ok(
            if access == AccessRequest::Network
                && trusted
                && !manual
                && (verdict.decision == Decision::Allow || host.reviewer == Reviewer::Profile)
            {
                Route::Confined
            } else {
                Route::Resources
            },
        );
    }
    if manual {
        return Ok(Route::Ask);
    }
    if verdict.decision == Decision::Allow {
        return Ok(Route::Rule);
    }
    // Git metadata is a distinct write capability. An independent reviewer
    // can still authorize a scoped local write, always without the network.
    Ok(match host.reviewer {
        Reviewer::Manual => Route::Ask,
        Reviewer::Automatic => Route::Review,
        Reviewer::Profile
            if profile == PermissionProfile::Restricted || git::write(&args.argv).is_some() =>
        {
            Route::Review
        }
        Reviewer::Profile => Route::Confined,
    })
}

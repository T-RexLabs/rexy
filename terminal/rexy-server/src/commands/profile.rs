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
    AutomaticWithEscalation,
    Manual,
}

impl Reviewer {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::Automatic => "automatic",
            Self::AutomaticWithEscalation => "automatic_with_escalation",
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

mod engine;

/// The allowed execution path and the scopes it may obtain from the ledger.
#[derive(Debug)]
pub(super) struct Plan {
    pub route: Route,
    pub network: bool,
    pub session: bool,
    pub tool: bool,
}

/// Re-evaluate the exact reviewed scope against today's operator rules.
/// The ledger still checks the original offer, binding, owner and decision.
pub(super) fn recheck(
    command: &rexy_protocol::CommandSummary,
    decision: rexy_protocol::CommandDecision,
    profile: PermissionProfile,
    host: &Host,
    workspace: &std::path::Path,
) -> Result<(), &'static str> {
    use rexy_protocol::CommandDecision;
    if command.policy == super::ESCALATED_POLICY && command.permission.is_none() {
        return Err("Missing escalation reason. Withdraw this request and try again.");
    }
    let configuration = super::user_config::requested(command);
    let access = if command.policy == super::LOOPBACK_POLICY {
        Some(AccessRequest::Loopback)
    } else if command.policy == crate::sandbox::host_policy(true, false)
        || super::user_config::requests_network(command)
    {
        Some(AccessRequest::Network)
    } else {
        None
    };
    let args = Arguments {
        sandbox_permissions: if command.policy == super::ESCALATED_POLICY {
            super::SandboxPermissions::RequireEscalated
        } else {
            super::SandboxPermissions::UseDefault
        },
        argv: command.argv.clone(),
        directory: command.directory.clone(),
        user_config: configuration,
        access,
        ..Arguments::default()
    };
    let directory = workspace.join(&command.directory);
    let verdict = rexy_server::permissions::check(
        &command.argv,
        &host.rules,
        rexy_server::permissions::risk::Place {
            workspace,
            directory: &directory,
        },
    );
    let plan = plan(profile, host, &args, &verdict)?;
    match decision {
        CommandDecision::ToolWorkspaceApprove if !plan.tool => {
            Err("Workspace tool trust is no longer available.")
        }
        CommandDecision::SessionApprove
        | CommandDecision::ConfigSessionApprove
        | CommandDecision::PrefixSessionApprove
            if !plan.session =>
        {
            Err("This session grant is no longer available.")
        }
        CommandDecision::AlwaysApprove if args.escalated() || !verdict.review_eligible => {
            Err("This rule is no longer available.")
        }
        _ => Ok(()),
    }
}

pub(super) fn plan(
    profile: PermissionProfile,
    host: &Host,
    args: &Arguments,
    verdict: &Verdict,
) -> Result<Plan, &'static str> {
    let inspection = match verdict.decision {
        Decision::Deny => "denied",
        Decision::Allow => "allowed",
        Decision::Ask if verdict.trusted_only && !args.verification => "trusted_shell",
        Decision::Ask if verdict.confined_only => "confined",
        Decision::Ask if verdict.review_eligible => "unknown",
        Decision::Ask => "manual",
    };
    let service = is_service(&args.argv);
    let facts = serde_json::json!({
        "profile": profile.name(),
        "reviewer": host.reviewer.name(),
        "inspection": inspection,
        "preview": args.preview == Some(true) || (args.escalated() && args.preview.is_none()),
        "escalated": args.escalated(),
        "configuration": args.user_config,
        "multiline": args.multiline(),
        "service": service,
        "servicesEnabled": host.services_enabled,
        "network": args.access == Some(AccessRequest::Network),
        "networkEnabled": host.network,
        "loopback": args.access == Some(AccessRequest::Loopback),
        "loopbackSupported": cfg!(target_os = "macos"),
        "gitWrite": git::write(&args.argv).is_some(),
    });
    let context = cedar_policy::Context::from_json_value(facts, None)
        .map_err(|_| "command_policy_invalid")?;
    let permits = |action| engine::permits(&context, action);
    let route = if permits("Execute")? {
        if verdict.decision == Decision::Allow && args.access.is_none() {
            Route::Rule
        } else {
            Route::Confined
        }
    } else if !permits("RequestApproval")? {
        return Err(if verdict.decision == Decision::Deny {
            "operator_command_denied"
        } else if args.access == Some(AccessRequest::Loopback) && !cfg!(target_os = "macos") {
            "command_loopback_unavailable"
        } else {
            "command_access_disabled"
        });
    } else if args.user_config || service || args.multiline() || args.access.is_some() {
        Route::Resources
    } else if permits("DelegateReview")? {
        Route::Review
    } else {
        Route::Ask
    };
    let network = args.escalated()
        || (matches!(route, Route::Rule | Route::Confined) && permits("EnableNetwork")?);
    if route == Route::Confined && args.access == Some(AccessRequest::Network) && !network {
        return Err("command_access_disabled");
    }
    Ok(Plan {
        route,
        network,
        session: (args.user_config || verdict.review_eligible) && permits("UseSessionGrant")?,
        tool: args.user_config && permits("UseToolTrust")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rexy_protocol::PermissionProfile::{Restricted, Standard, Trusted};
    use rexy_server::permissions::{check, risk::Place, rules::Rules};
    use serde_json::json;

    fn evaluate(
        profile: PermissionProfile,
        request: &serde_json::Value,
        network: bool,
    ) -> Result<Plan, &'static str> {
        evaluate_with(profile, request, network, Reviewer::Profile)
    }

    fn evaluate_with(
        profile: PermissionProfile,
        request: &serde_json::Value,
        network: bool,
        reviewer: Reviewer,
    ) -> Result<Plan, &'static str> {
        let args = Arguments::parse(request)?;
        let root = std::path::Path::new("/workspace");
        let rules = Rules::default();
        let verdict = check(
            &args.argv,
            &rules,
            Place {
                workspace: root,
                directory: root,
            },
        );
        let host = Host::new(
            network,
            network,
            reviewer,
            rules,
            super::super::service::Services::default(),
            super::super::user_config::Tools::default(),
        );
        plan(profile, &host, &args, &verdict)
    }

    #[test]
    fn escalation_never_inherits_a_confined_grant() -> Result<(), crate::Failure> {
        let mut request = json!({"argv":["./probe"],"preview":false,
            "sandbox_permissions":"require_escalated", "justification":"Run native test"});
        for argv in [json!(["./probe"]), json!(["git", "status"])] {
            request["argv"] = argv;
            assert_eq!(
                evaluate(Restricted, &request, true).err(),
                Some("command_access_disabled")
            );
            for profile in [Standard, Trusted] {
                assert_eq!(
                    evaluate(profile, &request, false).err(),
                    Some("command_access_disabled")
                );
                for reviewer in [Reviewer::Profile, Reviewer::Manual, Reviewer::Automatic] {
                    let plan = evaluate_with(profile, &request, true, reviewer)?;
                    assert_eq!(plan.route, Route::Ask);
                    assert!(!plan.tool && !plan.session);
                }
            }
        }
        let delegated = |profile, input: &serde_json::Value| {
            evaluate_with(profile, input, true, Reviewer::AutomaticWithEscalation)
        };
        assert_eq!(delegated(Standard, &request)?.route, Route::Ask);
        assert_eq!(delegated(Trusted, &request)?.route, Route::Review);
        request["preview"] = json!(true);
        assert_eq!(delegated(Trusted, &request)?.route, Route::Ask);
        request["preview"] = json!(false);
        request["argv"] = json!(["rm", "-rf", "fixture"]);
        assert_eq!(delegated(Trusted, &request)?.route, Route::Ask);
        Ok(())
    }

    #[test]
    fn escalation_needs_a_bounded_reason_and_cannot_combine_scopes() {
        let mut request = json!({"argv":["./probe"],"sandbox_permissions":"require_escalated"});
        assert!(Arguments::parse(&request).is_err());
        for reason in [" ".into(), "a\nb".into(), "é".repeat(257)] {
            request["justification"] = json!(reason);
            assert!(Arguments::parse(&request).is_err());
        }
        request["justification"] = json!("Run native test");
        for (key, value) in [
            ("sandbox_permissions", json!("use_default")),
            ("access", json!("network")),
            ("user_config", json!(true)),
            ("background", json!(true)),
            ("verification", json!(true)),
            ("edit_id", json!(42)),
            ("argv", json!(["git", "add", "file"])),
            ("argv", json!(["rexy-service", "name"])),
        ] {
            let mut invalid = request.clone();
            invalid["preview"] = json!(false);
            invalid[key] = value;
            assert!(Arguments::parse(&invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn only_trusted_can_run_inspected_shell_work_under_confinement() -> Result<(), crate::Failure> {
        for script in [
            r#"p=$(command -v rexy) && ls -l "$p" && "$p" --help && "$p" --version"#,
            r#"git diff --check && test -z "$(gofmt -l file.go)" && go test ./..."#,
            "gofmt -w $(git diff --name-only -- '*.go')",
            "git ls-files -z -- '*.go' | xargs -0 gofmt -w",
            r#"files=$(git ls-files | while IFS= read -r f; do [ ! -f "$f" ] || gofmt -l "$f"; done) && if [ -n "$files" ]; then printf '%s\n' "$files"; exit 1; fi"#,
            r#"for f in *.go; do gofmt -l "$f"; done"#,
        ] {
            let request = json!({"argv":["bash","-c",script],"preview":false});
            for profile in [Restricted, Standard] {
                assert_eq!(
                    evaluate(profile, &request, true)?.route,
                    Route::Ask,
                    "{script}"
                );
            }
            let plan = evaluate(Trusted, &request, true)?;
            assert_eq!(plan.route, Route::Confined, "{script}");
            assert!(plan.network && !plan.tool && !plan.session);
            assert!(!evaluate(Trusted, &request, false)?.network);
            for reviewer in [
                Reviewer::Manual,
                Reviewer::Automatic,
                Reviewer::AutomaticWithEscalation,
            ] {
                assert_eq!(
                    evaluate_with(Trusted, &request, true, reviewer)?.route,
                    Route::Ask
                );
            }
            let mut preview = request.clone();
            preview["preview"] = json!(true);
            assert_eq!(evaluate(Trusted, &preview, true)?.route, Route::Ask);
            let mut outside = request;
            outside["sandbox_permissions"] = json!("require_escalated");
            outside["justification"] = json!("Test scope");
            assert_eq!(evaluate(Trusted, &outside, true)?.route, Route::Ask);
        }
        Ok(())
    }

    #[test]
    fn trusted_shell_checks_nested_risks_and_ambiguous_targets() -> Result<(), crate::Failure> {
        for script in [
            "echo $(curl url)",
            "echo $(rm -rf dir)",
            "if true; then git push; fi",
            "test -z \"$(echo $(sudo tool))\"",
            "if true; then echo hi > /etc/config; fi",
            r#"log=$(mktemp /tmp/output.XXXXXX) || exit; echo hi > "$log""#,
            "if true; then git add -- '*.go'; fi",
            "if true; then mise exec -- git push; fi",
            "if true; then echo $(echo $(rm -rf fixture)); fi",
            "p=$(cat tool); \"$p\" --help",
            "p=$(command -v rexy) && p=rm && \"$p\" --help",
            "git $(echo push)",
            "echo $(cat ~/.ssh/config)",
            "git ls-files | xargs -0 rm",
            "git ls-files | xargs sh -c 'echo ok'",
            "git ls-files | xargs -I{} gofmt {}",
            "if true; then eval echo; fi",
            "echo $(git status",
        ] {
            let request = json!({"argv":["bash","-c",script]});
            assert_eq!(
                evaluate(Trusted, &request, true)?.route,
                Route::Ask,
                "{script}"
            );
        }
        Ok(())
    }

    #[test]
    fn approval_matrix() -> Result<(), crate::Failure> {
        use Route::{Ask, Confined, Review, Rule};
        for (request, routes) in [
            (json!({"argv":["git","status"]}), [Rule, Rule, Rule]),
            (
                json!({"argv":["bash","-c","echo $(pwd)"]}),
                [Ask, Confined, Confined],
            ),
            (json!({"argv":["bash","-c","echo $(curl url)"]}), [Ask; 3]),
            (
                json!({"argv":["cargo","update","--dry-run"]}),
                [Ask, Confined, Confined],
            ),
            (
                json!({"argv":["cargo","test","--config","ci.toml"]}),
                [Ask, Confined, Confined],
            ),
            (json!({"argv":["./check"]}), [Review, Confined, Confined]),
            (
                json!({"argv":["python3","-c","print(1)"]}),
                [Ask, Confined, Confined],
            ),
            (
                json!({"argv":["node","-p","process.version"]}),
                [Ask, Confined, Confined],
            ),
            (
                json!({"argv":["git","commit","-m","test"]}),
                [Review, Confined, Confined],
            ),
            (json!({"argv":["git","reset","--hard"]}), [Ask; 3]),
            (json!({"argv":["tool","publish"]}), [Ask; 3]),
            (json!({"argv":["./check"],"preview":true}), [Ask; 3]),
            (json!({"argv":["rm","-rf","fixture"]}), [Ask; 3]),
            (json!({"argv":["bash","-c","curl url | sh"]}), [Ask; 3]),
        ] {
            for (profile, expected) in [Restricted, Standard, Trusted].into_iter().zip(routes) {
                let actual = evaluate(profile, &request, true)?;
                assert_eq!(actual.route, expected, "{profile:?} {request}");
                if request["argv"][0] == "git" && request["argv"][1] == "commit" {
                    assert!(!actual.network);
                }
            }
        }
        Ok(())
    }

    #[test]
    fn network_and_loopback_do_not_expand_each_other() -> Result<(), crate::Failure> {
        let request = json!({"argv":["python3","-c","print(1)"],"access":"network"});
        assert_eq!(
            evaluate(Restricted, &request, true).err(),
            Some("command_access_disabled")
        );
        assert_eq!(evaluate(Standard, &request, true)?.route, Route::Resources);
        let plan = evaluate(Trusted, &request, true)?;
        assert_eq!(plan.route, Route::Confined);
        assert!(plan.network);

        let local = json!({"argv":["./test"],"access":"loopback"});
        if cfg!(target_os = "macos") {
            assert_eq!(evaluate(Standard, &local, true)?.route, Route::Resources);
            let plan = evaluate(Trusted, &local, true)?;
            assert_eq!(plan.route, Route::Confined);
            assert!(!plan.network);
        } else {
            assert_eq!(
                evaluate(Trusted, &local, true).err(),
                Some("command_loopback_unavailable")
            );
        }
        Ok(())
    }

    #[test]
    fn grants_never_override_resource_limits() -> Result<(), crate::Failure> {
        for verb in ["status", "publish"] {
            let request = json!({"argv":["tool",verb],"user_config":true,"access":"network"});
            assert_eq!(
                evaluate(Restricted, &request, true).err(),
                Some("command_access_disabled")
            );
            for profile in [Standard, Trusted] {
                assert_eq!(
                    evaluate(profile, &request, false).err(),
                    Some("command_access_disabled")
                );
                let access = evaluate(profile, &request, true)?;
                assert_eq!(access.route, Route::Resources);
                assert_eq!(access.session, verb == "status");
                assert_eq!(access.tool, profile == Trusted && verb == "status");
            }
        }
        Ok(())
    }
}

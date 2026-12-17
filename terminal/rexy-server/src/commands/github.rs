//! Two account operations translated to fixed GitHub API calls. The original
//! argv is for review only. Never pass it to a process with the user's login.
use super::{detail, CommandOutput};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(super) enum Operation<'a> {
    Status,
    Pull {
        repo: &'a str,
        fields: std::collections::BTreeMap<&'a str, &'a str>,
        draft: bool,
    },
}

fn component(value: &str) -> bool {
    !matches!(value, "" | "." | "..")
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

impl<'a> Operation<'a> {
    pub(super) fn parse(argv: &'a [String]) -> Option<Self> {
        let [program, group, verb, options @ ..] = argv else {
            return None;
        };
        if program != "gh" {
            return None;
        }
        match (group.as_str(), verb.as_str()) {
            ("auth", "status")
                if options.is_empty()
                    || matches!(options, [key, host] if key=="--hostname" && host=="github.com") =>
            {
                Some(Self::Status)
            }
            ("pr", "create") => {
                let mut fields = std::collections::BTreeMap::new();
                let mut draft = false;
                let mut words = options.iter();
                while let Some(key) = words.next() {
                    match key.as_str() {
                        "--draft" if !draft => draft = true,
                        "--repo" | "--base" | "--head" | "--body" | "--title" => {
                            let value = words.next()?.as_str();
                            if (value.starts_with('-') || value.contains('\n')) && key != "--body"
                                || fields.insert(&key[2..], value).is_some()
                            {
                                return None;
                            }
                        }
                        _ => return None,
                    }
                }
                let repo = fields.remove("repo")?;
                let (owner, name) = repo.split_once('/')?;
                if !component(owner)
                    || !component(name)
                    || !fields.contains_key("body")
                    || ["title", "head", "base"]
                        .iter()
                        .any(|key| fields.get(key).is_none_or(|value| value.trim().is_empty()))
                {
                    return None;
                }
                Some(Self::Pull {
                    repo,
                    fields,
                    draft,
                })
            }
            _ => None,
        }
    }

    pub(super) fn policy(&self) -> String {
        let action = match self {
            Self::Status => "GET /user".to_owned(),
            Self::Pull { repo, .. } => format!("POST /repos/{repo}/pulls"),
        };
        format!(
            "{}GitHub CLI login · api.github.com · {action} · once",
            crate::sandbox::HOST_PREFIX
        )
    }

    pub(super) fn binding(&self) -> String {
        format!("{:x}", Sha256::digest(self.policy()))
    }

    pub(super) fn reason(&self) -> &'static str {
        match self {
            Self::Status => "Use your saved GitHub CLI login to verify the active account. Returns only the login name.",
            Self::Pull { draft: true, .. } => "Use your saved GitHub CLI login to create one draft pull request. Review the repository, branches, title and body.",
            Self::Pull { .. } => "Use your saved GitHub CLI login to create one open pull request. Review the repository, branches, title and body.",
        }
    }

    fn api_arguments(&self) -> Vec<String> {
        let mut args = vec![
            "api".into(),
            "--hostname".into(),
            "github.com".into(),
            "--method".into(),
        ];
        match self {
            Self::Status => args.extend(["GET", "user", "--jq", ".login"].map(str::to_owned)),
            Self::Pull {
                repo,
                fields,
                draft,
            } => {
                args.extend([
                    "POST".into(),
                    format!("repos/{repo}/pulls"),
                    "--jq".into(),
                    ".html_url".into(),
                ]);
                for (key, value) in fields {
                    // Raw fields keep @paths, braces, newlines and JSON literals as text.
                    args.extend(["--raw-field".into(), format!("{key}={value}")]);
                }
                args.extend(["--field".into(), format!("draft={draft}")]);
            }
        }
        args
    }

    fn valid_result(&self, value: &str) -> bool {
        match self {
            Self::Status => component(value) && value.len() <= 100,
            Self::Pull { repo, .. } => value
                .to_ascii_lowercase()
                .strip_prefix(&format!(
                    "https://github.com/{}/pull/",
                    repo.to_ascii_lowercase()
                ))
                .is_some_and(|number| number.parse::<u64>().is_ok_and(|n| n > 0)),
        }
    }

    pub(super) fn execute(
        &self,
        workspace: &Path,
        stopping: &impl Fn() -> bool,
    ) -> (&'static str, CommandOutput) {
        let result = crate::sandbox::github_request(workspace, &self.api_arguments(), stopping);
        match result {
            Ok(Some(value)) if self.valid_result(&value) => {
                let mut output = detail("GitHub request succeeded.");
                output.exit_code = Some(0);
                output.stdout = value;
                ("succeeded",output)
            }
            Err(_) => ("failed", detail("GitHub CLI unavailable. Check the system installation and saved GitHub login.")),
            _ if matches!(self, Self::Status) => ("failed", detail("GitHub authentication could not be verified. Check gh auth status --hostname github.com and network access outside Rexy.")),
            _ => ("interrupted", detail("Remote outcome unknown. Check GitHub for an existing pull request before retrying.")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::Arguments;
    use serde_json::json;

    #[test]
    fn only_a_literal_pull_body_can_be_multiline() -> Result<(), &'static str> {
        let mut argv = [
            "gh",
            "pr",
            "create",
            "--repo",
            "owner/project",
            "--base",
            "main",
            "--head",
            "feature/topic",
            "--draft",
            "--title",
            "Keep context",
            "--body",
            "@file\n{owner}\nsecond line",
        ]
        .map(String::from);
        let parse = |words: &[String]| {
            Arguments::parse(&json!({"argv":words,"preview":false,"access":"network"}))
        };
        let request = parse(&argv)?;
        let operation = Operation::parse(&request.argv).ok_or("not a pull request")?;
        assert_eq!(
            operation.api_arguments(),
            [
                "api",
                "--hostname",
                "github.com",
                "--method",
                "POST",
                "repos/owner/project/pulls",
                "--jq",
                ".html_url",
                "--raw-field",
                "base=main",
                "--raw-field",
                "body=@file\n{owner}\nsecond line",
                "--raw-field",
                "head=feature/topic",
                "--raw-field",
                "title=Keep context",
                "--field",
                "draft=true"
            ]
        );
        assert!(operation.valid_result("https://github.com/owner/project/pull/42"));
        assert!(!operation.valid_result("https://github.com/other/project/pull/42"));
        assert!(!operation.valid_result("https://github.com/owner/project/pull/42?token=hidden"));
        for invalid in ["first\rline", "a\u{202e}b", "a\u{001b}b"] {
            argv[13] = invalid.into();
            assert!(parse(&argv).is_err());
        }
        argv[13] = "ok".into();
        argv[11] = "title\nmore".into();
        assert!(parse(&argv).is_err());
        assert!(parse(&["sh".into(), "-c".into(), "date\nid".into()]).is_err());
        Ok(())
    }

    #[test]
    fn account_access_cannot_be_forwarded_to_arbitrary_commands() {
        for command in [
            "gh auth token", "gh auth status --show-token", "gh auth status --hostname example.com",
            "env gh auth status", "./gh auth status", "gh api user", "gh pr create --fill",
            "gh pr create --repo org/.. --base main --head change --title t --body b",
            "gh pr create --repo org/project --repo org/other --base main --head change --title t --body b",
            "gh pr create --repo org/project --base main --head change --title t --body-file private",
        ] {
            let words = command.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
            assert!(Operation::parse(&words).is_none(), "{command}");
        }
        for extra in [
            json!({"background":true}),
            json!({"verification":true}),
            json!({"access":"loopback"}),
            json!({"directory":"sub"}),
        ] {
            let mut input = extra;
            input["argv"] = json!(["gh", "auth", "status"]);
            input["preview"] = json!(false);
            assert!(Arguments::parse(&input).is_err());
        }
    }
}

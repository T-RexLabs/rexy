//! Direct, offline development commands. An explicit rule or fixed risk wins first.
use rexy_protocol::PermissionProfile;

pub(super) fn routine(profile: PermissionProfile, argv: &[String]) -> bool {
    if profile == PermissionProfile::Restricted {
        return false;
    }
    let [program, operation, rest @ ..] = argv else {
        return false;
    };
    if rest.iter().any(|arg| {
        arg.starts_with('/')
            || arg.split('/').any(|part| part == "..")
            || [
                "--config",
                "--exec",
                "--wrapper",
                "--script-shell",
                "--fix",
                "-exec",
                "-toolexec",
                "-overlay",
            ]
            .iter()
            .any(|flag| arg.split('=').next() == Some(flag))
    }) {
        return false;
    }
    let trusted = profile == PermissionProfile::Trusted;
    match (program.as_str(), operation.as_str()) {
        ("cargo", "check" | "test" | "build" | "clippy" | "doc" | "tree" | "metadata")
        | ("go", "test" | "build" | "vet" | "list")
        | ("dotnet", "build" | "test")
        | ("npm" | "pnpm" | "yarn", "test" | "build" | "lint") => true,
        ("git", "remote") => matches!(rest, [flag] if flag == "-v"),
        ("npm" | "pnpm" | "yarn", "run") => rest.first().is_some_and(|task| {
            matches!(task.as_str(), "build" | "test" | "lint" | "typecheck")
                || (trusted && matches!(task.as_str(), "format" | "dev" | "start"))
        }),
        ("cargo", "fmt") => {
            let options = rest.iter().map(String::as_str).collect::<Vec<_>>();
            matches!(
                options.as_slice(),
                ["--check"] | ["--" | "--all", "--check"] | ["--all", "--", "--check"]
            ) || matches!(options.as_slice(), ["-p" | "--package", name] if !name.starts_with('-'))
                || trusted && matches!(options.as_slice(), [] | ["--all"])
        }
        (
            "gh" | "cargo" | "rustc" | "rustfmt" | "node" | "npm" | "pnpm" | "python3" | "git",
            "--version",
        ) => rest.is_empty(),
        ("make" | "just", "test" | "check" | "build" | "lint" | "fmt") => {
            trusted && rest.is_empty()
        }
        ("rustfmt", _) => {
            trusted
                && argv[1..].iter().all(|arg| {
                    std::path::Path::new(arg)
                        .extension()
                        .is_some_and(|ext| ext == "rs")
                        && crate::workspace::valid_path(arg)
                })
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PermissionProfile::{Restricted, Standard, Trusted};

    #[test]
    fn only_direct_local_operations_are_routine() {
        let eligible = |profile, command: &str| {
            routine(
                profile,
                &command
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
            )
        };
        for command in [
            "cargo fmt -p rexy-tui",
            "pnpm test",
            "go test ./...",
            "dotnet build",
            "cargo check --offline",
            "git remote -v",
        ] {
            assert!(eligible(Standard, command), "{command}");
            assert!(!eligible(Restricted, command));
        }
        for command in ["cargo fmt --all", "make check", "pnpm run dev"] {
            assert!(eligible(Trusted, command));
            assert!(!eligible(Standard, command));
        }
        for command in [
            "git remote add origin x",
            "git push",
            "npm publish",
            "bash -c cargo",
            "cargo test --config=x",
            "./cargo test",
            "go test -exec=foo",
            "make clean",
            "env npm test",
        ] {
            assert!(!eligible(Trusted, command), "{command}");
        }
    }
}

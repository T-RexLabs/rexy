# Build and release evidence

The GitHub Actions workflow uses the pinned Rust toolchain and runs the same quality checks as `make check`. It builds the default CLI and retains the command log and executable. The dependency check audits Cargo.lock against the current RustSec database.

The Ubuntu job compiles the bundled checker with Clang 18. The Ubuntu and macOS jobs run `make tui-training` to exercise installation, training, and uninstall with a scripted provider. Retain the TUI logs when qualifying a packaged build. Include the [bundled component notices](../THIRD_PARTY_NOTICES.md) with distributed artifacts.

## Pull requests

Send every change to `main` through a pull request. Use a Conventional Commit subject for the PR title, such as `fix(tui): keep the composer ready during startup`. Squash merge with the PR title as the commit subject. A breaking change uses `!` in the title or a `BREAKING CHANGE:` footer in the final commit body. [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/)

The `main` ruleset requires a pull request and the `PR title`, `acceptance`, and `macos-install` checks, and allows only squash merges. It requires no approving review, so a sole maintainer can merge their own change once the checks pass. Require the branch to be current before merging. Review changes to these checks as part of the pull request. [GitHub rulesets](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/about-rulesets)

## Version selection

Run the release dry run on the reviewed release revision. Use the previous stable tag and its version as the baseline. For the first release, use the reviewed baseline commit and the version that commit declares.

```sh
python3 scripts/release-policy.py dry-run --base v0.1.0 --version 0.1.0 --head HEAD
```

The script checks first-parent commits after the baseline. A breaking change gives a major release, a feature gives a minor release, and a fix gives a patch release. Other commit types need no release unless they declare a breaking change. The highest applicable change determines the result. [Semantic Versioning](https://semver.org/)

Before tagging, confirm that the release revision is reviewed and that its declared versions, packaged artifacts, and SHA-256 checksums match the release. Publish the artifacts and checksums from that exact revision. Record the CI run that built them. The dry run exits without changing Git history or creating a release.

## Build checks

```sh
make check
cargo build --locked -p harness-cli
target/debug/harness-cli --help
./scripts/check-dependencies.sh
```

Record the exact source revision, binary digest, toolchain, and command results. For a configured integration, also record the approved contracts, provider and prompt revisions, tool versions, and evaluator inputs. The release evidence should distinguish local tests, hosted CI results, and live provider observations.

Stage an upgrade separately from the running host. A deployment owner reviews the migration and the matched baseline and candidate evaluation before selecting the new release. Keep the previous executable and the exact pinned contract and tool artifacts required by existing work. Test migrations and rollback readers on database copies before changing a live database. [Evaluation](evaluation.md) · [Acceptance criteria](acceptance.md)

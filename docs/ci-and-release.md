# Build and release evidence

[Rexy Desktop for macOS](../desktop/macos/release.md) has a separate distribution process. Its pull request workflow tests a local archive without Apple credentials. The terminal release workflow below does not publish the desktop app.

The GitHub Actions workflow uses the pinned Rust toolchain and runs the same quality checks as `make check`. It builds the default CLI and retains the command log and executable. The dependency check audits Cargo.lock against the current RustSec database.

The Ubuntu job compiles the bundled checker with Clang 18. The Ubuntu and macOS jobs run `make tui-training` to exercise installation, training, and uninstall with a scripted provider. Retain the TUI logs when qualifying a packaged build. Include the [bundled component notices](../THIRD_PARTY_NOTICES.md) with distributed artifacts.

## Pull requests

Send every change to `main` through a pull request. Use a Conventional Commit subject for the PR title, such as `fix(tui): keep the composer ready during startup`. Squash merge with the PR title as the commit subject. A breaking change uses `!` in the title or a `BREAKING CHANGE:` footer in the final commit body. [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/)

The `main` ruleset requires a pull request and the `PR title`, `acceptance`, and `macos-install` checks, and allows only squash merges. It requires no approving review, so a sole maintainer can merge their own change once the checks pass. Require the branch to be current before merging. Review changes to these checks as part of the pull request. [GitHub rulesets](https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/about-rulesets)

## SDK releases

The [SDK workflow](../.github/workflows/sdk-release.yml) uses `sdk-vX.Y.Z` tags. The terminal workflow uses `vX.Y.Z` tags. Both read first-parent history. Each counts changes under its own product directories, including their previous locations. A change to both products counts for both. The shared checker, workspace task contract, root manifest and Rust toolchain affect both. A lockfile update alone does not determine the affected product. Include a dependency change in its owning manifest when it affects a release.

Use `python3 scripts/release-policy.py dry-run --product sdk --base "$base" --version "$version" --head HEAD` with the last SDK tag and its numeric version. For the first release, use a reviewed baseline SHA and its harness-runtime version. Keep harness-core, harness-store, harness-runtime and rexy-bend at the same SDK version. Update Cargo.lock and run `python3 scripts/release-policy.py sdk-version --draft` before requesting a draft. Add `--initial-base "$base"` for the first draft.

Run **SDK release** with draft off to verify a revision. The external host must still compile, reopen saved outcomes and reject a false completion. Review the [compatibility rules](integration.md#sdk-compatibility) before selecting a version. After Harness quality passes on the exact main revision, enable draft to prepare a Git release for review. Review the scoped notes and commit before publishing. Consumers pin the full revision. The workflow does not publish to a Cargo registry.

## Terminal version selection

Run the [release policy](../scripts/release-policy.py) in a checkout with the full first-parent history and release tags. Check out the candidate revision first. The dry run calculates the next version without changing the manifests, creating a tag or publishing a release.

### First release

Use a reviewed baseline commit that contains the TUI manifest. This example uses the commit that introduced the TUI and its declared version. It demonstrates the calculation only. For the first draft, use the baseline selected during review.

```sh
base=026f35fb1040b59c1210c036d53f76355525d52d
git show "${base}:crates/rexy-tui/Cargo.toml"
python3 scripts/release-policy.py dry-run --base "$base" --version 0.1.0 --head HEAD
```

### Later releases

Use the highest stable tag reachable from the candidate. Confirm that it is on the first-parent history. With no stable tag, use the first-release procedure.

```sh
git tag --merged HEAD --list 'v*' --sort=-version:refname
```

Set `tag` to the reviewed stable tag, including the leading `v`. Then run the calculation.

```sh
python3 scripts/release-policy.py dry-run --base "${tag:?Set tag first}" --version "${tag#v}" --head HEAD
```

### Interpret the result

The script checks first-parent commits after the baseline. A breaking change gives a major release, a feature gives a minor release, and a fix gives a patch release. Other commit types need no release unless they declare a breaking change. The highest applicable change determines the result. [Semantic Versioning](https://semver.org/)

Before tagging, confirm that the release revision is reviewed and that its declared versions, packaged artifacts, and SHA-256 checksums match the release. Publish the artifacts and checksums from that exact revision. Record the CI run that built them. If the calculation returns `no release`, stop before creating a draft.

## TUI releases

Run `make package-tui` with the [source build prerequisites](../README.md#build-from-source), Python 3.12 or later and tmux. This stages the compact install in a temporary directory, checks the archive contents, extracts it and runs the scripted training flow outside the checkout. The archive and its `.sha256` file go to `build/tui-release/`. Local changes add `-dirty` to the revision in `BUILD.txt`. Run `python3 -B scripts/test-tui-release.py` to test the release checks with temporary Git history and sample archives.

1. In GitHub Actions, run [**TUI release**](../.github/workflows/tui-release.yml) with **draft** off for a preview. Each native runner builds and tests one [supported archive](rexy.md#install-a-release). The `rexy-tui-<attempt>` artifact contains all four archives and `SHA256SUMS`. If a job fails, rerun all jobs to keep the packages from one attempt.
2. Before a draft, use the [version policy](#terminal-version-selection). Update the versions of `rexy-tui` and `rexy-server` together with their entries in `Cargo.lock` through the usual review process. Check the reviewed revision with `python3 scripts/release-policy.py tui-version --draft`. For the first release, append `--initial-base` and the full reviewed baseline commit SHA. Later runs use the highest stable `vX.Y.Z` tag reachable from the revision.
3. Wait for successful **Harness quality** and **Native TUI acceptance** push runs on that exact `main` commit. Run **TUI release** on `main` with **draft** on. For the first draft only, enter the same SHA in **initial_base**. A version mismatch, existing tag or failed check stops the draft. A push to `main` runs the checks only. It does not create a release.
4. Review the unpublished GitHub release. Compare the target commit with `BUILD.txt` in each archive, run `sha256sum --check SHA256SUMS` with all four downloads and retain the linked workflow run and training logs. Confirm the [installation instructions](rexy.md#install-a-release) and platform limitations. The workflow does not sign or notarize macOS downloads. Publish manually after review.

Each package contains the client, server, checker, Lua runner and third-party notices. The optional macOS images and compiler toolchains stay separate. Only the draft job has write access. It checks the combined digests again and attaches the tested files without rebuilding them.

## Build checks

```sh
make check
cargo build --locked -p harness-cli
target/debug/harness-cli --help
./scripts/check-dependencies.sh
```

Record the exact source revision, binary digest, toolchain, and command results. For a configured integration, also record the approved contracts, provider and prompt revisions, tool versions, and evaluator inputs. The release evidence should distinguish local tests, hosted CI results, and live provider observations.

Stage an upgrade separately from the running host. A deployment owner reviews the migration and the matched baseline and candidate evaluation before selecting the new release. Keep the previous executable and the exact pinned contract and tool artifacts required by existing work. Test migrations and rollback readers on database copies before changing a live database. [Evaluation](evaluation.md) · [Acceptance criteria](acceptance.md)

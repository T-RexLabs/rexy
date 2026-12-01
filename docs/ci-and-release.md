# Build and release evidence

The GitHub Actions workflow uses the pinned Rust toolchain and runs the same quality checks as `make check`. It builds the default CLI and retains the command log and executable. The dependency check audits Cargo.lock against the current RustSec database.

The Ubuntu job compiles the bundled checker with Clang 18. The Ubuntu and macOS jobs run `make tui-training` to exercise installation, training, and uninstall with a scripted provider. Retain the TUI logs when qualifying a packaged build. Include the [bundled component notices](../THIRD_PARTY_NOTICES.md) with distributed artifacts.

```sh
make check
cargo build --locked -p harness-cli
target/debug/harness-cli --help
./scripts/check-dependencies.sh
```

Record the exact source revision, binary digest, toolchain, and command results. For a configured integration, also record the approved contracts, provider and prompt revisions, tool versions, and evaluator inputs. The release evidence should distinguish local tests, hosted CI results, and live provider observations.

Stage an upgrade separately from the running host. A deployment owner reviews the migration and the matched baseline and candidate evaluation before selecting the new release. Keep the previous executable and the exact pinned contract and tool artifacts required by existing work. Test migrations and rollback readers on database copies before changing a live database. [Evaluation](evaluation.md) · [Acceptance criteria](acceptance.md)

# Development plan and quality gates

## Code rules

The Rust toolchain is pinned in rust-toolchain.toml. All crates inherit workspace lints. The workspace forbids unsafe code, treats missing public documentation as a warning, enables Clippy's all and pedantic groups, and denies unwrap, expect, and explicit panic. CI raises every warning to an error.

Run these commands from the workspace root on each change:

```sh
cargo fmt --all -- --check
cargo clippy --locked -p harness-cli --all-targets --no-default-features -- -D warnings
cargo test --locked -p harness-cli --no-default-features
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
cargo test --locked --workspace --all-targets --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
```

Run `cargo test --workspace` while editing for quick feedback. Run the complete gate before promotion. Tests should cover observable properties and failure modes such as duplicate wake-ups, replay, invalid transitions, and stale evidence.

`make build`, `make tui`, `make tui-smoke`, and `make doctor` share one Cargo build. Cargo compiles missing or changed build units before the launch targets run their binaries. Set `CARGO_TARGET_DIR` to use a different build directory. `make check` also builds the test and documentation outputs.

If you use mise to activate your development tools, run `mise exec -- make check build doctor` from the workspace root. Rustup selects the Rust version in `rust-toolchain.toml`.

On macOS or Linux with a ready native sandbox, Python 3, and tmux, run `mise exec -- make tui-recovery`. The test uses an offline session in a temporary workspace. It restarts the server while a queue edit is open and checks the composer cursor, the queued follow-up, and the saved command output.

CI also runs `bash scripts/check-bend.sh` with Bend 2.0.40. The script checks the assertion, goal-completion, and workspace file proofs. It then builds the checkers and compares the goal-completion model with the Rust and SQLite results. Run it locally with `BEND_BIN` set to the path of the pinned Bend executable. Use `bash scripts/setup-bend.sh PATH` to install the checksum-verified version into a new directory on macOS or Linux.

- [Cargo workspace lint inheritance](https://doc.rust-lang.org/cargo/reference/workspaces.html#the-lints-table)
- [Clippy checks and warnings](https://doc.rust-lang.org/clippy/usage.html)
- [Toolchain selection](https://rust-lang.github.io/rustup/overrides.html)

Use [acceptance.md](acceptance.md) for release checks and [agent-brief.md](agent-brief.md) for contributor guidance.

## Milestones

| Milestone | Deliverable | Demonstration |
|---|---|---|
| 0. Typed domain | Goal identifiers, contract revisions, legal status transitions | An agent cannot complete a queued goal by calling the state reducer directly |
| 1. Durable session | Event store, inbox, activation table, transactional claim | Stop a worker and resume from the last complete model or tool event |
| 2. Tool actions | Typed gateway, identity, action ID, audit record | Duplicate activation does not repeat a non-idempotent action |
| 3. Verifier | Evidence schema, approved contract revision, Bend runner | Correct evidence passes; altered or missing evidence fails or needs review |
| 4. Evaluation | Resettable workload and trial results | Repeated trials compare two harness versions on the same conditions |
| 5. Additional paths | Host-registered workloads | Both use the same session, scheduler, gateway, and verification interfaces |
| 6. Extensions | Versioned plugin interface and restricted runtime | A candidate extension is evaluated before it handles live requests |

Use one persistence technology first. A single local database with transactions can establish the semantics before distributing workers. Add separate processes only when the scheduler and event store can replay and recover a single process correctly.

## Intent artifact integration

Follow the [source-code review procedure](intent-integration.md) for handwritten code. Use the pinned quality gate and include the manual review findings in the milestone report.

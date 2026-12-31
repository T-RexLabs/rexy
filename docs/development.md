# Development plan and quality gates

## Code rules

The Rust toolchain is pinned in rust-toolchain.toml. All crates inherit workspace lints. The workspace forbids unsafe code, treats missing public documentation as a warning, enables Clippy's all and pedantic groups, and denies unwrap, expect, and explicit panic. CI raises every warning to an error.

On Linux, use Clang 14 or later for the bundled Bend checker. Set `CC=clang` for local checks. The Ubuntu workflow sets `CC=clang-18`.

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

Development and test builds keep debug assertions and omit debugger symbols. This prevents unpacked debug objects from accumulating in `target/debug/deps` on macOS. For a debugger session, use `CARGO_PROFILE_DEV_DEBUG=2 cargo build --locked -p rexy-server`. On macOS, also set `CARGO_PROFILE_DEV_SPLIT_DEBUGINFO=packed` to collect symbols in a dSYM bundle. These settings do not change the release profile.

### Local build storage

Development and test builds disable incremental compilation by default. Cargo still reuses unchanged crates. To speed up repeated edits to a large crate, run `CARGO_INCREMENTAL=1 make build`. This stores additional compiler data in `target/debug/incremental`.

`make install` uses the size-optimized `compact` profile. The first install builds its own dependencies under `target/compact`. `make build` and `make tui` continue to use `target/debug`.

On macOS or Linux with Python 3, run `make storage` to inspect the checkout's `target` and `build` directories. Run `make clean-cache` between builds to remove the marked directories in both profiles. The command keeps top-level binaries, sandbox images, cross-builds, release evidence and application state. The next build recompiles dependencies. Both commands require the default local target directory. Run `python3 -B scripts/test-build-storage.py` to check cleanup in a temporary checkout.

The macOS server tests keep development guest disks in the test fixture. A development guest run must leave the parent cache unchanged, even when the caller sets `REXY_MACOS_DEV_CACHE_DIR`.

### Session storage

After `make build`, use Python 3.9 or later on macOS or Linux. Both scripts use temporary directories. If you have a custom target directory, pass `--server PATH` to the benchmark.

```sh
python3 -B scripts/test-session-storage.py
python3 -B scripts/benchmark-session-storage.py --sessions 50 --events 1000
python3 -B scripts/benchmark-session-storage.py --sessions 500 --events 1000
python3 -B scripts/benchmark-session-storage.py --sessions 501 --events 1000 --inbox-every 10 --internal-events 50000
```

The benchmark starts an offline server, checks that the archive refuses its lock and saves a real file read. Each additional session has the requested number of synthetic events with the same payload. The script [archives and restores](rexy.md#archive-a-workspace) the stopped workspace, checks the catalog and event page, then reads the saved tool result again. It reports one archive and restore time and the median of seven local calls for each lookup. Archive bytes exclude the manifest.

To check the cost of unrelated history, compare `--sessions 2` and `--sessions 501` with `--events 1000` on the same host and build. Both runs search the same 1,000 messages in `synthetic-1` and read one result by its saved reference. The command search has an empty command ledger. The unrestricted search covers all sessions. The fixture measures row growth and does not model unique tool payloads or concurrent writes.

To measure a search for a rare event kind, run the benchmark with `--sessions 2 --events 500000`. The workspace has no verification events. Both `verification_search_ms` and `session_verification_search_ms` measure the time to confirm an empty result without a partial coverage warning.

The last command in the example adds a delivered inbox row for every tenth synthetic message. It also appends 50,000 internal events to the original session. Check `resume_ms` for the time to recover its prompt and reply outside the opening page. The separate `open_recent_ms` measurement opens a synthetic session. To compare release builds, run `cargo build --locked --release -p rexy-server` for each revision and supply its executable with `--server`.

### Integration checks

For [Code Mode](rexy.md#code-mode), run `cargo test --locked -p rexy-server --test providers programs::` with OS confinement available. Set `REXY_TEST_LUA_CONFINEMENT=1` to require it. The loopback fixtures check dependent reads, output selection, saved result retrieval, hook refusal, resource limits and isolation of MCP calls.

For an authorized live check, build Rexy and run one command per provider. Each invocation sends one investigation of synthetic files in a temporary workspace. The test uses account quota or API credits. It explicitly requests a program, checks the nested action order, and checks that a discarded source comment stays out of the follow-up input. To compare a previous binary, pass `--baseline --server PATH` with a server that does not offer programs.

```sh
python3 -B scripts/check-tool-programs.py --provider chatgpt --model MODEL
python3 -B scripts/check-tool-programs.py --provider openai --model MODEL --env-file PATH
```

For a live Responses session, use `python3 scripts/cache-report.py PATH/TO/workspace.sqlite3 SESSION` to compare measured cache usage with exact wire-prefix continuity. It reads only saved usage and bounded diagnostic metadata and does not print prompt contents. On newer Responses records, `first_event_ms` measures time from transport dispatch to the first parsed event and `stream_events` counts parsed events. A first event need not contain reply text. For timed-out attempts, inspect the phase and elapsed time on the saved suspension. Responses stream failures also report event counts and separate counts of text, summary and tool argument fragments. The counts help distinguish output from keepalive traffic without saving partial content. The [OpenAI prompt-caching documentation](https://developers.openai.com/api/docs/guides/prompt-caching) describes `prompt_cache_key` as a routing hint for earlier models and optional accounting separation for GPT-5.6 and later. Rexy uses a stable opaque key in both cases. Codex's private backend uses additional session headers; the official Responses API does not document those headers as cache controls, so Rexy does not send them or switch endpoints to emulate Codex. Completed native responses record a SHA-256 digest of the composed instruction text. Interactive sessions identify the connection by adapter, endpoint, account or credential source, and configured instructions. Bundled prompt edits leave that identity intact. Earlier versions included the entire prompt manifest in the connection ID. The native adapters recompute those historical IDs from frozen templates and the configured connection. A match lets the terminal keep the saved request and Auto decision. The model receives the current templates and the response records the actual prompt digest. Retain the original binary for exact historical replay. SDK providers keep their prompt-pinned selection unless the host explicitly binds a session connection. Older response records can omit the digest. A matching key and prefix do not establish a provider cache hit; use reported cached input tokens for live evidence.

Run `cargo test --locked -p harness-runtime --lib complete_wire_prefix_survives_batches_changed_state_and_restart` to check the Responses continuation through the normal worker, durable SQLite history and a loopback HTTP provider. The fixture compares every input item against the entire preceding request plus the original provider output, including opaque reasoning and native call identifiers. It changes the host state, sends a multi-call batch and restarts the worker. The first version of the check rejected reconstructed call IDs because the continuous-history query omitted native tool responses. The fixture checks wire ordering, not provider cache hits, real-account compatibility or model quality.

On macOS or Linux with Python 3, Git and tmux, run `mise exec -- make tui-native-prefix`. The fixture starts Rexy in an empty, newly initialized Git repository, creates a small project through real workspace edits, makes sequential tool turns and multi-call batches, and reopens the session. A loopback provider compares the actual request's stable messages, tool definitions and cache key on every transition. The check uses no live account; it establishes append-only native request ordering, not a provider's measured cache hit rate. To retain the workspace, wire payloads and terminal captures, run `python3 scripts/check-tui-native-prefix.py target/debug/rexy target/debug/rexy-server --root PATH` with a new directory.

With host confinement available, run `REXY_TEST_HOST_CONFINEMENT=1 mise exec -- make tui-daily` to include the pending command profile switch, workspace tool confirmation, reuse and revocation. This test uses a temporary CLI and a fixture login.

On macOS or Linux with a ready native sandbox, Python 3, and tmux, run `mise exec -- make tui-recovery`. The test uses an offline session in a temporary workspace. It restarts the server while a queue edit is open and checks the composer cursor, the queued follow-up, and the saved command output.

On macOS or Linux with Python 3 and tmux, run `mise exec -- make tui-daily`. It uses temporary state and an offline provider for prompt recall and reviewed nested file creation and reversal, line breaks, and deferred follow-ups versus steering. A separate configured client checks explicit project trust across a switch, a restart, and revocation without requesting a model response.

Run [native acceptance](terminal/daily-driver-review.md) from an independent terminal with `mise exec -- make tui-native-acceptance`. Inside a confined command, tmux can fail to create a window and the Lua runner can fail to start its own sandbox. Keep these failures in the report. The native run checks the installed client with tmux, including the path from an ordinary request to the recorded diff, and requires the platform Lua sandbox. It uses a temporary installation and isolated session data.

To measure request trajectories before and after a change, build `rexy-server` and run `python3 scripts/trajectory-baseline.py`. It uses Python 3 only, temporary state and a loopback provider that costs nothing. `--live --env-file PATH --model ID` runs one pass against an OpenAI-compatible gateway instead; add `--repeat N` for more passes. The metrics and both modes are described in [evaluation](evaluation.md#request-trajectory-baseline).

On macOS or Linux with Python 3 and tmux, run `mise exec -- make tui-stream-scroll`. A loopback HTTP provider sends a long reply in three parts. The test uses mouse-wheel input and page keys while the reply is streaming, checks that new output and completion do not move the viewport, and uses Ctrl+End to follow the final reply.

Run `mise exec -- make tui-native-acceptance` on Linux or on a Mac with both guests built. On Linux, install Bubblewrap with `--disable-userns` support, the system C compiler, and `prlimit`. On macOS, build the standard and development guests with `make macos-sandbox macos-dev-sandbox`. Both hosts require Python 3 and tmux.

On macOS, the `stdio` automatic command test uses the standard guest by default. Set `REXY_MACOS_DEV_SANDBOX_DIR` to run it with a specific development guest. Native acceptance does this with the installed guest and checks its identity on all three commands. The test fails if the server falls back to the standard guest. Rebuild the development guest with `make macos-dev-sandbox` to use the Zstd image. The rebuild changes the guest identity and starts a new build cache.

On macOS with both guests built and Go 1.27.3 installed through mise, run `PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-work-development.py` after `make build`. This replays a Go development task through the TUI and a local scripted provider with the strict qualification gate. It checks automatic task-profile selection and repeated instruction delivery, a retained reviewed requirement mapping, specific public predicate and coverage rejection feedback, separate structural and qualification budgets, exact draft continuity across retry, renamed-family reconciliation and removal on admission, a user-confirmed scope in the independent review, rejection and retry of a weak help-output check, creation of tests after an empty-suite result, disposable tool state, private guest TCP tests, a build, held-out task verification, and operator rules. It also runs the TCP test independently on the host. The fixture requires the Go-enabled development image and uses the same pinned image for preflight and independent verification.

Run `PYTHONDONTWRITEBYTECODE=1 python3 scripts/check-tui-async-qualification.py` after `make build` with the same native guest. The reviewer refuses to respond until implementation is saved. A syntax-invalid private Python probe must be rejected before its failing baseline build can mask it; the corrected proposal must qualify against the original snapshot even though the implementation exists. The fixture checks the durable baseline identity, public brief, private input boundary, time to first edit, and one independently reported Bend pass. Run the same fixture with `--host-owned` for default Work with `/verify-task on` entered first (default Work without it runs no qualification): the first model response writes the implementation, the reviewer receives no worker proposal, and the invalid private check is repaired without a work-model proposal. Both variants report request-to-first-edit and baseline-to-admission time; these are controlled local-provider measurements, not live-model latency.

This target installs the candidate into a temporary directory, qualifies the native backend and compiler, runs TUI recovery with both server launch modes, and checks a repository patch after server restart. It also checks the Bend task against two inputs and runs the Rust guest regression on macOS. An unavailable backend, missing compiler, or skipped test fails this check. Keep its output with the candidate revision. GitHub hosts the Linux run. Run macOS acceptance on a Mac with Apple Virtualization because the hosted macOS runners do not support nested virtualization. [GitHub runner limitations](https://docs.github.com/en/actions/reference/runners/github-hosted-runners#limitations-for-arm64-macos-runners)

With tmux, Neovim, and Python 3 on macOS or Linux, run `python3 -B scripts/check-tui-editor.py target/debug/rexy target/debug/rexy-server` after `make build`. The offline fixture checks an embedded editor with the tmux environment removed, a native tmux split, and a narrow terminal. It checks focus, resize, file and directory links, a modified Neovim buffer across file switches, editor selection and cancellation, and draft preservation. With Vim installed, it also checks that a second link waits for the current edit to finish.

On macOS or Linux with Python 3 and tmux, run `mise exec -- make tui-training`. The target installs Rexy into a temporary directory, runs the installed client, server, and checker with a scripted provider, then verifies uninstall. It exercises a false completion, a passing candidate on both cases, portable export and import, and profile use in a fresh session. The client runs with an empty executable search path.

The macOS development image contains Cargo's package archives and index. The builder deletes the extracted sources and repeats the fetch with `--frozen` to verify the offline cache. Each guest unpacks the sources it needs into a separate 256 MiB temporary filesystem. This keeps them out of the persistent build cache and leaves the command's 128 MiB scratch space available.

If Cargo cannot find a package offline in the macOS verification guest, compare the guest build with the current `Cargo.lock`. Run `make macos-dev-sandbox` to build a fresh guest, then run the self-development check below against it. Rebuilding the guest in the checkout leaves the installed guest unchanged.

The builder strips unneeded symbols from the compiler executables, Rust compiler libraries and mise. It keeps Rust target metadata, the Go standard library sources and the race runtime. It omits Go's own compiler regression suite. Rebuild the development guest after changing the provisioning scripts. The new image has a different identity.

To test Rexy against its own checkout on Apple Silicon, build both macOS guests. Run the following check from the repository root. It issues the Cargo command through an offline Rexy session and checks that the provider integration test actually passed in the verification guest.

```sh
REXY_MACOS_DEV_SANDBOX_DIR="$PWD/target/debug/rexy-macos-dev-sandbox" mise exec -- cargo test --locked -p rexy-server --test stdio development_guest_runs_rexys_own_verification_test -- --ignored --exact
```

On a macOS host with both guests built, run `REXY_TEST_TASK_SANDBOX="$PWD/target/debug/rexy-macos-sandbox" mise exec -- cargo test --locked -p rexy-server --test providers default_ -- --include-ignored`. This checks rejection of a hardcoded Rust result, repair without access to the private probe, and reopening the saved verdict. It also checks recovery from a server restart during an automatic guidance draft, one paired trial with held-out cases, and review and rollback.

CI also runs `bash scripts/check-bend.sh` with Bend 2.0.40 and Lean 4.34.0. The script checks the approved proofs, verifies that the bundled task checker matches the pinned compiler output, and compares the reference models with the Rust and SQLite results. To run it locally, make Lean 4.34.0 available to Bend and set `BEND_BIN` to the path of the pinned Bend executable. Bend uses `lean` and `leanc` from the matching Elan toolchain or from `PATH` to build its proof kernel. Use `bash scripts/setup-bend.sh PATH` to install the checksum-verified Bend release into a new directory on macOS or Linux.

When changing `contracts/workspace-task/check.bend`, regenerate its checked-in C output with `bend contracts/workspace-task/check.bend -o contracts/workspace-task/generated.c`. The proof script checks that the generated bytes match. Cargo compiles those bytes into the bundled task checker executable on macOS and Linux.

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

### Desktop Code Mode benchmark

This optional check makes paid live calls. Use an authorized account and an approved spend scope. Build the macOS app first. Run each command with the model used for the comparison.

```sh
python3 scripts/benchmark-desktop-code-mode.py --provider chatgpt --model "$MODEL"
python3 scripts/benchmark-desktop-code-mode.py --provider openai --env-file "$ENV_FILE" --model "$MODEL"
```

The script uses the bundled server in desktop Plan mode. It creates temporary synthetic projects and restarts the server between clarification turns. It writes one JSON record per turn. Compare model requests, top-level calls, local reads (including version checks), token usage and final tool history bytes. The exposure flag tracks a known discarded string in saved model inputs. It does not detect every possible disclosure. The disabled baseline should expose that string. The linked-file run must reduce calls, input tokens and result bytes. A correct answer with unnecessary program calls still fails. Use `--cases clarify changed` for focused trials. Exercise the native transcript separately using the [walkthrough](../desktop/macos/walkthrough-checks.md).

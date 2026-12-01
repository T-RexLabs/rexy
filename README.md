# Rust agent harness

A Rust framework for running agents with durable sessions, authorized tools, and verifiable outcomes. Embed the library crates in an application to supply model policy, tools, and verification for your workload. Use the CLI to run and inspect a local worker.

## Start locally

Install Rustup, then run:

```sh
make
make build
make doctor
```

On Linux, install Clang 14 or later and run `export CC=clang` before building. The checker uses the C compiler to build the bundled Bend runtime. [Bundled component notices](THIRD_PARTY_NOTICES.md)

The default `make` target prints help. The CLI creates its SQLite database on first use. Use `--db PATH` to select a different database. For a provider-backed session, configure the key in the worker process environment and follow the [CLI guide](docs/cli.md). Git ignores local `.env` files.

Run `make tui` to open Rexy. The first launch offers provider setup and an offline session. Run `make tui-smoke` on macOS or Linux to open a temporary offline workspace with a sample file. See the [Rexy terminal guide](docs/rexy.md) for configuration and keyboard controls.

Run `make install` to put Rexy, its server, and its task checker in `~/.local/bin`, then run `rexy` from your terminal. Use `make uninstall` to remove them. [Installation options](docs/rexy.md#install-and-uninstall)

## Run Rexy Platform

Use the [platform guide](crates/rexy-platform/README.md) to start the local chat and search page, try connected events, and inspect results and proof.

## Integrate with an application

| Surface | Responsibility |
|---|---|
| [`harness-store`](crates/harness-store) | Persistent sessions, request admission, scheduling, action history, and contract verification |
| [`harness-runtime`](crates/harness-runtime) | Worker, model adapters, capability gateway, and host-registered collectors |
| [`harness-cli`](crates/harness-cli) | Local session commands, background worker, status, event history, and readiness |

Use the [integration guide](docs/integration.md) for host setup and the [architecture](docs/architecture.md) for responsibility boundaries. The distribution exposes Rust APIs and a local CLI. Applications that need an HTTP service supply their own authenticated transport around the host.

Run `make check` for repository checks. The [acceptance criteria](docs/acceptance.md) describe the shared behavior these checks protect.

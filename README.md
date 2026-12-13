# Rexy

Rexy is a Rust agent harness for work you want to resume, inspect, and verify. Use it from the terminal, try it in a local browser, or embed the harness in your own Rust application.

[Try Rexy locally](#try-rexy-locally) · [Architecture](docs/architecture.md) · [Embed the harness](#embed-the-harness)

## Reference implementations

### Rexy TUI

Work in your own repository from the terminal. Ask Rexy to investigate a bug, inspect the files it reads, and continue the conversation in a saved session. [Terminal quickstart](#terminal) · [TUI architecture](docs/tui-architecture.md)

![Rexy TUI answering a pagination question after reading the Rust implementation and suggesting a regression test](docs/screenshots/rexy-terminal.png)

### Rexy Platform

Ask Rexy to find documents, preview a meeting, or investigate service signals in a browser workspace. [Platform quickstart](#browser) · [Platform architecture](docs/platform-architecture.md)

![Rexy Platform showing a meeting preview with a selected attendee and time in a simulated workspace](docs/screenshots/rexy-platform.jpg)

## Try Rexy locally

### Terminal

To use the TUI without a checkout or Rust toolchain, choose a macOS or Linux archive from [GitHub Releases](https://github.com/T-RexLabs/rexy/releases). [Verify and install the download](docs/rexy.md#install-and-uninstall). Until the first release is published, use the source build below.

Start `rexy` in your project. Choose a model provider on first launch, then describe what you want to do. For example, “Why is the last page missing for 21 results?” Press `Ctrl+S` to reopen a session or `Ctrl+Q` to exit. [Provider setup](docs/rexy.md#first-launch) · [Offline smoke test](docs/rexy.md#try-rexy-locally)

### Build from source

Install Git, Rustup, and Make. On macOS, install the Xcode Command Line Tools. On Linux, install Clang 14 or later and run `export CC=clang` before building. Rustup selects the Rust version in the repository.

```sh
git clone https://github.com/T-RexLabs/rexy.git
cd rexy
```

Run `make install` in the Rexy checkout, then start Rexy from the project you want to work in.

```sh
make install
export PATH="$HOME/.local/bin:$PATH"
cd /path/to/your/project
rexy
```

The default install includes the terminal client, server, task checker and Lua runner. On macOS, install the [optional sandbox guests](docs/rexy.md#native-sandbox) to run isolated commands.

### Browser

Run this command in the [source checkout](#build-from-source).

```sh
make platform-demo
```

Open the URL printed in your terminal and try **Find a document** or **Book a meeting**. The preview uses simulated workplace data and local models, needs no account or API key, and discards its state on a normal stop. [Platform guide](crates/rexy-platform/README.md#start-locally)

## What Rexy does

- **Resume work from saved history.** Rexy records messages, tool calls, and results in SQLite so you can reopen a session after a restart.
- **Control changes to your workspace.** Inspect proposed file edits and approve commands. Commands require the native sandbox for your operating system. [Workspace tools and sandbox setup](docs/rexy.md#native-sandbox)
- **Check the result.** For work with a defined outcome, Rexy can use Bend to check what changed against approved rules. You can inspect the conditions, observations, and verdict. [Task verification](docs/rexy.md#verify-work-automatically)
- **Train a portable profile.** Describe a task with an observable file outcome. Rexy compares guidance on fresh cases and lets you export a passing profile for another machine to test. [TUI training](docs/rexy.md#train-a-portable-profile)

## Embed the harness

Use `harness-runtime` to run a worker and `harness-store` to save sessions, goals, and results. Your application supplies the model, tools, and completion rules. Use `harness-cli` to run and inspect a local worker from scripts. [Integration guide](docs/integration.md) · [CLI reference](docs/cli.md) · [Architecture](docs/architecture.md)

## Help and contributions

Rexy is maintained by T-Rex Labs. For a bug report, include the command or steps you tried, the expected result, and what happened. [GitHub Issues](https://github.com/T-RexLabs/rexy/issues)

Run `make check` before submitting a change. If you use mise, run `mise exec -- make check`. [Contributor instructions](AGENTS.md) · [Development checks](docs/development.md) · [Third-party notices](THIRD_PARTY_NOTICES.md)

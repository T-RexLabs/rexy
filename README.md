# Rexy

Rexy is a Rust agent harness for work you want to resume, inspect, and verify. Use it from the terminal or embed the SDK in your own Rust application.

[Try Rexy locally](#try-rexy-locally) · [Architecture](docs/architecture.md) · [Embed the harness](#embed-the-harness)

## Rexy Terminal

Work in your own repository from the terminal. Ask Rexy to investigate a bug, inspect the files it reads, and continue the conversation in a saved session. [Terminal quickstart](#terminal) · [TUI architecture](docs/terminal/architecture.md)

![Rexy shows the file it read, suggests a pagination test and identifies the model selected by Auto](docs/screenshots/rexy-terminal.png)

To use the theme shown here, run `/theme` and select [Flight Deck](docs/rexy.md#terminal-themes). This example uses a sample Rust project and a scripted local provider. Press `Alt+T` to see which files Rexy read.

[Choose a model](docs/rexy.md#choose-a-model) · [Search project notes](docs/rexy.md#named-markdown-knowledge-directories) · [Review a command](docs/rexy.md#command-approvals)

## Try Rexy locally

### Terminal

Check [GitHub Releases](https://github.com/T-RexLabs/rexy/releases) for a macOS or Linux archive. If one is available, [verify and install the download](docs/rexy.md#install-a-release) without Git or Rust. Until the first release, [build from source](#build-from-source).

To try the installed client without an account, run `rexy --offline` in your project and type `hello`. Expect `Received: hello`. Press `Ctrl+Q` to quit.

Start `rexy` in your project. Choose a model provider on first launch, then describe what you want to do. For example, “Why is the last page missing for 21 results?” Press `Ctrl+S` to reopen a session or `Ctrl+Q` to exit. [Provider setup](docs/rexy.md#first-launch) · [Offline examples](docs/rexy.md#try-rexy-locally)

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

The default install includes the terminal client, server, task checker and Lua runner. On macOS, ordinary host commands use Seatbelt. The [optional guests](docs/rexy.md#native-sandbox) run checks in an isolated Linux environment.

## What Rexy does

- **Resume work from saved history.** Rexy records messages, tool calls, and results in SQLite so you can reopen a session after a restart.
- **[Filter data with Code Mode](docs/rexy.md#code-mode).** Ask Rexy to scan a log or follow references across files. A read-only Lua program can select the relevant lines locally so the model only needs the matches.
- **[Delegate independent work](docs/rexy.md#experimental-sub-agents).** Rexy can start sub-agents automatically using your model quota. Use `/delegation` to change this for a session. In Work mode, the parent applies eligible patches automatically. Set `delegation.review_patches = true` in your user configuration to review each patch first.
- **Control changes to your workspace.** Use Read-only or Plan to inspect files without changing them. In Work mode, host commands can change your project. Standard runs eligible commands offline. Use [`/permissions`](docs/rexy.md#host-commands-and-permissions) for Restricted review or Trusted network access. Review commands below the conversation. Select **Details** for CLI grants or use `F2` for command history. [Where commands run](docs/rexy.md#where-commands-run)
- **Check the result.** For work with a defined outcome, Rexy can use Bend to check what changed against approved rules. You can inspect the conditions, observations, and verdict. [Task verification](docs/rexy.md#verify-work-automatically)
- **Train a portable profile.** Describe a task with an observable file outcome. Rexy compares guidance on fresh cases and lets you export a passing profile for another machine to test. [TUI training](docs/rexy.md#train-a-portable-profile)

## Embed the harness

The [Rust SDK](docs/integration.md) and [Terminal](docs/terminal/architecture.md) share a Cargo workspace and have [separate releases](docs/ci-and-release.md). [Rexy Platform](https://github.com/T-RexLabs/rexy-platform) is a separate application with restricted repository access.

Use `harness-runtime` to run a worker and `harness-store` to save sessions, goals, and results. Your application supplies the model, tools, and completion rules. Use `harness-cli` to run and inspect a local worker from scripts. [Integration guide](docs/integration.md) · [CLI reference](docs/sdk/cli.md) · [Architecture](docs/architecture.md)

## Help and contributions

Rexy is maintained by T-Rex Labs. For a bug report, include the command or steps you tried, the expected result, and what happened. [GitHub Issues](https://github.com/T-RexLabs/rexy/issues)

Run `make check` before submitting a change. If you use mise, run `mise exec -- make check`. [Contributor instructions](AGENTS.md) · [Development checks](docs/development.md) · [Release guide](docs/ci-and-release.md#tui-releases) · [Third-party notices](THIRD_PARTY_NOTICES.md)

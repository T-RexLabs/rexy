# Rexy terminal client

[Install](#install-and-uninstall) · [Troubleshoot startup](#troubleshoot-startup) · [Try offline](#try-rexy-locally) · [Choose a model](#choose-a-model) · [Keyboard shortcuts](#keyboard-shortcuts) · [Code Mode](#code-mode) · [Workspace modes](#workspace-modes) · [Where commands run](#where-commands-run) · [TUI architecture](terminal/architecture.md)

The screenshots show a sample project and a scripted local provider. The available models depend on your connection.

## First launch

Run `rexy` from the directory you want to work in. To run from the Rexy checkout before installing, use `make tui`. When Rexy needs a model, it opens a setup screen.

- **Try offline** opens the current workspace with a local test provider. Type `hello` to try a reply without an account or API key. Offline sessions have separate storage.
- **OpenAI or Anthropic** uses an exported API key or a `.env` file you choose from the current workspace. Rexy checks the key by listing the provider's models, then lets you pick one or type any other model ID. A rejected key keeps you on the credential step with the provider's reason. The saved settings contain the model and the credential source. The key stays in the environment or the selected file. For a gateway, set the base URL next to the key, in the same environment or `.env` file. With `OPENAI_BASE_URL` (for example `https://gateway.example/v1`) Rexy sends Chat Completions requests to `<base>/chat/completions` and lists models from `<base>/models`. With `ANTHROPIC_BASE_URL` (for example `https://gateway.example`) it uses `<base>/v1/messages` and `<base>/v1/models`. A base URL is only read from the source that supplies the key. When a gateway has no model list, enter the model ID.
- **ChatGPT** uses your saved sign-in or opens the browser when needed. Return to Rexy to pick a model available to your account. If the list fails to load, you can retry it, sign in again, or enter a model ID. Press Esc to cancel setup.

Rexy saves the provider choice in `provider.json` next to the user `init.lua`. A conversation defined in Lua takes precedence. If an existing configuration needs repair, follow the message on the setup screen and press Ctrl+R after saving the correction.

When an idle session accepts a prompt, the status changes to **Starting…**. It changes to **Working** when the worker starts. **Prompt queued** means that the prompt is waiting behind other work or the session is paused.

## Troubleshoot startup

Run `rexy doctor` if the terminal client cannot open a workspace, cannot find its server, or is looking in the wrong place for configuration. It works without an interactive terminal or provider account.

```sh
rexy doctor
rexy --workspace /path/to/project --ui-config /path/to/ui.lua doctor
rexy --offline doctor --json
```

Doctor reports the workspace, state directory, server binary, terminal UI configuration, and server user configuration. Put startup flags before `doctor`. `--config` selects an explicit server file; otherwise doctor shows the default `init.lua` based on the client's environment, which can differ from a running server's environment. A missing default `ui.lua` or `init.lua` is normal, as is a state directory that has not been created. A symbolic link to a missing target is a path problem. `--offline` skips default `ui.lua` unless `--ui-config` is set and skips default `init.lua` unless `--workspace-config` is set; an explicit `--config` still works. A bare `--server` program name is not looked up; pass an absolute path to inspect the file. With `--attach`, doctor reports the target without connecting to it or trying to inspect that server's local paths.

This is a path and file-type check, not a readiness test. It does not start helpers, load Lua, inspect credentials, change trust, write state, or contact the network. A file marked present is not necessarily readable, valid, or runnable. Effective server settings, provider access, sandbox execution, and verification are not checked.

Doctor exits with status `1` for path problems and `0` when it finds none, even if some checks were skipped. `--json` writes the full report to stdout on either outcome; each check has an `id`, `source`, `status`, `path` (or `null`), and explanatory `detail`.

Once connected, press F1 to see what the server actually loaded: the default `init.lua` or the explicit `--config` file, the saved provider choice if used, and `.rexy/config.lua` if loaded. Project settings can be enabled even when there is no project Lua file; project guidance and skill discovery can still apply. Older servers may report only whether project settings were enabled.

**Startup model source** identifies the setting that won at startup: offline mode, `--model`, project Lua, user Lua, saved provider setup, or `REXY_OPENAI_MODEL`. It does not change when you select a different model for the session. F1 does not show origins for other individual settings or disclose private server paths or credentials.

## Daily workflows

| To… | Start here |
| --- | --- |
| Investigate without changing files | Press Shift+Tab until the session shows **Read-only**. Ask Rexy to locate the relevant code and cite file paths. |
| Approve a plan and start work | Select **Plan**, ask for a plan, then review it. Switch to **Work** yourself and tell Rexy which scope to implement. Switching modes does not approve commands or start the work. See [workspace modes](#workspace-modes). |
| Track work across requests | Ask “Where are we?” or click the progress row. Say “Continue” to [resume the current goal](#track-a-work-goal). |
| Review and validate a change | Open **Review diff** for a staged edit or **Details** for a command. Use F2 for command results. Read the diff and the command's execution policy separately. Run the agreed [project checks](#project-checks); if independent verification is enabled, inspect **Task details** for its separate verdict. |
| Undo an applied edit | In Work, run `/revert-edit ID`, then review the new reverse diff in F3. If the file changed since the original edit, Rexy will not overwrite the newer contents. See [reviewed edits](#reviewed-edits). |
| Pick up where you left off | Use Ctrl+S to reopen a session in the current workspace or Ctrl+P → **Open another workspace** to switch first. If the server disconnected, use Ctrl+R to reconnect. See [keyboard shortcuts](#keyboard-shortcuts) and [keep the server running](#keep-the-server-running). |
| Diagnose a missing dependency or tool | If Rexy cannot start, run [doctor](#troubleshoot-startup). If connected, use F1 to see sandbox status and F2 for the actual command result. A host binary is not necessarily installed in the [native sandbox](#native-sandbox). |

## Choose a customization

| If you want to change… | Use… |
| --- | --- |
| Your keys, theme, or a terminal command | [`ui.lua`](#customize-the-terminal-client). Start with a key remap or a [Lua command](#lua-commands-and-callbacks). This does not grant server tools new permissions. |
| Guidance or a repeatable workflow for a project | Trusted project instructions or a [skill](#skills-plugins-and-mcp). Use a [named check](#project-checks) when the workflow is a fixed command with a reliable exit status. |
| How a tool call is evaluated | [Permission rules](#permission-rules) for command access and [hooks](#tool-call-hooks) for checks that can refuse a call. |
| An additional tool with its own interface | A [plugin or MCP server](#skills-plugins-and-mcp). Review the configuration and access before enabling it. |

## Discover commands

Run `/help` to open the same searchable command list as Ctrl+P. The list shows shortcuts where available.

Press Ctrl+P to search for actions by name or intent, such as `approve`, `undo`, or `switch project`. Type `/` to see common conversation actions. During work the list also includes `/steer` and `/queue-next`. Type a prefix to find more commands, including Lua commands. After typing `/permissions `, `/verify-task `, or `/knowledge ` (including the space), press Tab to complete an argument. Choosing a suggestion only edits the composer; press Enter to run the completed command.

For local workspaces, type `/switch ` and press Tab to see recent directories. Type the beginning of the absolute path before pressing Tab to narrow the list. Selecting a path fills the composer without switching; press Enter again to connect. Rexy remembers local workspace paths in its state directory after connecting successfully. This history does not grant trust, and it does not include attached endpoints. You can still enter an absolute path directly, including paths with spaces, without quotes.

## Install and uninstall

### Install a release

Open [GitHub Releases](https://github.com/T-RexLabs/rexy/releases). If there is no package for your system, [build from source](#build-from-source). Otherwise, download `SHA256SUMS` and **one** archive from the same release into an empty directory. Use `uname -sm` to identify your machine.

| System | Archive suffix |
| --- | --- |
| macOS on Apple Silicon | `macos-arm64.tar.gz` |
| macOS on Intel | `macos-x64.tar.gz` |
| Linux on ARM64 | `linux-arm64.tar.gz` |
| Linux on x86-64 | `linux-x64.tar.gz` |

Linux packages use glibc and are built on Ubuntu 24.04. The macOS builds have no Developer ID signature or notarization. If macOS blocks launch, use the source build below.

In the download directory, run the following in Bash or Zsh. This checks the selected archive before extracting it into a new version directory.

```sh
(
  set -eu
  set -- rexy-*.tar.gz
  test "$#" -eq 1 && test -f "$1" || exit 1
  archive=$1
  if command -v sha256sum >/dev/null; then
    digest=$(sha256sum "$archive")
  else
    digest=$(shasum -a 256 "$archive")
  fi
  grep -Fx "$digest" SHA256SUMS || { echo "Checksum mismatch" >&2; exit 1; }
  root="$HOME/.local/opt"
  mkdir -p "$root"
  mkdir "$root/${archive%.tar.gz}"
  tar -xzf "$archive" -C "$root"
  printf 'export PATH="%s/bin:$PATH"\n' "$root/${archive%.tar.gz}"
)
```

Run the printed `export` command in your terminal. To keep the setting, add that line to your shell startup file. Run `rexy --version`, then run `rexy --offline` in your project to try it without an account. Press Ctrl+Q to quit. Run `rexy` for [provider setup](#first-launch).

Keep the four executables together. The server, task checker and Lua runner ship with the client. For isolated commands, Linux needs Bubblewrap and `prlimit`. The [macOS sandbox guests](#native-sandbox) require a separate build.

To upgrade, install the new version alongside the old one and change your `PATH`. To uninstall, close Rexy, remove its `PATH` entry and delete that version's directory. Saved sessions stay in your user data directory.

### Build from source

Follow the [source setup instructions](../README.md#build-from-source) to install the build tools and clone Rexy. Run these commands from the repository root.

```sh
make install
export PATH="$HOME/.local/bin:$PATH"
rexy --version
```

The default install directory is `~/.local/bin`. Include it in your `PATH` to run `rexy` by name. The client locates `rexy-server` beside its own executable.

Set `PREFIX` to change the installation prefix, or set `BINDIR` to choose the executable directory directly. Use the same values for install and uninstall. For a staged installation, set `DESTDIR` to the staging root.

`make install` builds four compact executables for the client, server, task checker and Lua runner. On macOS, the default install leaves any existing guest bundles in place. To install or update a guest, follow the [native sandbox setup](#native-sandbox). To uninstall a source build, run `make uninstall` from the checkout. It removes the executables and the installed macOS guest bundles. It preserves saved sessions.

On Windows, set the sandbox directory variable to the absolute path of the built runner. See the [file verification setup](#verify-workspace-files) for explicit file checks.

## Try Rexy locally

With Rexy installed on macOS or Linux, run this example in Bash or Zsh. It creates a temporary project and a separate state directory. The private server stops when you quit.

```sh
(
  set -eu
  demo=$(mktemp -d)
  trap 'rm -rf -- "$demo"' EXIT
  mkdir "$demo/project"
  printf 'before\n' > "$demo/project/sample.txt"
  rexy --standalone --offline --workspace "$demo/project" --state-dir "$demo/state"
)
```

From a source checkout, `make tui-smoke` also creates a disposable example. Try the prompts below in the TUI. Press Ctrl+Q to quit and remove the temporary files.

| Try this | Expected result |
|---|---|
| `hello` | The reply streams in and finishes as `Received: hello`. |
| `:read sample.txt` | Rexy shows the original text `before`. |
| `:edit {"path":"sample.txt","content":"after"}` | Press Enter on **Review diff**. Press A to apply it. When you see **Applied**, press F3 to return. Enter `:read sample.txt` again to see `after`. |
| `:run ["/usr/bin/printf","%s","two words"]` | With a command backend available, check the arguments and policy. Select **Allow once** with → and press Enter. Use F2 to check the output for `two words`. |

Press F1 to check sandbox status. See the [native sandbox setup](#native-sandbox) if command execution is unavailable.

## Start a session

Run the installed client in the directory you want to open. Use `rexy` for a configured provider or start an offline session.

```sh
rexy --offline
```

Offline mode uses a deterministic provider and separate session storage. To use OpenAI, export `OPENAI_API_KEY` and pass your model with `--model MODEL`. To work from the checkout, `make tui` builds the client and server and starts the client. Rexy reads its credentials from the server environment.

### Track a work goal

Describe the outcome in your own words. For example, ask “Let's plan how to make Rexy ready for daily development.” When Rexy records the proposal, the goal appears below the session title. The task count appears above the prompt. Ask for changes while you discuss the plan. To start, select Work mode and tell Rexy to go ahead. A proposal grants no permission to edit files or run commands.

| You can say | Expected behavior |
| --- | --- |
| “Where are we?” | Summarize progress without resuming work. |
| “What about startup performance?” | Investigate while keeping the main goal. |
| “Fix startup first.” | Add or prioritize that task. |
| “Leave the guide for later.” | Defer the guide and continue independent work. |
| “Bring the guide back.” | Restore it to the active task list. |
| “Drop the export task.” | Keep its history and remove it from the active count. |
| “Continue.” | Resume the current unfinished goal. |
| “Go back to draft recovery.” | Select the goal named Draft recovery. |

On terminals with room for a second header row, Rexy shows the goal and, when space permits, the next pending task. The open count covers the current goal across requests. For example, `F8 Tasks · 4 open · 3 blocked` means that three of the four unfinished tasks are blocked. Deferred and removed tasks are outside the open count. The counts appear beside the current activity above the prompt. In narrow windows they move just above that activity.

Press **F8** or click the goal or counts to see the full list and saved observations. Tasks in progress appear first, followed by other open tasks, completed tasks, then deferred and removed tasks. Press **Esc** to return to your draft.

Rexy recognizes short continuations and exact goal names directly. The model interprets other wording, including changes to the task list. If a name is ambiguous, specify which goal you mean. You can also use `/roadmap` for the latest goal, `/roadmap 42` to inspect goal 42, or `Continue roadmap #42` to resume it. Inspection does not call the model.

Rexy keeps the task list when the conversation is summarized or the session reopens. A later plan can add tasks. The model updates individual tasks by ID. Omitted tasks keep their previous state. **In progress** identifies work that has started. **Done** means the model reported completion with a saved observation. **Pending** means work remains. **Needs review** identifies an older check without a completion decision or a task with invalid references. Click the counts to inspect the reason. Commands can support completion only after a successful exit with code zero. **Blocked** and **Needs decision** include a reason. Independent task verification and `/goals` file checks have separate results.

In Work mode the model chooses the next authorized action. A roadmap records outcomes, priorities and supporting observations. The model can attach a question, a decision and findings to a task by ID. Rexy checks the revision of each cited file before it reuses a finding. If a new step could apply to several tasks, Rexy clears the previous step and leaves the new one unassigned. A status question does not resume a task.

When the model tries to finish, Rexy checks the active roadmap against saved results. If work remains, Rexy returns the open tasks and any evidence errors to the model. A specific blocker can require your input. Use `/roadmap` to see the remaining work.

For new `done` and `blocked` updates through `update_plan`, the model must assess `remaining_work`. Rexy keeps the task in progress if the assessment is missing or identifies an action that can still proceed. An explicit empty string means the cited results cover the outcome or the blocker prevents all remaining actions on the task. For example, a missing test device can block a hardware check while implementation continues. Rexy tracks explicit implementation outcomes even when the plan has only one step.

When an outcome specifies a fresh or clean checkout or clone, Rexy checks for two kinds of command evidence. A direct local `git clone . DEST` at the project root must succeed. The command can also specify `--no-hardlinks` or `--no-local`. Each requested build or test must then run in `DEST` at the same commit. Use a new directory within the workspace. Rexy checks the saved command times, directory and commit. A successful command in the original project cannot satisfy this check.

This advisory check recognizes the English phrases above and a limited set of direct commands, including `make test`, `cargo build`, `go test ./...` and `mise run test`. For a combined build and test outcome, cite separate build and test results. Shell wrappers and custom target names can leave the task open. Rexy cannot establish that an arbitrary test script exercised every requirement. The approved verification contracts still govern independent verification.

Repeated results prompt the model to change its approach. In continuous plain Work, Rexy pauses after 24 follow-up responses with no new tool observations for the same request in a run. It compares calls and results across up to 48 responses. A new command ID alone does not count. A new result in a batch breaks the cycle. This check also applies without a roadmap. It leaves the conversation intact. Context limits and provider retries control history reduction separately. Press Ctrl+R to retry.

### Model settings

Rexy reads `rexy/init.lua` from `$XDG_CONFIG_HOME` on Unix, `~/.config` when that variable is unset, or `%APPDATA%` on Windows. Pass `--config PATH` to the TUI or server to select another file. The file returns a Lua table.

```lua
return {
  conversation = {
    provider = "anthropic",
    model = "your-anthropic-model",
  },
  instructions = "Use this workspace's coding conventions.",
  personal_instructions = "Lead with the result. Use direct technical language.",
}
```

Use `anthropic` with `ANTHROPIC_API_KEY`, or `openai` with `OPENAI_API_KEY`. The official OpenAI API uses Responses over HTTP by default. A custom OpenAI base URL defaults to Responses for GPT-5 and newer, including gateway IDs such as `openai/gpt-6.2-sol`. Older and unrecognized models default to Chat Completions on custom base URLs. Set `openai_protocol` in Lua or `OPENAI_API_PROTOCOL` alongside the key and base URL to choose `responses` or `chat_completions` explicitly. A full `endpoint` URL selects its own protocol and requires a `credential_env` field naming the environment variable for that service. HTTP endpoints are supported on loopback and literal private-network IP addresses. Use HTTPS on untrusted networks because HTTP sends credentials without TLS. `--model` overrides the selected model name.

All providers use native tool calling. Rexy sends the tools as function definitions and the saved conversation as native messages, with per-turn state last so the earlier request stays identical between turns for provider caching. OpenAI Chat and ChatGPT (Responses) requests carry a `prompt_cache_key` derived from a hash of the session ID. Anthropic requests mark the last tool, the system block and the last stable conversation block with `cache_control` breakpoints. Set `reasoning_effort` in the conversation or connection table (for example `reasoning_effort = "high"`) to pass that setting to a reasoning model: it becomes `reasoning_effort` for OpenAI Chat and `reasoning.effort` for ChatGPT. It is unset by default, which keeps the model's own default. Anthropic connections reject the setting, because extended thinking needs earlier thinking blocks replayed with each tool call and Rexy does not store reasoning content. Rexy does not log reasoning content.

Pass `--workspace-config` to discover repository skills and load `.rexy/config.lua` if it exists. A project can replace `conversation` or `instructions` from the user configuration. Rexy records the adapter, model, endpoint, and instruction identity with each request. Keep the previous settings available if a saved request must resume. The settings interpreter has no filesystem, network, or environment access.

Set `personal_instructions` in the user configuration for preferences that apply across workspaces. Project configuration cannot replace this field. Rexy adds it to conversation model instructions after project or approved workspace guidance. It does not add it to the independent task-rule reviewer or training-case grader.

Rexy uses [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) for commit messages. A short subject is enough when it explains the reason for the change. The optional body omits headings, change summaries, file lists and validation results.

Rexy follows the naming conventions and structure of existing pull requests in the repository. If there is no established pattern, it uses the Conventional Commits subject as the title and the body as the description. The description explains what was difficult and what the change makes possible. It includes technical details only when they clarify that intent. It omits headings, file lists and validation results.

For both commits and pull requests, Rexy should state only reasons supported by the request or available evidence. If only the intended outcome is known, Rexy should describe that outcome alone.

For research questions, Rexy should inspect relevant sources and implementation, follow incomplete results, and distinguish observed facts from inferences and unknowns. The depth of inspection depends on the request, not the length of the reply. Rexy should not provide unrequested effort or time estimates. Research does not require a separate mode or a task verification contract. External research still requires configured and allowed tools, such as an MCP search and fetch service.

Interactive sessions continue across model calls and tool calls. Individual operations have timeouts, and the worker keeps a renewable lease while it works. You can pause a turn with Ctrl+C and continue it with Ctrl+R. The interactive worker ignores `worker.tool_calls` and `worker.tokens`. These settings override the limits for sub-agent runs. Framework callers can still use a bounded worker for evaluations and other jobs.

By default, an interactive ChatGPT or OpenAI Responses call can continue past five minutes while the model sends output. Each nonempty fragment of reply text, reasoning summary or tool arguments renews the five-minute window. Heartbeats and metadata do not renew it. Each call stops after at most 20 minutes. Other conversation adapters and summaries keep the 300-second deadline. Set `worker = { model_timeout_ms = 180000 }` in Lua to set a fixed three-minute deadline even if output continues.

The HTTP client also limits DNS lookup and connection setup to 15 seconds each, the wait for response headers to 45 seconds and each read or write to 60 seconds. A shorter overall deadline takes precedence. The optional Responses WebSocket uses a 15-second connection budget, 45 seconds for the first event and 60 seconds between events.

After the first timeout, Rexy retries automatically after one second. A reduced retry keeps the latest working notes and at least the four most recent distinct tool results when available. It also protects up to four older program results that took the most reads to produce. It can retrieve older results by sequence. After three more completed model calls, Rexy can retry another timeout automatically. Each user request allows up to three automatic retries. If a timeout occurs before enough progress or after the last automatic retry, press Ctrl+R to resume the unanswered call. A new request gets a fresh allowance.

Rexy handles rate limits (HTTP 429), server errors (5xx), dropped connections, and broken streams separately. It waits 1, 2, 4 and then 8 seconds, with a little jitter and a 30-second cap. It also honors the provider's `Retry-After` header within that cap. A pause or stop request ends the wait. If these attempts fail, Rexy schedules retries after 30, 60 and 120 seconds without a new message. The status line shows the cause and the next attempt. After the last attempt the session stops. Send a message or press Ctrl+R to retry. Sign-in problems (401, 403), rejected requests, and an unavailable model stop at once. When available, Rexy shows the HTTP status and the provider's error message, cropped and without credentials, for example `HTTP 400: Unsupported parameter: max_completion_tokens`.

If an interactive model returns an invalid response, Rexy retries the unanswered request within the same four-retry limit. It records each retry and does not repeat completed tool calls. If the responses remain invalid, the session stops without scheduling another wake.

Rexy estimates input size (about 3.25 bytes per token) and reserves room for the reply. API adapters report the context window and maximum reply size that the vendor publishes for the selected model, and ignore a gateway or cloud prefix such as `openai/` or `bedrock/`. For ChatGPT, Rexy reads the current context window from the signed-in account’s model list, not the larger API window or the account’s maximum expansion. It caches the list for the connection profile until the server restarts. If the account cannot report a window, the unknown-model policy applies. F1 Workspace details and copied session information show the effective context window for the selected or most recently routed model. Set `worker.context_tokens` to cap one request; a smaller window reported by the adapter takes precedence. For a model Rexy does not know, set `worker.model_context_tokens` and `worker.model_output_tokens` to its window and reply limit. Without them, Rexy assumes a 32,768-token window and a 16,384-token reply. A reply never uses more than 32,000 tokens or a quarter of the window, so a long reply cannot crowd out the conversation. Each earlier message or tool result is sent in full up to 32 KiB. A larger record keeps its start and end around a marker that states how many bytes were omitted and that `session.tool_result` can retrieve the full result.

Rexy reserves space for the reply and limits the saved request to 1 MiB. An append-only request can use up to 1 MiB more for encrypted reasoning from the same provider and model. The complete request cannot exceed 2 MiB. The token estimate still includes the full history. Rexy uses the highest percentage of these limits to decide when to shrink the conversation.

Rexy starts clearing old tool results above 60%, or above 80% when the request includes encrypted reasoning for replay. It aims to reduce the request to 40%. After the first pass, Rexy can defer further clearing if only the token estimate crosses the ordinary trigger. It resumes when it can recover 20 percentage points or the load reaches 85%. A cleared result keeps the tool name and original result number. Rexy keeps the most recent results in full (up to eight within a quarter of the window), the current turn's results and the user messages. Use `session.tool_result` to retrieve a saved result without running the tool again. Each call returns up to 16 KiB, as do Agent Skill reads.

During work on an active roadmap, Rexy protects the original request and up to two preceding exchanges from summary loss. It can recover the visible replies directly from session history after a restart. The extra records share a budget of half the context window in bytes, up to 64 KiB, and must fit the individual record limit. The newest eligible records take priority. Earlier plans provide context only. Later instructions and scope changes still apply.

If clearing leaves less than five percentage points of space below the trigger for the saved request, Rexy checks for summary space immediately. For encrypted replay this also applies to the token estimate. Otherwise, Rexy checks above 85%. A summary must reduce the request to at most 70% of each limit. Rexy keeps the work notes, the paths that earlier tool calls touched and the most recent records. The recent records can use up to 20,000 tokens or a quarter of the usable window, whichever is smaller. A tool call and its result stay together.

Rexy asks for fewer than 1,500 tokens about unresolved work, decisions, evidence and next steps. The latest user request takes precedence over an earlier plan. The output budget is at most one sixteenth of the usable window and 2,048 tokens. For providers without a hard output cap, Rexy can accept up to 8,192 tokens within the same window and reduction limits. Rexy checks reported output tokens when available and otherwise estimates them from the text. If there is too little space, the summary fails or the answer is too large, Rexy uses excerpts with source references and continues.

When Rexy clears a command result, it retains the process state and exit code when available. It also keeps recognized Rust test counts, Cargo build notices and Go reports of packages with no tests. A partial output page cannot establish test totals. A successful exit alone does not show that tests ran. Use the original result number to inspect the saved output.

For new Responses conversation requests on GPT-5.6 and later model families, Rexy places reusable instructions in the first developer message and keeps per-request state last. API-key Responses requests also mark the developer prefix and recent completed history boundaries explicitly, leaving the dynamic tail outside the cache writes. The signed-in ChatGPT plan rejected explicit cache controls in tests on GPT-6.2-Astra and GPT-6.3-Astra. Rexy omits those controls on the plan path. For desktop plan requests with native history, static workspace capabilities precede the conversation. Changing state such as file checks still follows the latest question. See the [desktop cache measurements](../desktop/macos/performance.md#chatgpt-zero-cache-reports). The chosen layout is saved with the request; an older saved request without that field keeps its original wire layout on replay. Session usage reports recorded cache reads and writes separately; an omitted write count is not a measured zero. The context inspector also shows the last response's cache usage and provider attempt duration when reported. Provider cache hits are observations, not guarantees.


If a previous version stopped with `projection_size_limit`, reopen the session with the updated client and press Ctrl+R. Rexy checks the saved conversation again. If required instructions and other protected data alone exceed the limit, the session stays stopped. Start a new session with a smaller request in that case.

Rexy saves compacted context, including the model-written summary, so it can continue from it after a restart without calling the model again. The checkpoint records how the context was shrunk (`clearing`, `excerpt` or `summary`), the summary response with its usage (including a discarded response), and the reason when a summary fell back to excerpts. The session usage report includes saved summary responses, but not requests that produced no saved response. When the provider reports a context overflow, Rexy reduces the context and retries the model request once. When a reply stops at its output limit, Rexy discards it and retries once with a larger limit, up to the model maximum and half of the context window (twice the first limit for an unknown model), and asks the model for a smaller step. The earlier messages and tool results stay in the event history. Open `/context` to inspect the latest request. Sign in with ChatGPT does not provide a hard output cap for an individual request. [OpenAI preview limitations](https://developers.openai.com/siwc/token-sharing-open-source/preview-limitations)

During multi-step work, Rexy carries forward the model's objective, findings with saved result references, and next action. When a prerequisite blocks further work, Rexy can report what it needs and carry that prerequisite into the next turn. It also identifies repeated calls with identical results, including workspace reads, listings and searches inside Lua programs. These references point to historical observations. Rexy still runs an explicit request for live data. The model can look up a saved result by sequence or by its tool name and original arguments. A lookup reads the historical observation. Use the live tool when current state matters.

Rexy checks the current contents of recently read files against the hashes saved in that session. It tells the model which files changed or became unavailable, so it can reread the files that matter to the current request. This works with unstaged edits and in workspaces without Git. Use a fresh search to discover new files or changes beyond recent reads.

Add `triage = { provider = "openai", model = "your-decision-model", mode = "decisions" }` as a separate field to classify user messages with the Decisions API. Use `mode = "structured"` to select a conversation model on either provider for that role. Rexy saves the classifier selection and result and uses the classification as advice for the conversation model.

### Choose a model

Press Ctrl+L to see the available connections and models. Choose a model and press Enter to use it for this session. In the picker, Ctrl+R refreshes the catalog. Select **Auto · semantic routing** to let Rexy choose a model for each new request.

![Switch model with Auto selected above the fixed models on a local example connection](screenshots/rexy-models.png)

Official OpenAI API, ChatGPT, and Anthropic connections offer **Auto · semantic routing**. Choose Auto to enable it for a session. OpenAI and ChatGPT use the latest stable luna for the classifier and fast tier. They use sol for balanced and astra for deep. Anthropic uses the latest stable haiku for the classifier and fast tier. It uses sonnet for balanced and opus for deep.

Use a `routing` table in your user configuration to override any tier or the classifier. Put the table at the top level for the default connection. Put it in a connection's settings for that connection. This example uses OpenAI and ChatGPT model families.

```lua
routing = {
  classifier = { family = "luna", version = "latest" },
  deep = { family = "astra", version = "6.3" },
  -- An exact ID works here too. Example value is "gpt-6.3-astra".
}
```

Rexy compares numeric versions in the selected connection’s catalog. Use an exact ID for previews, special variants, and dated snapshots. OpenAI and ChatGPT accept `luna`, `sol`, `terra`, and `astra`. Anthropic accepts `haiku`, `sonnet`, `opus`, and `fable`. Custom gateways require all four targets to offer Auto. Press Ctrl+L and select **Auto · semantic routing** to enable routing for the session. The classifier receives a bounded copy of the new user message, without tools, workspace files, memory or project instructions. The classifier advises on the tier. A fixed policy maps the tier to a configured model. An uncertain result uses the balanced model. Rexy saves the classifier input, usage, selected model, and advisory tool profile before it builds the work request. Tool follow-ups and interrupted requests keep that selection. The next settled request can select a different model and profile. The status line and F1 show the last selected tier, model, and tool profile. Select a concrete model to turn Auto off. Rexy stops if the classifier or its connection is unavailable. Select a manual model or repair the configuration, then press Ctrl+R.

The same classifier also selects an initial tool profile:

| Profile | Initially available tools |
|---|---|
| Answer | Discovery only, when there are omitted tools |
| Inspect | Workspace list, read and search; saved tool results |
| Change | Workspace inspection, edits, patches, commands and command controls; saved tool results |
| Research | Web search and fetch; saved tool results |
| History | Saved session history and tool results |
| General | Ordinary tool catalog; also used when tool intent is unclear |

The profile does not grant permissions. Only available, approved tools can be advertised or discovered. A specific profile keeps omitted tool identities for saved native calls and offers `tool_search` as a fallback. Loading a tool adds its full definition after the existing list, keeps it across tool calls and restarts, and expires that load when the request settles. A direct call to a deferred tool is refused. Manual model selection and General routing retain the ordinary catalog and discovery behavior.

This version selects model IDs, not per-tier reasoning effort. Work requests retain the connection's configured effort. Classification is an extra bounded model call, without access to conversation tools; measured classifier usage is included in the session usage report.

New Auto classifier requests allow up to 512 output tokens (including reasoning) on providers that accept an output cap. New `gpt-6-luna` classifier requests on the official OpenAI Responses API disable reasoning. Other classifiers do not set reasoning effort, and ChatGPT plan requests still omit the cap on the wire.

If the classifier fails, Rexy pauses with a safe diagnostic instead of choosing another model or retrying automatically. Press Ctrl+R to retry with the saved connection, input, budget and effort. If the classifier runs out of output tokens, choose a manual model with Ctrl+L, then retry.


Independent task verification is off in default Work. An ordinary request runs as plain work: Rexy does not qualify checks, capture a baseline, wait at completion or add independent qualification turns, and the run ends when the worker accepts the reply. Substantial Work requests use advisory task profiles, constraints, ordered implementation steps and acceptance outcomes even when independent verification is off. Workspace development also carries compact host-owned [Code with Intent](https://code-intent-evidence.emilsoderling.chatgpt.site/) language-independent authoring guidance for grouping, responsibility boundaries, extraction and readable layout. Apply it while writing; do not reread generated source solely to review style. The policy applies to handwritten code and complements rather than replaces trusted workspace instructions, dependencies and existing quality commands. Use the project's own conventions and quality checks; project-defined numeric thresholds are review triggers, not conformance or verification rules. Auto Deep routes for potential changes require a recorded plan and coverage at the final reply. The model can start authorized edits and commands before it records the plan. Before reporting a deep-change implementation complete, it records one coverage entry for each planned outcome using the saved observations. There is no separate source-quality checklist or mandatory reread. Checked entries reference saved tool results; gaps explicitly describe missing evidence. Rexy checks the coverage structure and source sequences, not the truth of the model's review. For ordinary development work, Rexy checks the active [roadmap](#track-a-work-goal) before accepting a final reply. This applies to multi-task plans and reviewed single tasks, including voluntary plans. An empty `next_step` leaves pending work open. If one task is blocked, Rexy continues the independent tasks. A premature reply gives the model one opportunity to continue. Rexy allows another attempt when the model completes a task that was open at the first rejection and keeps the previous completions. For a large task, a new applied edit followed by a successful command can also earn another attempt, up to twice per request. This does not mark the task done. If the review stalls, open `/roadmap` for details or press Ctrl+R to continue the saved request. Rexy keeps rejected replies out of the transcript. During a long context update, the status line shows “Summarizing conversation”. The model still runs the agreed project tests and builds. Run `/verify-task on` to turn verification on for the session (`/verify-task off` turns it off again); the setting applies from the next run and is kept with the session. `REXY_TASK_GATE=strict` and `proposal` and an explicit `REXY_TASK_REGISTRY` also request verification for every session. The rest of this section describes the verified path. With verification on, default Work mode records advisory task interpretation (profile, constraints and acceptance outcomes) with the first useful action, without a separate model turn. The host supplies the versioned profile guidance to later turns and retains the interpretation across repair; a new user request establishes its own scope. In the strict or explicit proposal workflow, the conversation model can select one built-in task profile automatically, without a separate classifier configuration: research, bug fix, feature, new application, standards implementation, refactoring, or review. The worker records the selection against the current user message and supplies the versioned instructions in later model requests, including repair turns. A new user message is classified in context rather than inheriting the previous profile automatically. Simple requests need no profile. Profiles are guidance, not permissions: the selected execution mode, sandbox and operator rules still control every action.

For a bundled task that needs native CLI probes in normal Work mode, Rexy captures a filtered, immutable pre-change snapshot and starts qualification in a separate job. After the snapshot identity and proposed response are saved, the worker can make authorized changes and run ordinary project checks. The background reviewer and both baseline measurement phases use the captured snapshot, even if the workspace changes or the proposal is revised. The worker receives qualification results at model boundaries; it waits for any pending result before independent verification. No change in tool permission, task scope, or completion semantics follows from the pending marker. Strict mode and explicit evaluator registries retain the blocking gate; file-only bundled checks also retain synchronous qualification. If the server restarts and the original in-memory snapshot is lost, Rexy reports the request unverified instead of collecting a new baseline from modified files.

If a foreground command waits for approval and will resume automatically, the worker releases its session claim. That pause leaves the goal open. The running server keeps the original snapshot for any pending review. After approval or rejection, Rexy delivers the command outcome and continues the work. It checks completion when the work ends. The snapshot only survives in the same server process.

The host can ask the bundled reviewer for one private correction when a fully mapped plan contains an invalid rule or a probe fails qualification. The reviewer receives the failing field or probe diagnostic and the original requirement mapping. It must keep the same requirements and source references. The host checks the revised plan and its controls against the same baseline. An invalid repair leaves the work unverified. A review correction does not count as a correction to the delivered work.

In interactive Work, each host review call uses the configured `worker.model_timeout_ms` or its own default of 120 seconds. After the call, Rexy allows at least 60 seconds for baseline measurements. Fixed run budgets still apply where configured. If an inline Python check expects success after the change but exits with an uncaught `TypeError` on the original files, Rexy can ask the reviewer to check the types it used. It sends the rule positions without the program output. The check depends on the traceback being present in the captured error text.

When the host plans the checks, the bundled reviewer can receive SHA-256 hashes of named files from that snapshot. Rexy looks up at most eight distinct relative paths from the current user message. A path must be a single word with a dot or a slash. A missing or filtered file has no entry. The reviewer can see if the entries cover every staged file. Rexy omits this field if the review would exceed its input limit. To check a request to keep a file unchanged, a rule must measure the final bytes against the original hash. The baseline alone cannot prove preservation.

For broad implementation profiles, the task proposal must include a coverage matrix that maps each material requirement family to one or more rule positions. Source references identify the saved user request or a successful read, and excerpts from a saved web or workspace read must match that result. References inform scope but do not authorize it. The reviewer receives the matrix, measured baseline status and verification environment. It independently evaluates scope, can refine the rules and mapping, and can return missing requirement families or capabilities. The host validates the mapping and retains every accepted requirement; changed or new reviewer checks must hold their measured baselines. The matrix and rule positions are saved and visible in task details.

If admission rejects a proposal and permits a retry, Rexy retains the exact model-authored draft for the current user request. The next work request includes its rules, requirement mapping and rejection diagnostic. Larger drafts have a reference to the read-only `session.task_draft` tool, which returns the saved proposal in bounded pages. A requirement has an optional stable ID, separate from its editable description. A revision can repair checks and references, reword or add families, or reconcile justified splits, merges, and removals. The host supplies the saved previous proposal and rejection to the independent reviewer. An accepted review must account for every prior family with current coverage positions or a reason for a justified removal. The host validates that reconciliation and the current rule mapping; the reviewer judges semantic coverage against the user request. Older drafts without IDs use their saved array positions. Previous rule text above the context bound is explicitly omitted, not treated as observed. The draft is provisional and grants no authority. Admission or terminal fallback retires it. Admission keeps separate durable budgets: two structural rejections and two qualification rejections per user request (one correction in each category). Malformed public rules or invalid source references consume only a structural rejection. Measured baseline, capability, and independent reviewer failures consume qualification rejections. The first rejection in either category permits revision; exhaustion of either category triggers the existing unverified fallback or blocks a strict gate. Old, unclassified rejection records count toward qualification. The rejection includes both counters and the failing field or qualification diagnostic. The rule schema exposes the existing argument, text, and pattern limits. Repair attempts after admission remain unchanged.

The reviewer assesses coverage by behavior family rather than by probe count. The existing bounded rule types and rule count remain in effect; a task that cannot fit those checks must report the limitation rather than accept partial coverage. After the configured unverified fallback, every model request retains the admission decision even after compaction. Sandbox project tests do not constitute an independent verdict. The profile selection and reviewer are model judgments, not a deterministic assessment of requirements completeness.


### Use your ChatGPT plan

From a terminal, sign in and list the models available to your account. The first command opens the system browser. [Sign in with ChatGPT](https://developers.openai.com/siwc/token-sharing-open-source/sign-in)

```sh
rexy login --account personal
rexy models --account personal
```

Select a model slug from that list in `init.lua`.

```lua
return {
  conversation = {
    provider = "chatgpt",
    account = "personal",
    model = "MODEL_SLUG",
  },
}
```

Run `rexy` in your project. F1 shows the selected model and account label. Use `rexy accounts` to list accounts and `rexy logout --account personal` to revoke one session. Rexy uses a protected local credential store and refreshes access when needed. Review plan limits and usage in [ChatGPT Settings](https://chatgpt.com/#settings/Usage). [Accounts and sessions](https://developers.openai.com/siwc/token-sharing-open-source/profiles-and-sessions) · [Models and inference](https://developers.openai.com/siwc/token-sharing-open-source/models-and-inference)

Rexy renders Markdown in replies as they arrive. Headings, emphasis, links, lists, quotes, code blocks, and tables have terminal styles. Tables wrap text within each column. A cell that contains only a comma-separated list of inline code items shows one item per line. In narrow windows, tables stack by field when the columns no longer fit. The session history records the final reply after the model call completes.

Click a local file link in a reply to open it in your terminal editor. An inline code path such as `src/main.rs` or `docs/` also opens on click. Files open with the active workspace as the working directory. Directories open with the selected directory as the working directory. Drag across a link to select transcript text.

At 96 columns or wider and at least six rows, the conversation stays on the left and the editor opens on the right. In standalone Rexy, click either side or press F12 to switch keyboard focus. If you shrink the terminal with the pane open, F12 switches between full-width views. Inside tmux, Rexy opens a native pane. Use your tmux bindings to move or resize it. Quit the editor to give the conversation the full width again. When you open a link in a narrow terminal, the editor uses the current terminal until you quit.

Click another link to open it in the same Neovim instance. Modified buffers stay available in Neovim. For other terminal editors, the latest selected link waits until you close the current editor.

Rexy uses your saved terminal editor, then `VISUAL`, then `EDITOR`. If the editor is missing or the command cannot start, enter an editor command or press Enter to cancel. After a successful run you can save the command for future sessions. Commands can include quoted arguments. To change a saved choice, edit or remove `terminal-editor` in your user Rexy state directory.

Prompt and reply timestamps use local 24-hour time. A prompt shows its send time even if it waited in the queue. Older messages include the date as `YYYY-MM-DD HH:MM`. When the provider reports an output count, Rexy labels it as `output tokens` and shows the average speed in `tok/s`. The rate covers the successful provider call, including its initial wait. Rexy shows `Speed unavailable` if the count is known but there is no usable timing.

Use `--workspace PATH` to choose a different directory and `--session NAME` to open a specific session. Without a session name, Rexy opens the most recently created session or creates `main`. You can write and send a prompt as soon as the session opens, while older messages are still loading. On Linux and macOS, every terminal on a workspace shares one [workspace server](#shared-workspace-servers). The TUI uses the adjacent `rexy-server` executable. You can select a different binary with `--server PATH`.

## Keyboard shortcuts

| Key | Action |
|---|---|
| Enter | Send the message. |
| Ctrl+J or Alt+Enter | Insert a line break in the composer or queued-prompt editor. Shift+Enter also works when the terminal reports it separately from Enter. |
| Up or Down | Move between visible rows in the composer or queued-prompt editor. |
| Ctrl+W | Delete the previous word in the active text field. |
| Ctrl+_ | Undo the last edit in the composer or queued-prompt editor. |
| Ctrl+V | Attach an image from the local clipboard to a prompt. Use the terminal's paste shortcut for text and file paths. |
| Ctrl+Z | Suspend Rexy on Unix. Run `fg` in the shell to resume. |
| Page Up, Page Down, or mouse wheel | Scroll the transcript. Ctrl+End returns to the latest reply. |
| Left-drag in the transcript | On a local Mac, release the mouse to copy. Press Ctrl+C to copy the selection again. On other platforms and over SSH, press Ctrl+C to copy. |
| Alt+Up or Alt+Down | Jump to the previous or next user prompt. |
| Ctrl+End | Return to the latest turn. |
| `/` | Show command suggestions in the message field. Type to filter, use the arrow keys to move, and press Enter to select. Commands that need arguments are filled in for editing. |
| Ctrl+P | Open the command palette from the composer. Press Esc to close it. |
| Ctrl+N or Ctrl+P | Move to the next or previous item in the active list. The arrow keys also work. |
| Ctrl+L | Open the model picker. |
| Shift+Tab | Cycle Work, Read-only, and Plan modes. |
| Ctrl+T | Open activity for the current session. |
| Alt+T | Expand or collapse the last visible tool group in the transcript. |
| Alt+I | Expand or collapse the last visible reasoning summary. |
| Alt+D | Open the full diff for the last visible edit. You can also click an applied edit header. Diff views show tabs at four-column stops. The file keeps its original tabs. |
| Ctrl+F | Search messages in the current conversation. |
| Ctrl+G | Open queued prompts from the composer. |
| Ctrl+N | Start a new session from the composer. In the session picker, use F5. |
| Tab | Fill in the selected slash command. |
| Ctrl+S | Search and open sessions in the current workspace. From a new empty session, the picker starts at the latest conversation and omits the empty row. A draft, title or tag keeps a session visible. Use Ctrl+E to rename the highlighted session or Ctrl+T to edit its tags. |
| F1 | Show the workspace, model, and sandbox status. Use Up/Down or Page Up/Page Down to scroll, and Esc or F1 to close. |
| F2 | Open command requests and their results. |
| F3 | Open proposed edits and review their diffs. |
| F8 | View tasks for the current goal. Press Esc to return to the composer. |
| Ctrl+C | Request a pause at the next safe boundary. A model call already in progress can return before the pause takes effect. |
| Ctrl+R | Resume a paused or stopped session. If the connection closed, reopen the workspace server or reconnect to the attached server. |
| Ctrl+Q | Quit. |

The server keeps a separate database for each canonical workspace path. The default state directory is `$XDG_STATE_HOME/rexy` when that variable names an absolute path on Unix. Otherwise, it is `~/Library/Application Support/Rexy` on macOS, `~/.local/state/rexy` on Linux, and `%LOCALAPPDATA%\Rexy` on Windows. Use `--state-dir PATH` to select a different location.

Rexy saves unsent prompts locally under `drafts` in the state directory. Reopen the same workspace and session to recover the prompt and cursor position.

To switch projects without replacing your draft, open Ctrl+P and choose **Open another workspace**. The palette puts `/switch ` in the composer and parks your draft. Enter the absolute path or press Tab for recent workspaces. Press Enter to switch, or Esc to return to the draft. When you return to the original workspace, use Ctrl+S to reopen the session if it isn't already active.

Press Ctrl+P and select **New session** to start a conversation in the same workspace. You can also use `/new-session`.

Use `/switch ABSOLUTE_DIRECTORY` to open another workspace in the same TUI. Rexy connects to the new server before releasing the old connection. The new server loads user settings and the remembered trust decision for that directory. Start Rexy with `--workspace-config` to allow project settings for this launch only. Use `--trust-workspace` instead to remember permission to load the project settings, instructions and repository skills on later launches and workspace switches. Only trust workspaces whose configuration and extensions you control. The permission applies to later changes to that project configuration; it does not grant tool execution access. Use `--forget-workspace-trust` to revoke the remembered decision. If a shared server is already running with different settings, restart it using the instructions in the mismatch error. Offline startup does not load remembered project settings. F1 shows whether the connected server enabled project settings. In attached mode, use `/attach ENDPOINT` to connect to another running workspace server.

Use `/models`, Ctrl+L, or select **Switch model** in the command palette. Rexy lists available models from the configured conversation connection, signed-in ChatGPT accounts, and configured API connections. For automatic API discovery, Rexy uses the workspace `.env` before exported environment variables. It keeps the key and base URL from the same source and does not fall back to an exported key when the workspace connection needs repair. Explicit connection settings take precedence. Each row identifies its connection. Search by model or connection, and select the row to use that model and connection for the current session. To enter an exact model ID, select that connection's **Enter model ID** row or press F4 on a model row.

The picker shows cached and local choices first. Cold or expired catalogs refresh in parallel and appear as they finish without clearing your search or moving a selection that is still available. Press Ctrl+R while the picker is open to refresh all available catalogs, even when fresh. If a provider is temporarily unavailable, Rexy marks its retained results as stale. Private catalog files under the server state directory remain fresh for 24 hours and are scoped by endpoint and credential or signed-in account. Catalogs contain no credentials. ChatGPT's catalog also provides account-specific context windows.

The selected model and connection stay with the session after reopening it. Rexy recognizes the same connection after an update to its built-in prompts. Press Ctrl+R to resume a stopped request. Auto keeps the model and tool profile it chose for that request. Opening a session alone does not retry a held request.

API-key connection identities distinguish the credential source as well as the endpoint and protocol. A key rotation at the same source keeps the identity; another .env file or credential environment variable is a different connection. New sessions created in the terminal inherit the current session’s model and connection. When you reopen an existing session, Rexy restores its own selection. Without a source session, Rexy uses the configured default. Rexy does not change connections if a catalog is unavailable. If a turn is running, pause it or wait for it to stop. After an explicit model or connection switch, press Ctrl+R to retry an unanswered request. Rexy keeps the original request in the history. An offline session uses the built-in model. If Rexy cannot verify the saved connection, it holds the session. This can happen when the account, endpoint, credential source or configured instructions change, or when an older session lacks a verifiable connection ID. Restore the original settings to resume directly. To authorize another connection for an unanswered request, press Ctrl+L, select a specific model on that connection and then press Ctrl+R. You can select Auto again after the reply.

When a model on the chosen connection has known reasoning effort levels, Enter opens a second step. Choose a level or **Use connection default**, then press Enter to save both choices. Esc goes back without applying anything. Auto and models without known levels skip this step. The session remembers an explicit effort when reopened, and new TUI sessions inherit it. To retry an unanswered request after changing only effort, press Ctrl+R; the original request remains in history.

For an additional explicitly configured API endpoint or `.env` source, add a `connections` list to your user `init.lua`. For example, with ChatGPT as the default:

```lua
return {
  conversation = { provider = "chatgpt", account = "personal", model = "MODEL_SLUG" },
  connections = {
    { provider = "openai", model = "MODEL_ID", env_file = "/absolute/path/to/.env" },
  },
}
```

An additional connection can set its own `routing = { classifier = "...", fast = "...", balanced = "...", deep = "..." }` in its conversation settings. Official OpenAI and ChatGPT connections can inherit routing overrides from an official OpenAI or ChatGPT default connection. Overrides do not carry across provider families or into custom gateways. Auto classifies and runs the work on the selected connection. The file must supply the provider's key and optional base URL together. Alternatively set `endpoint` and `credential_env` as for the default conversation. If you specify a custom credential environment variable, specify its own endpoint for a gateway; it does not inherit the conventional provider base URL. Multiple keys can use the same endpoint and model, with their credential source shown in the picker. The server reads available connections at startup; switching between them needs no restart. Independent task and evaluation profiles keep their configured provider.

Run `/usage` to inspect the provider-reported token measurements for saved conversation responses in the current session, including tool proposals, compaction summaries and resolved semantic-routing classifications. Rexy identifies partial or missing measurements. These totals exclude inherited replies, calls that did not save a response, and separate evaluator or advisory triage requests. They are not a billing or quota estimate.

The command palette and the model, session, and activity pickers open over the conversation. Dialogs grow with the terminal. Taller terminals show more results and give search fields extra padding. Slash commands and file suggestions appear directly above the composer.

Press Ctrl+P and type what you want to do. Try `undo` to find **Reverse applied edit**, `approve` to find command and edit reviews, or `sandbox status` to find **Workspace details**. Search terms help you find commands in the palette; they don't create new slash commands. Press Esc to close the palette without running an action.

When the composer is idle, a new review appears below the conversation. It shows the requested work and its scope. A draft, an open panel or a selection keeps focus. Optional commands stay in the command list.

- For sub-agents, outside access and commands, no action is selected. Use ← or →, Tab or a click to select an action. Press Enter to confirm. **Details** opens the full command review. Only that review offers saved grants.
- Use ↑ and ↓ to scroll or Ctrl+F to expand. If more of the scope remains below the visible area, Enter on an approval shows the next page and clears the selection.
- For **Review diff** or **Review patch**, Enter opens the proposed change. Read it before you press A to apply or R to reject.
- Esc leaves the request pending. In the expanded view, press Esc first to return to the smaller view. Typing or pasting in an inline approval starts a draft. Rexy does not reopen a deferred review on each refresh.

To return to pending work, click the status line or press Enter with an empty composer. If several kinds of review are pending, select one from the list. With a draft, use Ctrl+P. F2, F3 and F7 still open the full reviews.

A model can use `ask_user` while it continues other work. Press Enter with an empty composer to open the question, or use **Answer question** in Ctrl+P. When all useful work depends on a decision, `request_user_input` ends the turn. Rexy opens the question below the conversation if the composer is empty and no other review needs attention.

With the question open, press the number of an option to send it immediately. You can also move with ↑ and ↓ and press Enter. To write a reply, start typing or select **Write another answer**. Use that option if your reply starts with a choice number. Esc returns from the editor to the choices. Esc on the choices leaves the question for later. Rexy keeps unfinished answer text while you stay in the session. The question itself survives a restart.

If you are typing when a question arrives, your draft keeps focus. Pressing Enter on a plain text draft offers two actions. **Answer the question** continues the original request. **Replace request with this message** starts a new request. An answer cannot approve a command, edit, external access or sub-agent.

Select **Current task** in Ctrl+P or press F8 to inspect the plan, reported outcomes and related sub-agents. Use E for recorded task edits, S for session sub-agents and C for command history. The reported count measures acceptance criteria. The verification result is separate.

Press Ctrl+F or run `/history` to search saved prompts and replies. Press Enter to jump to a result, then use Page Up or Page Down to read around it. Esc returns to the latest reply. Select a saved reply and press Ctrl+B to fork into a new session in the same workspace. The fork inherits the conversation through that reply and starts with fresh tool approvals, actions, and the workspace's default model. Its next model request includes the inherited messages that fit within the context limit.

Run `/context` to see the event references in the latest saved model request, the number of memory entries, any clipped records, and the output limit. Input tokens appear when reported by the provider. Select a prompt or reply and press Enter to jump to it.

With a draft, choose **Queue after current work** or **Steer current work** in Ctrl+P to prepare the message. Press Enter to submit it or Ctrl+_ to undo the prefix. When a reply is in progress, Enter submits a prompt for the next safe delivery boundary. Use `/steer MESSAGE` to explicitly correct current work at that boundary. Use `/queue-next MESSAGE` for independent follow-up work that must wait for the current run to end normally and any active goal checks or repairs to settle. If no work is active, the follow-up is delivered normally. A held follow-up stays in the durable queue across suspension and restart; it does not interrupt verification or wake a suspended run. Resume the current work or withdraw the follow-up if you no longer need it. The queue marks held prompts as **After current**. Press Ctrl+G or run `/queue` to list the next 32 prompts that the worker has yet to pick up. Press Enter to edit the selected prompt in place, or Delete to withdraw it. F5 refreshes the queue. If the prompt changes or the worker takes it during an edit, press F6 to move your edits to the composer as a follow-up draft. Ctrl+_ restores any draft you had there before.

If the server stops while the TUI is open, Ctrl+R brings back the session and any open queue edit. Rexy checks the current prompt revision before you can save the edit. For an attached session, start the server at the same endpoint before pressing Ctrl+R.

Queued prompts appear separately until a model request includes them. Page Up lets you read earlier messages while a reply arrives. Page Down returns to the latest messages.

The line above the composer shows what Rexy is doing, with the tool target when available. It shows elapsed time from the first recorded model input. The timer continues across model and tool steps and includes time spent paused when a turn resumes. Waiting for approval or a paused turn has a static status and shows the relevant shortcut. The line below the composer shares space between shortcuts and notices. If both do not fit, the notice takes priority.

Rexy keeps short progress messages between tool groups. In Summary mode, the transcript shows a single live call by name and groups multiple calls while work continues. Failed or uncertain calls show details during work and counts after the reply. The counts use the status colors. The rest of the group summary keeps its usual color, even after a failure. Click a tool group or press Alt+T to expand or collapse the last visible group. The reply footer shows elapsed time and the number of dispatched calls, including failures and unknown outcomes. Provider output speed uses the measured provider call duration. Use `/tool-activity` or **Cycle tool visibility** in the palette to switch between Summary, Expanded, and Hidden. Hidden mode still shows failed and uncertain calls. Collapsed views group repeated Lua errors and show the failed read that stopped a program. Expand the group or use Ctrl+T to inspect each call. Review requests remain available with F2 or F3.

When a ChatGPT model advertises reasoning summaries, Rexy requests them during tool work unless reasoning effort is set to **none**. Click **Reasoning summary** or press Alt+I to read a summary supplied by the provider. Summaries start collapsed. The effort setting controls model work independently of what the transcript shows.

If you scroll back while Rexy works, the transcript keeps your position, including the part of a reply that has streamed so far. New output continues to arrive without moving the view. Scroll down to the bottom or press Ctrl+End to follow the latest reply. Rexy shows a hint when new output is available.

Press Ctrl+T or run `/activity` to inspect turns in the current session. Select a turn and press Enter to expand or collapse its tool activity. Use Page Up or Page Down to select a call in the details, then press O to read its recorded output. Press Esc to return to Activity. The Activity view is available in Hidden mode. Use `/extra-activity` or **Toggle activity notices** to show or hide notices in the conversation. These notices distinguish saved memory, memory added to model context, and applied file changes.

Use `/rename TITLE` to name the active session. Run `/rename` or select **Rename session** in the command palette to open the title editor. The session ID stays the same. Before you save a title, Rexy uses a short label from the first few delivered prompts. It skips greetings and marked code blocks. The picker shows a short prompt excerpt below the title.

Run `/recall-prompt` to put the latest sent prompt back in the composer for editing. Rexy does not send it until you press Enter. It does not replace another unsent draft. Run `/copy-reply` to copy the full text of the latest saved assistant reply, including Markdown and text outside the visible area.

On a local Mac, Rexy uses `/usr/bin/pbcopy` for selections and copy commands, including inside tmux. A drag replaces the clipboard when you release the mouse. A click or a selection containing only whitespace leaves the clipboard unchanged. The terminal may handle Cmd+C itself. In an SSH session or on other platforms, Rexy sends an OSC 52 request. The terminal and any multiplexer must allow it and may limit the size. Rexy cannot confirm delivery through OSC 52.

Run `/revert-edit ID` in Work mode to prepare a new reverse edit for an applied edit in this session. Review the new diff in F3 before applying it. If a file no longer matches the original edit's result, Rexy refuses the reverse edit or marks it stale at approval. The original edit record remains unchanged. Reversing file creation does not remove its parent directories.

Run `/copy-session-info` or select **Copy session info** in the command palette to copy diagnostic details for the active session. The summary includes the session ID, workspace name, model, mode, status, and last event number. It omits the transcript, full workspace path, and account label.

Use `/tag NAME` and `/untag NAME` to label the active session. To edit tags on any session in the picker, select it and press Ctrl+T. Type a tag name, or use the arrow keys and Tab to complete a tag from the workspace. Enter adds the tag or removes it if already assigned. Search with `tag:ux scroll` to find sessions tagged `ux` that also match `scroll`. Each workspace stores its own tags.

Use `/share-session ABSOLUTE_DIRECTORY` to send a read-only snapshot of the current conversation to another workspace under the same state directory. The recipient runs `/shared` to get the snapshot ID, then `/read-shared ID` to read it. New messages stay in the source session. Use `/unshare-session ABSOLUTE_DIRECTORY` in the source session to revoke access. The recipient cannot resume the source session or act on its command and edit requests.

## Customize the terminal client

Create `rexy/ui.lua` in the same user configuration directory as `init.lua`. Use `--ui-config PATH` to select an explicit file. In offline mode, Rexy loads the UI file only when you pass this option. Run `rexy ui check` to find errors without opening the terminal client. The [ui.lua reference](lua-api.md) lists every option, function, and limit, and [`docs/lua/rexy.lua`](lua/rexy.lua) provides type definitions for the Lua language server.

```lua
return {
  layout = { max_width = "full" },
  transcript = {
    user_alignment = "right",
    tools = "summary",
    activity_notices = true,
  },
  composer = { model_alignment = "left" },
  commands = {
    notes = {
      description = "Find workspace notes",
      takes_arguments = true,
      run = function(query, state)
        return { action = "memory", arguments = query }
      end,
    },
  },
  keymaps = { F4 = "workspace", ["Alt+m"] = "memory" },
  on_change = function(state, previous)
    -- Update values used by the panel when the view state changes.
  end,
  panel = function(state)
    if state.session == nil then return nil end
    return {
      placement = "right",
      title = "Session",
      lines = { state.session, state.phase, tostring(state.transcript_lines) .. " lines" },
    }
  end,
}
```

Set `layout.max_width` to `"full"` to use the terminal width with the usual edge padding. Set it to a number of columns, such as `120`, to cap the width of the conversation and composer. Replies wrap within that width. Omit the setting to use the default 176-column layout and 132-column reply wrap.

User messages align to the left by default. Set `transcript.user_alignment` to `"right"` to place them on the right. The setting applies to sent messages in the transcript. Set `transcript.tools` to `"summary"`, `"expanded"`, or `"hidden"` for the startup tool view. Set `transcript.activity_notices` to `false` to start with routine notices hidden. Palette changes apply until Rexy exits.

Run `/reload-ui` to load changes to `ui.lua` without restarting. If the file has an error, Rexy keeps the current script and shows the error. Reloading does not reset tool visibility or activity notices that you changed in the palette.

Put shared Lua code in a `lua` directory next to `ui.lua` and load it with `require`. `require("team.status")` loads `lua/team/status.lua`. A module runs once per load, and later calls return its first result. Module names use letters, digits, `_`, `-`, and `.`. Rexy rejects links that lead outside the `lua` directory and loads up to 32 modules.

The model and provider appear on the right side of the composer. Set `composer.model_alignment` to `"left"` to move them to the left.

### Terminal themes

Run `/theme` or press Ctrl+P and select **Change theme**. Use ↑, ↓, or Tab to preview a theme in the current session. Press Esc to cancel or Enter to save. Wide terminals show a color sample for each theme. On small terminals the list scrolls and the composer uses a compact layout.

| Theme | Lua preset | Appearance |
| --- | --- | --- |
| Default | `"default"` | Original Rexy colors with the terminal background |
| Flight Deck | `"flight-deck"` | Graphite panels, orange controls, cyan activity, and a framed composer |
| Mission Control | `"mission-control"` | Light instrument panels, dark text, burnt orange controls, and a segmented work indicator |
| Phosphor | `"phosphor"` | Green text on near black, minimal borders, and an ASCII spinner |
| Blueprint | `"blueprint"` | Deep blue panels, cyan lines, a ruled header, and an amber work indicator |
| Carbon | `"carbon"` | Neutral grays, minimal borders, and cool blue activity |
| Nostromo | `"nostromo"` | Olive panels, amber accents, heavy frames, and a segmented work indicator |
| Expedition | `"expedition"` | Forest green panels, brass accents, rounded menus, and an elapsed time display in minutes and seconds |

Rexy stores the choice in `theme.json` in the client state directory. A saved preset takes precedence over the `theme` table in `ui.lua`. If the file defines a theme, select **From ui.lua** to use it again. The picker leaves the file intact. The selected theme also applies to the startup and provider setup screens.

To customize a preset, set `theme.preset` in `ui.lua` to a Lua preset from the table. Omit the preset to start from Default. Each setting you omit keeps its value from the preset. This example changes the spinner and accent on Flight Deck.

```lua
return {
  theme = {
    preset = "flight-deck",
    surface = { accent = "#ffab6b" },
    components = {
      activity = { spinner = "line", interval_ms = 120 },
    },
  },
}
```

| Setting under `theme.components` | Default | Flight Deck | Other values |
| --- | --- | --- | --- |
| `header` | `"plain"` | `"instrument"` | `"ruler"` |
| `footer` | `"plain"` | `"instrument"` | |
| `menu.border` | `"rounded"` | `"square"` | `"minimal"`, `"heavy"` |
| `composer.frame` | `"rail"` | `"instrument"` | `"heavy"` |
| `activity.timer` | `"plain"` | `"instrument"` | |
| `activity.spinner` | `"braille"` | `"braille"` | `"line"`, `"segments"`, `"none"` |
| `activity.interval_ms` | `80` | `80` | Integers from 40 to 1000 |

Use `/reload-ui` to apply changes to existing replies and the reply in progress. For colors, use a hex value such as `"#9aa8bc"`, a terminal color name such as `"light cyan"`, a palette index as a string such as `"214"`, or `"reset"` for the terminal default.

```lua
return {
  theme = {
    metadata = "#9aa8bc",
    markdown = {
      heading = "light cyan",
      strong = "#d6cbf5",
      inline_code = "#a6d5ae",
      code_background = "#1c222b",
    },
    activity = {
      success = "#a5c9b5",
      warning = "214",
      error = "#f99da0",
    },
    surface = {
      accent = "light cyan",
      menu_background = "#181e26",
      selection_background = "#3c4958",
    },
  },
}
```

Markdown also accepts `emphasis`, `link`, `code` (fenced code text), `code_language`, `quote`, `marker` (list and quote markers), `table_header`, and `muted` (separators and link destinations). Activity also accepts `working`, `summary`, and `notice`. Rexy uses the activity colors in the transcript, Activity details, work status, and the states of reviewed edits and commands. If the file has an invalid color or an unknown theme key, Rexy shows a configuration error and starts with the default UI settings.

`theme.surface.foreground` and `theme.surface.background` set the base text and background colors. Within `theme.surface`, `accent` colors keys, markers, titles, and the focused composer frame, and `muted` colors hints. `text` and `text_muted` color text on menus, dialogs, and the composer. The backgrounds are `menu_background`, `field_background` (search and input fields), `selection_background`, `composer_background`, and `message_background` (sent messages). `menu_border` and `message_border` color the menu edge and the rail beside sent messages.

Set `theme.markdown.diff` to customize `added`, `removed`, `added_background`, and `removed_background` in both the transcript and edit review.

### Lua commands and callbacks

Commands appear in the palette and in slash completion. A command that takes arguments can also define `complete = function(typed, state)`. Press Tab after `/name ` to call it with the arguments typed so far. It returns up to 50 choices, each a string or `{ value, description }`. One choice replaces the typed arguments directly; several open a list.

```lua
commands = {
  topic = {
    description = "Ask about a topic",
    takes_arguments = true,
    run = function(topic) rexy.send("Explain " .. topic) end,
    complete = function(typed)
      local found = {}
      for _, name in ipairs({ "ownership", "lifetimes", "traits" }) do
        if name:sub(1, #typed) == typed then found[#found + 1] = name end
      end
      return found
    end,
  },
},
```

 A command callback can return `{ action = NAME, arguments = TEXT }` to run a built-in action, or return `nil` and act through the `rexy` module. Review decisions still require the keys on the review screen.

The `rexy` module requests client changes. Rexy applies them in order after the callback returns. A callback can request up to 16 changes, and text is limited to 4 KiB. If a callback fails, Rexy discards its changes.

| Function | Effect |
| --- | --- |
| `rexy.notify(text, level)` | Show a status message. Set `level` to `"error"` to show an error. |
| `rexy.composer.text()` | Return the current draft. |
| `rexy.composer.set(text)` / `rexy.composer.insert(text)` | Replace the draft or insert text at the cursor. |
| `rexy.send(text)` | Submit text as if you typed it, including slash commands. Rexy keeps a different unsent draft and shows an error instead. |
| `rexy.run(name, arguments)` | Run a built-in action. |
| `rexy.log(...)` and `print(...)` | Add a line to the Lua messages log. Tables are written as with `rexy.inspect`. |
| `rexy.inspect(value)` | Return a readable description of a value. Nested tables are shortened after four levels and 50 entries. |
| `rexy.api_version`, `rexy.version` | The `ui.lua` API version, currently `2`, and the Rexy version. Check `rexy.api_version` before using a newer feature. |
| `rexy.messages(limit)` | Return up to `limit` recent transcript messages, oldest first, as `{ role, text, at_ms }`. `role` is `user`, `assistant`, `tool`, or `edit`. The default limit is 20 and the maximum is 50. Text longer than 8 KiB is shortened. |
| `rexy.last_reply()` | Return the text of the latest assistant message among those messages, or `nil`. |
| `rexy.edits()` | Return the reviewed edits Rexy lists for this workspace as `{ id, path, state, detail }`. `state` is `pending`, `applying`, `applied`, `rejected`, `stale`, or `interrupted`. |

```lua
commands = {
  review = {
    description = "Ask for a review of the current draft",
    run = function()
      rexy.composer.set("Review this change: " .. rexy.composer.text())
    end,
  },
},
```

`rexy.ui.select(items, options, on_choice)` opens a list to choose from. Each item is a string or `{ label, detail }`, up to 200 items. Typing filters the list. Rexy calls `on_choice(item, index)` with the chosen item as you passed it, or with `nil` if you press Esc. `rexy.ui.input(options, on_confirm)` asks for one line of text and calls `on_confirm(text)`, or `on_confirm(nil)` on Esc. Both take `options.prompt` as the title, and `rexy.ui.input` also takes `options.default`. The dialog opens after the current callback returns. A newer dialog replaces an open one, and that one's callback does not run.

```lua
commands = {
  branch = {
    description = "Pick a branch to ask about",
    run = function()
      rexy.ui.select({ "main", { label = "release", detail = "Next version" } }, { prompt = "Branch" },
        function(item)
          if item then rexy.composer.set("Summarize " .. (item.label or item)) end
        end)
    end,
  },
},
```

Run `/lua-messages` to see logged lines and script errors from the current session. The log continues after a workspace switch.

`rexy.store` keeps small values across restarts. Use `rexy.store.get(key)`, `rexy.store.set(key, value)`, and `rexy.store.keys()`. Set a key to `nil` to remove it. Values can be strings, numbers, booleans, and tables of those types. Each workspace and connection mode has its own store in the Rexy state directory, limited to 256 keys of up to 64 bytes and 64 KiB in total. Rexy writes changes after the callback finishes. If two windows on a workspace change the store, the last write is kept.

`rexy.defer(ms, fn)` runs a callback once after a delay. `rexy.every(ms, fn)` repeats it with an interval of at least 100 ms. Both return an ID for `rexy.cancel(id)`. Up to 16 timers can be active, with delays up to 24 hours. Rexy checks timers about five times a second, so a timer can run up to 200 ms late. Panels and the status line redraw after a timer, command, or event handler runs. `/reload-ui` cancels the timers of the previous script.

```lua
local started = rexy.store.get("opened") or 0
rexy.store.set("opened", started + 1)
local clock = 0
rexy.every(1000, function() clock = clock + 1 end)
```

Use `keymaps` to bind a key to a built-in action or script command that takes no arguments. A key is `Ctrl+`, `Alt+`, or `Ctrl+Alt+` followed by a lowercase letter or digit, a function key such as `F4`, or `Shift+Tab`. Separate up to three keys with spaces to make a sequence, such as `"Ctrl+x s"`. The first key of a sequence needs a modifier or is a function key, so later keys can be plain letters. While a sequence is in progress, Rexy shows it in the status line. Press Esc or another key to cancel.

Key maps take precedence over built-in keys in the conversation view. Map a key to `false` to turn off its built-in action. The command palette shows the mapped shortcuts. Ctrl+C, Ctrl+Q, Ctrl+Z, Ctrl+R, F1–F3, F6, and F7 keep their built-in meaning. Ctrl+H, Ctrl+I, Ctrl+J, Ctrl+M, and Ctrl+W also stay reserved because terminals use them for Backspace, Tab, line breaks, Enter, and word deletion.

```lua
keymaps = {
  ["Ctrl+k"] = "history",
  ["Ctrl+x s"] = "sessions",
  ["Ctrl+l"] = false,
  edits = { ["Alt+t"] = "commands" },
},
```

A table named `edits`, `commands`, `queue`, `history`, or `palette` holds key maps that work only while that screen is open. They take precedence over the screen's own keys and follow the same key rules, so plain letters such as the approval keys keep their meaning. The 64-map limit counts maps on every screen.

View state includes `workspace`, `session`, `model`, `mode` (`"work"` or `"plan"`), `phase`, `working`, `transcript_lines`, `columns`, and `rows`. `on_change` runs when these values change. A panel can return `top`, `bottom`, `left`, `right`, or `replace` for its placement. Return `nil` to hide it.

Set `annotate = function(message, state)` to add lines under transcript messages. `message` has `role` (`user`, `assistant`, `tool`, or `edit`), `text`, and `sequence`. Return up to eight lines in the panel line format, or `nil`. Rexy calls `annotate` once for each message, starting with the newest and at most 16 times per screen update, and calls it again only when the message text changes or you switch sessions.

```lua
annotate = function(message)
  if message.role == "assistant" and message.text:find("TODO") then
    return { { { text = "Contains a TODO", role = "warning" } } }
  end
end,
```

Define up to four more panels in a `panels` table. Rexy draws `panel` first and then the named panels in name order. Each panel takes space from what the earlier panels left, and a `replace` panel uses the rest of the view. A panel that does not fit is skipped.

A panel line can be a string or a list of spans. A span is a string or a table with `text` and optional `role`, `fg`, `bg`, `bold`, `italic`, and `dim`. A role uses a theme color: `working`, `success`, `warning`, `error`, `notice`, `muted`, `metadata`, `heading`, `link`, or `code`. `fg` and `bg` accept the same colors as `theme` and take precedence over the role. A line can have up to 32 spans and 512 bytes of text.

Return a line from `status` to show it at the right of the shortcut row. Rexy hides it when the row is too narrow or shows a notice or a hint to the latest output.

```lua
panels = {
  build = function(state)
    return {
      placement = "top",
      title = "Build",
      lines = { { "Tests ", { text = "passing", role = "success", bold = true } } },
    }
  end,
},
status = function(state)
  return { { text = state.mode or "", role = "muted" } }
end,
```

Use the `on` table to handle client events. Handlers receive the current view state as their last argument. Rexy does not replay events from saved history when a session opens.

| Event | Arguments | When it runs |
| --- | --- | --- |
| `submit` | `text`, `state` | Before Rexy sends a new prompt. Return replacement text, `false` to hold the prompt, or `nil` to send it unchanged. A replacement replaces the draft. A retry of the same draft does not run the handler again. The handler also checks the message of `/steer` and `/queue-next`, and a replacement keeps the command. Other slash commands do not run it. |
| `turn_start`, `turn_end` | `state` | When the session starts or stops working. |
| `session` | `state`, `previous_session` | When the client opens a session, and after `/reload-ui`. |
| `tool` | `{ kind, name, outcome }`, `state` | When a tool result arrives. `outcome` is `"succeeded"`, `"failed"`, or `"unknown"`. |
| `edit` | `{ kind, files }`, `state` | When Rexy applies workspace edits. |

```lua
on = {
  submit = function(text)
    if text:find("TODO") then
      rexy.notify("Resolve the TODO before sending", "error")
      return false
    end
  end,
  turn_end = function(state)
    rexy.notify("Finished in " .. state.session)
  end,
},
```

If a callback fails, Rexy discards the changes it requested, turns off that callback until you reload `ui.lua` or restart, and shows the error with its file and line. Press Esc to dismiss the error. `/lua-messages` keeps it. Other callbacks keep running. A failing panel restores the default view.

## Archive a workspace

Schema 48 lets a parent wait for several sub-agents in one turn. It preserves existing waits and their deadlines. If you need to return to an older server, archive the stopped workspace before the upgrade. Older servers cannot open schema 48.

Schema 47 adds two indexes for verification history. Upgrading from schema 46 scans the event table and adds index entries only for verification events. Earlier databases also need the session recovery, catalog and history indexes from schema 46. This can delay the first open and increases disk use.

Rexy keeps previous sessions until you manage the state files. Check the size of each workspace and the time it takes to list and open sessions. Review storage when either exceeds your local budget. The [storage benchmark](development.md#session-storage) uses repeated text. Large tool results can use much more space at the same event count.

On macOS or Linux, finish pending work and [stop the workspace server](#shared-workspace-servers). From the source checkout, set `database` to the full path of the original `workspace-<hash>.sqlite3` or `offline-<hash>.sqlite3` file in the state directory. The hash is the SHA-256 digest of the canonical project path without a trailing newline. Choose two new directories with existing parents outside the project. Use Python 3.9 or later with SQLite 3.37 or later.

```sh
python3 -B scripts/session_storage.py archive "$database" "$new_archive_directory"
python3 -B scripts/session_storage.py restore "$new_archive_directory" "$new_state_directory"
```

The archive covers all sessions for that workspace and mode. It includes the available command, edit, goal, check and improvement databases and the local task registry. Back up project files, external registries, settings, shared state and drafts separately. Keep the archive private. It can contain prompts, command output and executable artifacts. Restore only trusted archives. The manifest checks file contents and session counts but cannot authenticate the source.

Restore checks database integrity and references and refuses to overwrite an existing directory. To check the copy, start Rexy at the same canonical project path with `--state-dir "$new_state_directory"` and the original mode. Use `--offline` for offline sessions. Check the session list and saved results before you rely on the copy. Neither command deletes sessions or frees disk space.

## Shared workspace servers

On Linux and macOS, `rexy` asks a background supervisor for the workspace server and starts the supervisor if it is not running. The supervisor keeps one server for each workspace and provider mode. A second terminal on the workspace joins the same server and sessions. A server keeps working after its terminals close. It stops after ten minutes without clients or work. The supervisor stops one minute after its last server.

The terminal that starts a server passes it the provider keys and base URLs, `PATH`, `XDG_CONFIG_HOME`, and the `REXY_` and `HARNESS_` variables. The supervisor keeps none of these, and `rexy server status` shows only their names. Restart the server to use new credentials or settings.

| Command | Effect |
| --- | --- |
| `rexy server status` | List running servers with their mode, process ID, options, and forwarded variable names. |
| `rexy server start` | Start the server for `--workspace`, which defaults to the current directory. Accepts `--offline`, `--model`, `--config`, and `--workspace-config`. |
| `rexy server restart` | Replace that server. Durable work continues in the new server. Connected terminals reconnect with Ctrl+R. |
| `rexy server stop` | Stop the servers for the current directory or `--workspace DIR`. Add `--all` to stop every server and the supervisor. |

Each command accepts `--state-dir`, and each state directory has its own supervisor. If the running server uses different `--model`, `--config`, or `--workspace-config` options, Rexy reports them instead of joining. Run `rexy server restart` with the new options. After you install a new Rexy, the next `rexy` replaces the supervisor and its servers. Sockets and server logs are in a private `rexy-*` directory under `$XDG_RUNTIME_DIR` or the temporary directory. Pass `--standalone` to run a private server that stops with the terminal. On Windows, each terminal runs a private server.

## Keep the server running

To run a server yourself, for example at a fixed endpoint, start it in a separate terminal. Use a socket directory owned by your account with access limited to that account.

```sh
mkdir -p -m 700 "$HOME/.rexy-run"
rexy-server --offline --listen "$HOME/.rexy-run/rexy.sock"
```

Attach from another terminal. You can attach more than one client to the same session.

```sh
rexy --attach "$HOME/.rexy-run/rexy.sock" --session main
```

On Windows, use a source checkout. Run `make build` and build the [native launcher](#native-sandbox). Use a local named pipe. Run the server and client commands in separate terminals under the same Windows account.

```powershell
.\target\debug\rexy-server.exe --offline --listen '\\.\pipe\rexy-workspace'
.\target\debug\rexy.exe --attach '\\.\pipe\rexy-workspace' --session main
```

Press Ctrl+Q to close the client. The server continues to process admitted messages. If the server stops, start it again with the same settings and press Ctrl+R in the disconnected client. The client opens the same session and reads its saved history. If the client cannot read a server reply, it shows the reason and disconnects instead of closing, and Ctrl+R reconnects in the same way. Press Ctrl+C in the server terminal to stop the server. Each workspace and provider mode has one server for a given state directory.

## Experimental sub-agents

By default, Rexy can start independent work automatically. For example, one sub-agent can prepare the frontend while the parent implements the backend. The model sees the delegation rules from the first turn. For ordinary requests, the server offers the tools after a saved plan has at least two distinct steps and an acceptance outcome. Each assignment must explain its benefit. Simple requests should stay with the parent.

Sub-agents use model quota. The defaults below apply to the workspace server. To change them, add a `delegation` table to the table returned by your user `init.lua`. Restart the server to reload it. Workspace configuration cannot set this policy.

```lua
return {
  delegation = { mode = "auto", max_workers = 5, review_patches = false },
}
```

Set `max_workers` to an integer from 1 to 16. The pool is shared across sessions. Extra work waits for a free worker. The limit of four assignments per message still applies.

In Work mode, the parent applies eligible patches when it receives them. Set `review_patches = true` to inspect and approve each patch first. This setting is independent of the launch mode. For example, `ask` asks once before starting the group. It does not require a separate decision for each patch.

Type `/delegation` to inspect or override the mode for the current session. Finish or pause the current turn before changing it. An explicit session choice takes priority over the user setting and survives a restart. Changing the mode applies to new assignments. Use `/sub-agents` to inspect existing work.

When a sub-agent runs, the activity area shows its assignment or the number running. Click this row or use `/sub-agents` to select an assignment. Press Enter to inspect it, P to view a patch or C to request cancellation. Confirm cancellation with Y.

| Command | When a sub-agent can start |
| --- | --- |
| `/delegation auto` (default) | Start eligible assignments without a launch prompt. |
| `/delegation ask` | Read the assignments, model and quota notice. Select **Start once** or **Continue alone** and press Enter. Esc leaves the group pending. Use **Review sub-agent request** in Ctrl+P to return. |
| `/delegation manual` | Give a direct instruction or enable a trusted project instruction. There is no separate approval prompt. |
| `/delegation off` | Block new assignments, including direct requests. |

For a direct request, start the first line with `Use sub-agents to`, for example “Use sub-agents to review the API and the storage design independently.” This permits a proposal before a plan is saved. In Ask mode you still review the group. To request delegation for a trusted project, put `Rexy: use sub-agents` on its own line in `AGENTS.md` (or `CLAUDE.md` if there is no `AGENTS.md` in that directory) and start the server with `--workspace-config`. The project instruction still requires a plan and respects Ask mode.

One user message permits one group of up to four assignments. A decline applies to the whole group. Sub-agents cannot delegate further. They use the server's startup connection and model unless you select a separate Explorer model. They consume model quota. The parent supplies the question and explicit context. Keep secrets out of both. Advisory sub-agents have no tools.

The parent handles questions for the group. **Waiting for sub-agent results** means the parent has paused until the requested results arrive, you send a message or the wait expires. You can still answer a pending question. If an assignment stops, Rexy shows the reason with the parent reply. Use **Inspect suspended sub-agents** in Ctrl+P for details.

A normal launch allows advice and, in Work mode without tool-call hooks, private patch proposals. Earlier assignments stay queued after a restart. Use `rexy --standalone --sub-agents` to resume eligible work and select roles explicitly. On a shared server, pass the flags to the server. With `--sub-agents`, the default role is advice only. Add `--implementation-sub-agents` for private patches. Use `--sub-agent-workers N` to override the configured pool size for this server. These flags keep the session policy for new requests.

To allow explorer sub-agents, add `--explorer-scope DIRECTORY` alongside `--sub-agents`. Explorers can read, list, and search inside that one workspace-relative directory. Paths are relative to the assigned directory, and searches do not apply Git ignore rules. Choose a directory whose contents may be sent to the configured model. Explorer scope is unavailable with tool-call hooks configured. Neither role can edit files or delegate further.

Add `--explorer-model MODEL` to select a different model for Explorers on the configured provider connection. Only the operator can set this flag, and it requires `--explorer-scope`. The override uses the selected model's default reasoning effort and does not change the conversation or advisory model. It is not available in offline mode.

Add `--explorer-profile review:2048:read,search` to give Explorer sub-agents a named policy with a 2,048-byte explicit context limit and only the read and search tools. This flag requires `--explorer-scope`. Repeat it with distinct names, for example `--explorer-profile index:0:list`, to let the parent choose a policy. With several profiles, the parent must name one when delegating; a sole profile is used by default. All profiles share the operator's Explorer directory and model settings.

Choose any subset of `read`, `list`, and `search`, or use `none` for no tools. The context limit can be 0–16,384 UTF-8 bytes and applies only to the `context` field, not the question or tool output. It is not a secret filter. On restart, the selected profile must still have the same name, limit, and tool set; changes to other profiles do not affect that attempt. An attempt started without a profile requires the server to still have none configured.

An implementation assignment lists up to eight workspace-relative files. Assignments in the same group cannot claim overlapping paths. Rexy rejects patches outside the assigned files. The model can read the filtered workspace, including files outside the Explorer directory. Tool-call hooks prevent implementation assignments.

Each implementation sub-agent works from a fixed copy of the filtered workspace taken when it receives the assignment. The parent can edit other files at the same time. The sub-agent cannot see these later edits. For an empty project, agree on the interface before assigning the frontend and backend.

The parent reserves the assigned paths while the sub-agent works. If it stops without submitting a patch, the parent can take over. When the parent receives a finished patch for the current request, it checks that it can still edit the workspace. It checks the assigned paths and the original contents of every target before writing. A changed target or an existing file at a proposed new path blocks the whole patch. Edits to unrelated files can proceed.

**Patch failed** means the final patch attempt failed. Rexy keeps earlier drafts private. **Check failed** means a check on the final patch failed or could not run. Rexy tells the parent which checks failed and leaves the workspace unchanged for that assignment. The parent can take over the files.

The sub-agent can run tests only when project checks are available. Configure [project checks](#project-checks) and use `--workspace-config`. Each check runs on a disposable copy of the original files with the proposed patch. Test output cannot change the proposal. A successful rerun of the same check clears its failure for that patch. Changing the patch requires fresh checks. Run integration checks after applying the patch to test the combined changes.

Each child run has default limits of eight model calls, twelve tool calls and 32,768 reported tokens. Each parent attempt can have up to four open sub-agents, including advice pending review. Use `/sub-agents` to see recent sub-agents, their status, and returned advice. Use `/sub-agents GOAL ATTEMPT` to filter the list. To cancel pending work, use the `/cancel-sub-agent GOAL ATTEMPT SUB_AGENT` command shown for that sub-agent. A request already sent to the provider may still consume quota.

Use `/inspect-sub-agent GOAL ATTEMPT SUB_AGENT` from the list to see status, queued or imported steering, and a preview of settled findings. Imported means saved in the sub-agent's history, not necessarily seen by a model. Inspection does not switch sessions, expose raw tool or model data, or grant control of the sub-agent.

Once the parent imports a settled result, its transcript shows the sub-agent's goal ID, attempt, and status alongside any advisory preview. **Patch submitted** records a proposal sent for review. Use `/sub-agents` to see the latest decision. **Patch applied** means the parent wrote the change. The parent still needs to check the combined result. **Patch outdated** means the proposal no longer matches the workspace. **Needs review** indicates an outstanding review. A cancelled result does not display a provisional reply.

For an automatically applied patch, the transcript shows the edit ID and the files that changed. Click the result heading to open its diff. Alt+D opens the last visible edit. In Work mode, use `/revert-edit ID` to prepare a reverse diff for the whole patch. Review it before applying it. If any file has changed, Rexy blocks the reversal.

For a pending proposal, open **Review patch** or select **Review sub-agent patch** in Ctrl+P. Press `A` to apply the displayed patch in Work mode, `R` to reject it or `Esc` to leave without deciding. The parent cannot rewrite pending, rejected or conflicting changes during the same request.

Opening history or restarting the server does not apply a previously delivered proposal. For older proposals, `/inspect-sub-agent-proposal GOAL ATTEMPT SUB_AGENT SUB_AGENT_ATTEMPT` shows the saved diff from the owning parent session. Older assignments without a file scope still require the original workspace contents.

The parent can wait for one or more sub-agents assigned to the current user message. Rexy releases the parent worker while it waits. Each result can arrive separately. The parent model resumes after all requested results arrive, when you steer the parent or after 30 seconds from the first wait in the turn. A restart preserves the original deadline. A timeout leaves unfinished sub-agents running.

The parent model can queue short steering instructions for an open sub-agent it delegated for the current user message. A sub-agent can receive up to four instructions of 1,024 UTF-8 bytes each. Steering doesn't interrupt a provider call or change the sub-agent's permissions. If steering is accepted before the result is finalized, the result must come from a turn that includes that instruction.

The parent model can also request cancellation of sub-agents it delegated for the current user message. The request returns without waiting for the worker to stop and does not replace a completed result. To cancel work from an earlier message, use the operator command.

The parent receives each result through its saved inbox. Findings have status `needs_review` and cannot verify a goal. To resume eligible work after a restart, start the server with `--sub-agents`. Explorers also require the same scope, directory, and model selection. Replacing the directory at the same path does not preserve the assignment. The explorer scope requires a filesystem that reports directory creation times. With no scope, explorers stay queued.

To resume an implementation assignment, enable the same role and keep the original workspace and model selection. Rexy releases the temporary copy when the run ends without more scheduled work or the server exits. To recover without that copy, the filtered workspace must still match the original snapshot. Otherwise, cancel the assignment and delegate again. Explorers and implementation sub-agents using API keys cannot resume after a server restart. The key source alone cannot confirm the account. If Rexy holds a sub-agent because its policy changed, cancel it and delegate again. You can cancel queued or held assignments even when sub-agents are disabled. Settling that cancellation does not call the model.

## Workspace tools

`workspace.search` accepts a file or directory, several search strings, a file suffix, and up to ten lines of context on each side. Set `regex=true` to treat the strings as Rust regular expressions matched against one line at a time; they run in linear time, and an invalid or oversized expression is refused with `invalid_workspace_regex`. A page holds up to 100 matches and 24 KiB. A `workspace.list` result holds up to 500 items and 24 KiB. Both `workspace.list` and `workspace.search` accept a path pattern relative to the selected directory. For example, `src/**/*.rs` matches Rust files under `src`. Use `*` and `?` within a name and a whole `**` component for zero or more directories. A pattern makes `workspace.list` recursive. Recursive search skips known build-output directories and Git-ignored untracked paths when the repository ignore list is available. Use `include_ignored=true` or select the file or directory directly to inspect generated content. If a search returns `next`, use it as `after` with the same query and scope to continue in path and line order. A search page describes live content, not a pinned snapshot. If `incomplete=true`, some scope or text was not covered; narrow the search or read the relevant file. The existing workspace visibility and scan limits still apply.

Use `workspace.read` with `first` and `count` for the passage you need. One call returns up to 2,000 lines and 24 KiB, so a typical source file arrives in one read. A line over 2,000 bytes is cut with a marker that names the `first` and `offset` to read next. The default result uses numbered text. Set `format` to `items` for individual line objects. Continue a partial result with its cursor and file revision.

`workspace.apply_patch` groups related edits under one edit ID. Pass a Codex-style patch with `*** Begin Patch`, file sections, and `*** End Patch`. File sections can update files with context hunks, add files in existing directories, or delete files. Pass the current revision for each existing file. Set `preview: true` to review the combined diff in F3. Rexy checks every file before writing. If a match is ambiguous or missing, the error identifies the hunk for the first 32 hunks. Count `@@` headers from zero across the entire patch. Include enough adjacent lines for a unique match. If a separate process changes a target during application or an I/O failure interrupts the patch, Rexy reports the interruption and preserves completed writes. Inspect the reported files before retrying.

Ask Rexy to list files, search for text, or read a file in the selected workspace. Reads and matches report the relative path and line number. The TUI groups recorded outcomes by turn.

Use the spelling returned by the file listing. Rexy excludes private paths such as `.env`, `.git`, credential stores, key files, its state database, and file or directory links. Reads accept regular UTF-8 files up to 1 MiB. A partial file read returns the next line and byte offset with the file revision. `workspace.git` output is limited to 48 KiB. Continuing with that revision detects a change between pages. Directory listings and searches report when a result reaches their output or search limit.

Type `@` and the start of a relative path, then press Tab. If several paths match, select one with the arrow keys and press Enter. Press Tab again after a directory to complete a path inside it. The composer adds a file reference that Rexy can read through its workspace tools. In offline mode, try `:read @sample.txt`.

You can also paste or drop workspace file paths into a prompt. Rexy converts existing files to relative references, for example `@"release notes.md"`. It accepts quoted names, escaped spaces and lists of paths. Mixed prose and paths stay as text. A reference does not grant additional file access.

The offline provider also accepts `:list`, `:read src/main.rs`, and `:search some text` to exercise the same read-only tools without an API call. Native sandbox availability gates command execution.

### Attach images

Press Ctrl+V with an image on the local clipboard, or paste a PNG, JPEG or WebP path. Over SSH, paste a path on the remote host. Rexy also accepts absolute paths to images outside the workspace. Other external paths stay as text.

Each attachment appears as `[Image #1]`, `[Image #2]` and so on. Use Backspace immediately after a marker to remove the image. Ctrl+_ undoes the edit. Typing a marker by hand does not attach a file. Press Enter to send the prompt to an image-capable ChatGPT or OpenAI model. To change a queued image prompt, withdraw it and send a new one.

Rexy saves a copy with the local draft. After submission, the session stores the copy for retries and later turns, even if the source file changes. The model receives the image data. The transcript shows the marker. Small files can retain embedded metadata.

Attach up to eight images per prompt, with a combined limit of 3.75 MiB after base64 encoding. Source files can be up to 24 MiB. Images can have up to 24 million pixels. Rexy can resize larger images to fit within 2048 × 2048 pixels and convert them to JPEG.

## Code Mode

Code Mode lets the model write a short, read-only Lua program that runs locally. The program can follow a reference from one file to another or filter several pages of data in one tool call. This can reduce the amount of text sent to the model. Rexy saves each read in the session for review.

The model can choose Code Mode automatically. You can also ask for it in the terminal without changing your [workspace mode](#workspace-modes). You do not need to write Lua.

> Use Code Mode to scan `records.jsonl`. Return the ID and line number of each record where `assignee` is explicitly null. Skip records that omit the field.

With these three lines in `records.jsonl`, the only match is `A17` on line 2.

```jsonl
{"id":"A16","assignee":"Sam"}
{"id":"A17","assignee":null}
{"id":"A18"}
```

Press `Alt+T` to expand the latest tool group. Look for **Run Lua program** and the number of reads.

Code Mode is enabled by default on macOS and Linux when the installed Lua runner passes the operating system's sandbox check. To disable it, set `extensions = { code_mode = false }` in the Rexy configuration and restart the server. A workspace cannot override a user setting of false. The model can still call individual [workspace tools](#workspace-tools) under the current permissions.

### Configure Lua resources

Put `code_mode_limits` inside the `extensions` table in your user
`~/.config/rexy/init.lua` (or the file selected by `--config`) and restart
the server. Set only the fields you need. This example allows more processing
time and memory while limiting how much data the program can read.

```lua
return {
    extensions = {
        code_mode_limits = {
            duration_ms = 20000,
            cpu_seconds = 4,
            memory_bytes = 16 * 1024 * 1024,
            instructions = 500000,
            max_reads = 8,
            max_total_read_bytes = 512 * 1024,
        },
    },
}
```

| Field | Default | Accepted values per program |
| --- | ---: | --- |
| `duration_ms` | 10,000 | 1–60,000 milliseconds of elapsed time, including reads |
| `cpu_seconds` | 2 | 1–10 seconds of runner CPU time, including native matching |
| `memory_bytes` | 8,388,608 | 1,048,576–67,108,864 bytes of Lua heap |
| `instructions` | 100,000 | 1,000–10,000,000 Lua instructions in multiples of 1,000 |
| `max_reads` | 32 | 1–32 calls, counting each item in a batch |
| `max_batch` | 8 | 1–8 calls, at most `max_reads`. The default shrinks to fit. |
| `max_source_bytes` | 8,192 | 1–8,192 bytes of UTF-8 Lua |
| `max_result_bytes` | 16,384 | 1–16,384 bytes of selected JSON before read references |
| `max_total_read_bytes` | 2,097,152 | 1–2,097,152 bytes of read results and catalog responses |

Each page counts as a read. Use direct reads for known line ranges. Split larger scans by file or range. The first limit reached stops the program. A failed program can return a recovery hint and the sequences of completed reads. Use `session.tool_result` to retrieve those observations. The worker deadline, operating
system limits and [regex budgets](#match-text-inside-lua) still apply.
The Lua heap covers VM allocations. Rust regex storage and the rest of the
runner use separate memory. Linux also limits the runner's address space to
512 MiB. Increasing elapsed time alone won't give a CPU-bound loop more
instructions.

These settings apply only to model-generated `tools.execute` programs.
Plugins, hooks and configuration scripts retain their own limits. Invalid
settings and attempts to set this table in a workspace configuration are
rejected. Workspace extension settings preserve the user's limits.

### Read-only tool programs

The model calls `tools.execute` (`tools_execute` on native providers) with a Lua function body in the `code` argument. For the request above, the program can use `rexy.each_line(path)` to read the whole file. It yields the text and line number, follows page positions, pins the file revision and joins UTF-8 fragments before returning a line.

```lua
local ids = rexy.json.array()
for line, number in rexy.each_line("records.jsonl") do
    local record = rexy.json.decode(line)
    if record.assignee == rexy.json.null then
        ids[#ids + 1] = {id=record.id, line=number}
    end
end
return ids
```

For structured data, iterate with `for row, line in rexy.rows(path) do ... end`. The line number identifies the start of the record. The optional second argument overrides the filename extension. CSV and TSV require distinct nonblank headers. Values stay strings, including empty fields. Quoted fields can contain separators, doubled quotes and newlines. A malformed record stops the program. JSONL and NDJSON use the JSON decoder on each line and keep explicit nulls distinct from missing keys.

```lua
local rows, headers = rexy.rows("orders.csv")
local total = 0
for row in rows do
    total = total + assert(tonumber(row.units))
end
return total
```

A follow-up can call `rexy.previous()` once to retrieve the latest recent successful program's selected result in the same session. Only file reads with recorded paths and revisions qualify. The host rejects pending pages, warnings and chained reuse. It checks each distinct file through the normal read policy and budget. A changed revision or an ineligible result returns nil. Recalculate on a miss. A denied or failed read stops the program. The check verifies the input versions, not the calculation itself.

For small files, use `rexy.lines`. This example reads a filename from the first line of `entry.txt`, then inspects two files in parallel.

```lua
local filename = rexy.lines("entry.txt")[1]
local files = rexy.lines({filename, "test_" .. filename})
local selected = {}
for i, lines in ipairs(files) do
    for number, line in ipairs(lines) do
        if line:match("^%s*return ") or line:match("^%s*assert ") then
            table.insert(selected, {file=i, line=number, text=line})
        end
    end
end
return selected
```

- `rexy.lines(path)` returns plain lines from a small file. A list of paths returns one array per file, in order. A truncated page or line stops this helper with `program_use_paged_read`.
- `rexy.tools.list("workspace", 0)` lists tools in a namespace from a zero-based offset. Use an empty namespace for all eligible tools. `rexy.tools.search("read")` ranks matches by keyword. Both return `tools` (up to ten summaries) and `total`.
- `rexy.tools.describe(name)` returns a tool's name, version, description and `arguments` schema, or `nil` for an unavailable name. Discovery respects the current read source. Each lookup uses one of the runner's 32 host requests and counts toward the cumulative data budget.
- `rexy.call(name, arguments)` uses the ordinary arguments for `workspace.list`, `workspace.read` or `workspace.search`. Check for incomplete coverage. Continue a file read with `next.first`, `next.offset` and `revision`. The final workspace page has no `next` in Lua.
- `rexy.batch({{name="workspace.read", arguments={path="a"}}, {name="workspace.read", arguments={path="b"}}})` runs up to eight independent workspace reads and preserves their order.
- `rexy.json.decode(text)` and `rexy.json.encode(value)` convert JSON data. A missing field is `nil`. JSON null is `rexy.json.null`, which is true in a Lua condition. Check for both when following an MCP cursor.
- Return one value. Use consecutive array indices starting at 1 or string keys for an object. Sparse arrays, mixed keys, cycles and non-finite numbers cause an error. Empty tables default to arrays in results and objects in call arguments. Use `rexy.json.array()` or `rexy.json.object()` to specify the type. Decoded containers retain their type.

By default each program has a 10-second deadline, up to 32 reads, 8 KiB of source and 16 KiB of JSON output. Worker limits also apply. The program cannot run commands, change files, invoke other programs or directly access files, credentials or the network. The Lua libraries include string, table, math and utf8. There is no `pcall`, `xpcall`, `load` or `require`. A refused or failed read stops the program. Other reads in a batch can already be in progress.

The next model input contains the selected `result` and an ordered `reads` array of saved result sequences. Each read has its own action record. Use `session.tool_result` with a sequence to retrieve an original result. If a file page has an outstanding continuation, `pending_pages` records its sequence, revision and position separately. This tracks file reads only. It cannot prove the program processed each row or applied the correct filter.

A warning can indicate a missing key that exists in a child object. This check examines up to 32 entries at one level and leaves the missing value unchanged. A failure includes a category and the source line when available. A failed child read can include its one-based index, saved sequence and cause. Raw Lua error messages and stack traces stay out of the model input.

### Match text inside Lua

Use `workspace.search` with `regex=true` to search files. For text already in
memory, use `rexy.regex` directly. Matching runs inside the isolated process
and consumes no host requests. Lua's long brackets preserve backslashes.

```lua
local r = rexy.regex
local line = "error-123 warning-45"
if r.is_match([[(?i)error|warning]], line) then
    return r.find_all([[\d+]], line) -- {"123", "45"}
end
return rexy.json.array()
```

All three functions take a Rust regex pattern and UTF-8 text. `is_match`
returns a boolean. `find_all` returns an array of non-overlapping matches.
`captures` returns `nil` for no match. Otherwise index 1 holds the first full
match and subsequent indices hold groups in order. An unmatched optional
group is `rexy.json.null`.

A program can reuse up to 16 distinct patterns, each at most 1 KiB with
a 256 KiB compiled size limit. Invalid or overly complex patterns stop the
program with `program_invalid_regex`. Calls share budgets of 4,096 operations,
2 MiB of input text, 1,000 returned entries (including empty matches and
capture slots) and 16 KiB of extracted text. Exceeding a budget or the
pattern length limit stops the program with `program_regex_limit`.

### MCP reads in a program

In Work mode a program can call one configured read-only MCP tool repeatedly by its advertised dotted name. To let a program pass data between specific reads, add `program_tools` to that connection. Each name must already be in `tools`. For example, this connection permits project lookup followed by issue listing.

```lua
extensions = {
    mcp = {
        tracker = {
            url = "https://tracker.example.com/mcp",
            tools = {"get_project", "list_issues"},
            program_tools = {"get_project", "list_issues"},
        },
    },
}
```

Calls run in sequence on the same connection. Separate connections stay isolated even when they use the same URL. Programs cannot combine workspace and MCP reads. Rexy checks supported object schemas before dispatch, including required properties, extra properties, nested types, arrays, length limits, enums and constants. A tool with unsupported constraints such as references or patterns remains available for direct calls only. Grant access only to trusted servers. The server supplies the read-only annotation.

## Named Markdown knowledge directories

Knowledge is opt-in. Nothing is loaded or indexed automatically. `AGENTS.md` is guidance, not a way to grant or publish knowledge. Ordinary workspace tools still work as before.

In Work mode, run `/knowledge init` from the composer (also listed in Ctrl+P), or explicitly ask Rexy to initialize workspace knowledge. The slash command does not call the model. Rexy creates a new `knowledge/` directory and makes it available immediately as the writable `project` collection. The registration is private to this workspace and survives a server restart. Repeating initialization reports that it is already enabled. Rexy refuses to adopt an existing `knowledge/` path or override a conflicting alias or root. It does not edit Lua, grant project trust, or import notes. Unrelated collections, including personal collections, remain available.

For an existing collection, ask a question such as “Search the team notes for the default page size and the upper limit.” Press Alt+T to expand the tool calls. In this example, `knowledge.find` located a match and `knowledge.read` opened the matching note.

![Expanded activity shows one search hit in the team collection and a read of catalog.md](screenshots/rexy-knowledge.png)

Rexy can reuse derived outlines, including heading labels and byte ranges, in memory. Each workspace gateway keeps up to 16 recent revisions within a 16 MiB cache budget. Every lookup or selector edit still checks access to the requested file and reads and hashes its current contents before reusing an outline. The cache keeps no full note contents and creates no persistent index.

Add this field to the table returned by a **trusted project** `.rexy/config.lua` to expose repo-local notes:

```lua
knowledge = {
  team = { path = "docs/team" },
},
```

Add this field to your **user** `init.lua` to make shared and personal notes visible in selected workspaces:

```lua
knowledge = {
  shared = { path = "/work/alpha-notes", workspaces = { "/work/alpha" } },
  personal = {
    path = "/home/me/.local/share/notes",
    workspaces = { "/work/alpha", "/work/beta/repo" },
    writable = true,
  },
},
```

`/work/alpha` covers both `/work/alpha/repo1` and `/work/alpha/repo2`, not `/work/alphabet`. `team`, `shared`, and `personal` can coexist. Only user config can grant an absolute root or select workspaces. Projects cannot reuse a user alias. Use existing root directories and their real filesystem spelling, not symlink aliases. Discovery returns alias and writable status, not configured filesystem paths.

- `knowledge.discover {}` lists available aliases. With no collections, it returns an empty list and how to opt in; note tools are not offered.
- `knowledge.init {}` is the Work-only conversation tool for explicit initialization. It takes no options and is not available in Code Mode.
- `knowledge.list {name, directory?}` returns relative Markdown paths without opening notes. With `include_metadata: true`, it returns up to eight `{path, metadata?}` items per page instead. Metadata is limited to `title`, `description`, and up to eight `tags` from leading `---` YAML frontmatter closed by `---` or `...` within the first 8 KiB. The `metadata` key is omitted when unavailable or invalid, so Lua can safely check `if item.metadata then`. Values are clipped for display. If `next_after` is neither `nil` nor `rexy.json.null`, pass it as `after` with the same `name`, `directory`, and `include_metadata` to continue in component-wise path order. If `truncated` is true without a cursor, narrow the directory; the scan could not cover it fully.
- `knowledge.find {name, query, directory?, path?}` matches literal, case-sensitive text. Use `path` for one known note or `directory` to narrow a scan, not both. Hits include the relative `path`, line, `revision`, and two zero-based UTF-8 byte offsets: `offset` starts the excerpt; `match_offset` starts the first match on that line. Narrow the scope or choose a more specific query if results are `truncated` or `incomplete`. This replaces the retired implicit `knowledge.search` and `knowledge.open` tools, including in existing sessions.
- `knowledge.outline {name, path, revision?, offset?, at_byte?}` parses one note on demand. Each item has a `kind`, opaque `selector`, `parent` (the enclosing section's selector or `null`), and a half-open source byte range (`start`, `end`). Sections also have `title` and `level`; lists, quotes, tables, and code blocks are selected as units. Duplicate entries have separate selectors. To page, pass `next_offset` as `offset` (an item index) with the returned revision. To jump from a hit, pass its `match_offset` as `at_byte` with the hit's `revision`, and omit `offset`. The byte must be at a UTF-8 character boundary before EOF. A jump returns only entries containing that byte, from outermost section to innermost and then the block, if present. No containing entries means empty `items`; `next_offset` is always `null` for a jump. If the note changed, search again.
- `knowledge.read {name, path, revision?, offset?, selector?}` returns exact source for the page. Without a selector, use file byte offsets, including a search hit's offset and revision. With a selector, send the outline revision and use byte offsets relative to the selected source. Continue with `next_offset`, the same revision, and the same selector if used. If the revision changed, outline or read again.
- `knowledge.save {name, path, content, revision?}` is available only in Work mode for directories with `writable = true`. Collections default to read-only. Omit the revision to create a note, including missing subdirectories beneath the root; use the current revision to replace a note. Saves are limited to 16 KiB of text. No deletes.

- `knowledge.edit {name, path, selector, revision, operation, content?}` uses the same writable-collection and Work mode rules as save. It changes an existing note only. Use `replace`, `insert_before`, or `insert_after` with literal `content` (up to 16 KiB), or `remove` without `content`. The tool does not add separators or normalize line endings; include any Markdown spacing needed in the supplied text. Bytes outside the selected change are preserved. The input and result note are limited to 256 KiB. After a successful edit, get a fresh outline before reusing a selector.

In [Code Mode](#code-mode), `tools.execute` can use the five read tools through `rexy.call`. Programs cannot save or edit notes. For example, read the first page of the most specific outline entry for a hit in `runbook.md`:

```lua
local hits = rexy.call('knowledge.find', {
  name = 'team', path = 'runbook.md', query = 'failover',
})
local hit = hits.items[1]
if not hit then
  return {found = false, incomplete = hits.incomplete}
end
local outline = rexy.call('knowledge.outline', {
  name = hits.name, path = hit.path, revision = hit.revision, at_byte = hit.match_offset,
})
local item = outline.items[#outline.items]
if not item then
  return {found = true, has_outline_entry = false}
end
return rexy.call('knowledge.read', {
  name = outline.name, path = outline.path, revision = outline.revision, selector = item.selector,
})
```

For paged reads or outlines, check `next_offset` for both `nil` and `rexy.json.null` before passing it back with the same revision. Symlinks, hidden and protected note paths, and instruction files are excluded. Project directories also exclude nested repositories and ignored untracked paths; explicit user directories do not depend on Git. Reads are bounded and results are untrusted reference text, not instructions. Requested content can enter session history and be sent to the configured model.

## Workspace memory

Use `/remember KEY TEXT` to save memory for the current workspace. `/memory` lists recent visible items. `/memory QUERY` searches their keys and contents. `/forget KEY` removes an item you own and its sharing grants.

Use `/share-memory KEY /absolute/workspace/path` to grant another workspace under the same state directory access to one item. Use `/unshare-memory` with the same arguments to revoke it. Offline sessions use a separate memory database.

The worker retrieves up to four matching memories by default and records the exact items it supplied to the model. Configure this with `memory = { retrieve = 4, capture = false }` in Lua. Set `retrieve = 0` to turn off retrieval. Set `capture = true` to save user messages that start with `Remember:`. Removing a memory prevents future retrieval. Saved model requests retain the context they already used.

## Skills, plugins, and MCP

Start Rexy with `--workspace-config` to load trusted project guidance and discover `.agents/skills/<name>/SKILL.md`. Rexy reads `AGENTS.md` from the Git repository root (or the workspace when there is no repository) down to the workspace directory, deeper files last so they take precedence. A directory without `AGENTS.md` may supply `CLAUDE.md` instead. Each file appears under a heading with its repository-relative path and revision. Each file is cut at 32 KiB and the total at 64 KiB, keeping the deepest files first, and a cut is marked in the text. Files in directories below the workspace are not loaded. Restart Rexy to load changes. Run `/extensions` to see the skill catalog. The skill directory name must match its `name` field.

Use the `extensions` table to register skill paths, plugins, and MCP servers explicitly. Paths can point to a directory in the current workspace or to an absolute directory you manage. An explicit skill takes precedence over a discovered skill of the same name. Plugins and MCP servers use the explicit configuration path.

```lua
return {
  extensions = {
    skills = { "./skills/review" },
    plugins = { "./extensions/team-tools" },
    allow = { ["team-tools/docs"] = { "lookup" } },
    mcp = {
      handbook = {
        url = "https://mcp.example.com/handbook",
        token_env = "HANDBOOK_TOKEN",
        tools = { "search" },
      },
    },
  },
}
```

Use `/extensions` to see the workspace catalog. Complete `@skill:` or `@mcp:` with Tab. The model sees each enabled skill in an index inside the description of the `skill.load` tool: its name, a description cut to 160 characters, and where it came from. It calls `skill.load` with a name to read `SKILL.md` in 16 KiB parts and to see the bundled file names; only the instructions load, and bundled files stay on disk until the model reads them with the workspace tools. The saved call records the exact skill revision, and a session can load only the revisions it pinned. A session that pinned the older per-skill `skill.<name>.<revision>` tools still offers them. Bundled scripts and `allowed-tools` entries do not add execution permissions. [Agent Skills specification](https://agentskills.io/specification)

For manual and General routing, extension tools stay out of the way of the built-in tools. With at most eight MCP and Lua plugin tools in a session, the model sees them like any other tool. With more, or with definitions over 16 KiB, the model sees only the built-in `tool_search` tool and `work_state.tool_discovery` with the number of deferred tools. `tool_search` takes `query` keywords and an optional `limit` (default 5), returns the best matches with their descriptions and argument schemas, and loads them for the rest of the session, which survives a restart. A loaded tool joins the tool list after the built-in tools, up to 24 per session. A call to a tool that was never loaded is refused with `tool_not_loaded` and nothing runs. Built-in tools are never dropped to make room.

Rexy loads the shared skill and MCP components of Agent Plugins 1.0 and 1.1, legacy Codex packages, and Copilot packages. An imported MCP server requires an explicit allow list. Rexy supports Streamable HTTP and exposes only allowed tools advertised as read-only. Configure bearer credentials through a direct MCP entry. Stdio servers, hosted app registrations, hooks, and client-specific commands or agents are outside the current import support. [OpenAI plugin packaging](https://developers.openai.com/plugins/build/plugins) · [Copilot plugin reference](https://docs.github.com/en/copilot/reference/copilot-cli-reference/cli-plugin-reference) · [MCP transport specification](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)

### Lua plugins

A Lua plugin implements one read-only tool. Start one with `rexy plugin new plugins/word-count`, which writes a working plugin, and try it with `rexy plugin check plugins/word-count --run '{"path": "README.md"}'`. Its directory holds `rexy-plugin.json` and the entry point the manifest names. The entry point returns a table with a `run(arguments)` function, which receives the model's arguments and returns a JSON-compatible value.

```json
{
  "schema": 1,
  "plugin_id": "word-count",
  "version": "1.0.0",
  "api_version": 1,
  "digest": "sha256:<digest of word-count.lua>",
  "entry_point": "word-count.lua",
  "capabilities": ["workspace.read"],
  "owner": "docs team",
  "description": "Count the words in a workspace file.",
  "arguments": { "type": "object", "properties": { "path": { "type": "string" } }, "required": ["path"] }
}
```

```lua
return {
  run = function(input)
    local page = rexy.call("workspace.read", { path = input.path, format = "items" })
    local words = 0
    for _, item in ipairs(page.items) do
      for _ in string.gmatch(item.text, "%S+") do words = words + 1 end
    end
    return { words = words }
  end,
}
```

The operator approves a plugin in trusted configuration by pinning the entry point's digest and granting capabilities. A grant must name a capability the manifest declares; the manifest alone grants nothing. Grantable capabilities are `workspace.list`, `workspace.read`, and `workspace.search`, which take the same arguments and return the same results as the model's workspace tools.

```lua
return {
  extensions = {
    lua = {
      { path = "./plugins/word-count", digest = "sha256:...", capabilities = { "workspace.read" } },
    },
  },
}
```

`rexy plugin check DIR` validates the manifest, names the first field it cannot accept, and prints the `extensions.lua` entry for the current revision with its digest and every grantable capability the manifest declares. After you edit the entry point, the check prints its new digest; update `digest` in `rexy-plugin.json` once you have reviewed the change, then the pin in your configuration. Add `--run JSON` to call `run` against the current workspace (or `--workspace DIR`) with the declared capabilities and print its result, or the Lua error with its line and stack. When the entry point no longer matches the manifest or the pin, `/extensions` shows the plugin as blocked and the model cannot call it. Each call runs in a fresh `rexy-lua-runner` process with a 10-second deadline and no file, process, network, or module access of its own. On Linux with Bubblewrap and on macOS, that process also runs in an operating system sandbox that hides user files; `/extensions` ends each plugin's line with `sandboxed` or `process limits only`. See [Lua runner process](decisions.md#lua-runner-process). A call to an ungranted capability fails the tool with `lua_capability_denied`, and the saved tool outcome records it. Clients only see the failure code; the server log keeps the Lua error, and `rexy plugin check --run` shows it in your terminal.

### Public web research

Online sessions offer two independent tools. Neither needs project configuration, an API key or a model-specific search feature. Use `/extensions` to check availability.

- `web.search` sends the public query to DuckDuckGo. Rexy extracts titles, destination URLs and excerpts from the HTML response. A search result is a lead. Read the source before relying on it.
- `web.fetch` requests a known URL directly from the site. Rexy extracts headings, text and public links locally. You can read a page even when search is unavailable. The destination sees the connection from your machine. A redirect can send the request to another public site.

Send only public queries and URLs. Keep credentials and private workspace content out of both tools. The reader accepts HTTP and HTTPS domain names on default ports. It checks each redirect and filters resolved addresses before connecting. It sends no account credentials or cookies. It does not execute JavaScript. Use a public HTML or UTF-8 text source for a page that requires scripts, a sign-in or a PDF reader. A request can follow up to five redirects. Responses larger than 2 MiB fail. A tool result contains up to 24 KiB of text and reports truncation. A search challenge, access refusal or rate limit is a failed lookup.

Set `extensions = { web = { search = false } }` in your configuration to keep only direct page reads. Set `extensions = { web = { enabled = false } }` to disable both tools. Remove the old `extensions.web.endpoint` setting. A project cannot re-enable a web tool disabled in user settings. Offline mode disables both tools. Web tools give no network access to shell commands.

Successful results stay in the session. Fetches up to 12 KiB stay inline. Larger pages can appear as source cards with excerpts and headings. Search results over 6 KiB can appear as compact hits that preserve each title and URL. Both retain the saved result sequence and truncation state.

Use `session.search_context` to search up to 64 recent saved results or one specified result. It searches locally and prefers exact phrases. Matching search excerpts include the title and URL of the hit. Repeated matches can return references. Set `include_repeats` to request the text again. Use `session.tool_result` to page through saved output. A missing match does not establish that the text was absent from the original page. Neither tool can recover text omitted during retrieval.

If Rexy clips a page, increase `max_characters` up to 24,000 or use a more specific document. A URL fragment does not change the page prefix that the site returns.

## Where commands run

In Work mode, type `!git status` at the start of the composer to request a command directly. Rexy splits the text into arguments and applies the same command policy as for a tool call. Quotes group arguments. Shell operators such as pipes have no special meaning here. Check the result in the conversation or press F2. You can ask a follow-up about the output.

| Execution path | Files and tools | Network access |
| --- | --- | --- |
| [Host](#host-commands-and-permissions) | Ordinary Work commands use your tools and can modify the live workspace when Seatbelt on macOS or Bubblewrap on Linux is available and host commands are enabled. | Restricted and Standard run ordinary commands offline. The host network setting limits which requests can receive network access. Check the policy before approval. |
| [Isolated copy](#native-sandbox) | Requests that test a pending edit, use an external input, publish outputs or request verification need a staged copy. This path also serves commands when the host path is disabled or unavailable. | Off by default. On Linux, an approved HTTPS relay can allow a specific destination. The development guest can use its own loopback interface. |

Use `/permissions` to see the host settings and rules. Press F1 to check the sandbox. Without a suitable backend, Rexy cannot run that command. Read-only and Plan modes disable commands.

## Native sandbox

For isolated execution, Rexy stages workspace files in a private copy and records a digest of the copied paths, contents, and executable modes. Staging uses the workspace path policy and skips `target`, `node_modules`, `.pnpm-store`, `.venv` and `__pycache__` directories. When Rexy can read the workspace's Git metadata, it also skips ignored untracked paths. The snapshot limits are 16,384 entries, 64 MiB per file and 384 MiB in total. Rexy identifies the limit that stopped staging. If a Git status listing exceeds 48 KiB, Rexy retries with untracked directories grouped under names that end in `/`. Inspect those directories before deciding what to stage.

On Linux, run Rexy as a non-root user. Install Bubblewrap and `prlimit` through the system package manager. The launcher gives the process a private network and process view, clears its environment, mounts system tools read-only, and bounds scratch space, process time, memory, and output. The Workspace panel shows the host's launch result. When the host rejects namespace setup, it shows Bubblewrap's diagnostic.

On macOS 13 or later, run `make macos-sandbox` with Xcode and a Docker builder available. This creates a signed launcher and a Debian boot image under `target/debug/rexy-macos-sandbox`. Set `REXY_MACOS_SANDBOX_DIR` to use a different build location. Isolated execution uses Apple Virtualization. Each isolated command runs with a Debian toolchain in a fresh guest with a read-only project copy and private scratch space. The VM has no shared folders, permanent disks, or network devices. The builder uses Docker during image assembly. This backend was verified on Apple Silicon.

For a source installation, run `make install MACOS_SANDBOX=standard` to install the built guest beside the server. For a downloaded client, keep the archive's executables together. From the checkout where you built the matching guest, set its path before starting the installed client.

```sh
export REXY_MACOS_SANDBOX_DIR="$PWD/target/debug/rexy-macos-sandbox"
rexy-server --sandbox-check
```

Keep that variable set when you open your project. Restart any [existing workspace server](#shared-workspace-servers) to apply the new setting. A guest installed in `~/.local/bin` is outside the versioned download directory. The server [looks beside its own executable](../terminal/rexy-server/src/sandbox/macos.rs) unless you specify a path.

The standard guest supplies Bash, GCC, Python 3, and system utilities. Python projects can use a `cli_status` rule such as `python3 -m unittest` without the host interpreter. It has its own `PATH` and cannot use mise, Rustup, or Cargo from the host. A ready sandbox confirms that the guest can start commands. Check required tools inside the guest before relying on a build. On a host configured with mise, run the Rexy quality gate with `mise exec -- make check build doctor`.

On macOS, the workspace opens while Rexy checks its guests. You can read history, write prompts, and use workspace reads during that check. A command that needs a guest waits for it to become ready. Press F1 to see the standard and Rust guest status.

Rexy keeps each staged workspace and its temporary VM files in a private directory under `$TMPDIR/rexy-stage-v1-<uid>`. The server removes the files when the work ends. If a server stops abruptly, the next sandbox allocation in the same temporary directory removes abandoned files. Each active run holds a directory lock so another server can safely skip it. Recovery leaves installed guest images, the development build cache and older standalone temporary directories alone.

### Development guest on macOS

Build the optional development guest from the Rexy checkout. The local Docker builder fetches the pinned Rust, mise and Go releases (Go 1.27.3, pinned with official Linux archive checksums) and the dependencies in `Cargo.lock`. The guest uses Clang 14 to build Rexy’s bundled Bend checker. The builder checks the lockfile offline and keeps the compressed Cargo packages. Each guest unpacks the sources it needs into a temporary filesystem limited to 256 MiB. Rebuild and install the development guest after a toolchain or lockfile change. If an offline test reports a missing crate, check that the installed guest was built from the current lockfile.

```sh
mise exec -- make macos-sandbox macos-dev-sandbox
mise exec -- make install MACOS_SANDBOX=development
rexy
```

The development option installs both built guests next to the source-built server. A plain `make install` keeps existing guests and reports when the built and installed development guest identities differ. Rexy selects the installed development guest and creates a private cache in its user state directory. `mise exec -- make tui` can reuse the installed guests for the checkout build. If the development guest check fails, the standard guest can still run new commands with its own tools. For a downloaded client, set both guest directory variables to point to matching builds. The following example runs from the source checkout using the installed executables.

```sh
mise exec -- make macos-sandbox macos-dev-sandbox
install -d -m 700 "$HOME/.cache/rexy/macos-dev"
export REXY_MACOS_SANDBOX_DIR="$PWD/target/debug/rexy-macos-sandbox"
export REXY_MACOS_DEV_SANDBOX_DIR="$PWD/target/debug/rexy-macos-dev-sandbox"
export REXY_MACOS_DEV_CACHE_DIR="$HOME/.cache/rexy/macos-dev"
rexy-server --sandbox-check
rexy --workspace "$PWD" --state-dir "$HOME/.local/state/rexy-dev"
```

Keep both guest directories available. Use a fresh or restarted server for the new environment settings. For example, the development guest can run `mise exec -- cargo test --locked -p rexy-tui`. The guest has no network device that connects to the host or the internet. New development images enable only private VM loopback and support local TCP tests, including `mise run test` and Go race tests, using the provisioned Go version. The guest receives a read-only workspace snapshot. Each invocation starts a separate VM, so a local test must start its listener and client in the same command. Its private build disk has a 4 GiB limit and reuses Cargo and Go build outputs for the same workspace, source snapshot, and guest identity. A changed snapshot or interrupted run starts with a clean build disk. A command with an approved external input uses a disposable disk. Isolated commands requested for explicit review use the standard guest. Bundled task probes use a fresh disk for each probe. Use `verification=true` and `preview=false` to run a local TCP test on that same isolated image without granting networking to the host command. Older pinned Rust-only images remain supported, but lack Go and private loopback. Rexy describes the bundled guest toolchain profile immediately and reports the development tools detected by its existing readiness check. The bundled images do not provision .NET or Node.js. A host SDK is not proof of its availability in the guest. New guest builds get a different image digest; an old task is never silently evaluated using the new image.

On Windows, run `powershell -NoProfile -File ./scripts/build-windows-sandbox.ps1` from a Visual Studio developer shell with the Windows SDK. The script places `launcher.exe` under `target/debug/rexy-windows-sandbox`. Set `REXY_WINDOWS_SANDBOX_DIR` to use a different build location. Rexy checks the AppContainer with a temporary project and a host loopback listener before it offers command execution. The launcher grants read and execute access to the staged project and write access to private scratch. It creates a profile with zero network capabilities and uses a Job Object to control the process tree.

On Windows, use a bare executable name for a program in the Windows system directory. To run a staged executable, use a path such as `./tools/check.exe` relative to the command directory. Put any required development tools and dependencies in the staging scope before requesting approval. A script can run through a permitted interpreter.

Run the sandbox checks without an API key. On Windows, use `.\target\debug\rexy-server.exe --sandbox-check` from the checkout. On macOS and Linux, use the installed server.

```sh
rexy-server --sandbox-check
```

The check uses a temporary project and a local test listener. It checks access to the staged copy, denial of host file and network access, cleanup of detached children, and execution time and output bounds. The Linux and macOS checks also exercise a C build when a compiler is available. The Windows check also cancels a running command after its detached child starts. The command returns a failing exit status when qualification fails.

On installed Windows, run `powershell -NoProfile -File ./scripts/check-windows-sandbox.ps1` from a Visual Studio developer shell. It builds Rexy and the launcher, requires the native sandbox check to pass, and runs the command approval, detached broker, and terminal client tests in offline mode.

## Workspace modes

New sessions start in **Work**. The mode belongs to the session and remains selected after reopening. Use `/mode` or **Switch mode** in the palette to choose a mode. Shift+Tab still cycles Work → Read-only → Plan → Work.

- **Work** applies ordinary workspace edits and evaluates commands before running them. It verifies checkable work when you turn on `/verify-task`.
- **Read-only** provides protected-path-filtered workspace inspection without commands, edits, external file access or task verification.
- **Plan** uses the same read-only boundary but investigates and proposes implementation steps for the operator to review. It does not execute the plan.

Only the operator changes the mode. Finish or pause the current turn and settle approved commands before switching into a restricted mode. Pending reviews remain saved; they cannot be approved in Read-only or Plan. After reviewing a plan, switch to Work and ask Rexy to implement it.

To remap the default shortcut in `ui.lua`:

```lua
keymaps = { ["Shift+Tab"] = false, ["Alt+m"] = "mode" }
```

Long diffs show a partial preview. Click the **Applied edit** header to inspect the whole patch, or press Alt+D for the last visible edit. Press Esc to return to the transcript.

Ask for a preview to stage a diff. Open **Review diff** or use F3 to find a staged edit. An edit that was pending before an upgrade still needs approval.

When Rexy requests access outside the workspace, check the operation and exact target. Select **Allow once** or **Deny** and press Enter. Use F7 to reopen the full review. Supported commands can receive a read-only copy of an approved input at `/workspace/.rexy-input`. Commands on a staged copy start with network access off. [Host commands](#host-commands-and-permissions) use a separate policy. On Linux, a qualified HTTPS relay can grant one command GET access to an approved host and port. The command uses `curl --unix-socket /tmp/rexy-https.sock http://localhost/PATH`. Linux commands can also declare text files to publish on success. Mac and Windows commands have a read-only project snapshot and private scratch.

## Project checks

Declare named validation commands in the trusted project's `.rexy/config.lua` and start Rexy with `--workspace-config`. Each check gives an exact argument list and an optional workspace-relative directory.

```lua
return {
    checks = {
        ["tui-tests"] = {
            argv = {"mise", "exec", "--", "cargo", "test", "--locked", "-p", "rexy-tui"},
        },
    },
}
```

Rexy can call `workspace.command` with `check = "tui-tests"` and `preview = false` when the configured sandbox has the required tools. On macOS this example requires the Rust development guest. The TUI shows when checks are unavailable. Press F1 for the sandbox reason.

A reviewed command can set `preview = true` and `resume = true`. After the command settles, Rexy can continue from its saved outcome, including after a server restart. `workspace.command_result` returns the command state, snapshot, exit code, and saved output. Each stream in the default result shows up to 8 KiB, keeping its start and end with a marker for the omitted bytes. For more output, pass `stream` and the returned byte `offset` for that stream; each page is up to 16 KiB. Cargo compiler diagnostics are included when the check emits Cargo JSON. A check applies to the recorded snapshot.

## Host commands and permissions

By default, host commands run inside Seatbelt on macOS and Bubblewrap on Linux. A second sandbox can fail to start inside the first one. For a test that must start its own sandbox, see [One command outside the sandbox](#one-command-outside-the-sandbox). Ordinary host commands omit environment variables whose names contain `KEY`, `SECRET`, `TOKEN` or `PASSWORD`, regardless of case. An empty lookup inside a command cannot tell you whether the variable is set outside Rexy.

Open `/permissions` and use ↑ or ↓ to select a profile. Press Enter to apply it. The active label shows the saved profile. Press Esc to go back without applying a pending selection. Use PgUp and PgDn to scroll through rules, services and saved grants. You can also type `/permissions ` and press Tab to complete a profile name. The profile belongs to the session. Work, Read-only and Plan remain separate. Only Work can start or approve commands.

| Command | Behavior in Work |
| --- | --- |
| `/permissions restricted` | Run ordinary commands offline. Review unclassified commands. Disable extra access requests, named services and session or tool grants. |
| `/permissions standard` | Run eligible commands offline under host confinement. Request approval for network access. New sessions use this profile. |
| `/permissions trusted` | Run eligible commands, including inspected shell scripts, with the configured network setting. Use explicitly trusted CLI configurations on request. |

You can change profiles while commands wait for approval. A switch leaves each pending request in place with its original scope. It cannot run, reject or expand the request. Restricted blocks earlier requests for host network access, account access and session grants. Use F2 to review pending requests and X to withdraw one. Press F2 again to return. Finish or pause an active turn and let approved or running commands settle before switching. A session saved before profiles existed opens in Restricted. A fork starts without session grants and drops Trusted to Standard. A more permissive profile cannot enable commands in Plan or Read-only, undo a deny rule or enable a disabled host backend.

In Standard and Trusted, Rexy can run an unfamiliar command such as `./project-tool check` without a rule for that tool. With the default reviewer, both profiles can also run `cargo fmt --all`, `make check`, `pnpm run dev`, inline scripts such as `python3 -c 'print(1)'` and `node -p process.version`, and supported direct local Git writes. Restricted asks you to review inline scripts. An explicit ask or deny rule still applies in every profile. These commands can execute project code and modify the live workspace. Choose Restricted for an unfamiliar project. Use `permissions.host = false` for isolated copies only.

The operator network setting defaults to `true`. In Trusted, ordinary commands and their children can then contact any destination. Restricted and Standard run ordinary commands offline even with an allow rule. Remote Git writes require review. Set `permissions.network = false` to block host network requests and named services in all profiles. Set `permissions.network = "services"` to keep ordinary commands offline and allow reviewed requests to [named services](#named-services) only. Offline host commands can still use local Unix sockets.

Set `permissions.reviewer` in your user `init.lua` to change how Rexy handles unclassified commands. The default `"profile"` follows the selected profile. Use `"manual"` to ask the operator or `"automatic"` to request independent model review in all profiles. A missing or uncertain reviewer sends the request to the operator. Existing explicit grants and allow rules still apply.

### Additional access

When a command needs a resource, Rexy can request access for that invocation. Check the full command, directory and policy in F2. Deny rules always apply.

| Request | Scope |
| --- | --- |
| `access = "loopback"` on macOS | TCP connections on this computer, including local services. Standard asks once per invocation. Trusted can run eligible requests directly with only local TCP access. |
| `access = "network"` | Any destination for this command and its children. Standard requires approval. Trusted can run eligible requests directly. A saved login needs a separate grant. |
| `external_input` | An approved read-only copy of an external file or directory in the isolated guest. |
| `https_origin` on supported Linux hosts | An approved HTTPS origin through the existing isolated relay. |

### One command outside the sandbox

In Work mode, `workspace.command` can request `sandbox_permissions = "require_escalated"` with a one-line `justification` of up to 512 UTF-8 bytes. Use this only when a narrower permission cannot do the job. A failed command does not retry automatically. Check for partial changes before another attempt.

**This gives the command and its children your account's file and network access.** They can read credential files, change files outside the workspace and modify Git metadata. Rexy still filters secret environment variables and removes `SSH_AUTH_SOCK`. It saves output and shares it with the model.

Review the policy, directory, arguments and reason in F2. Press A to approve once or R to reject. An ordinary approval, allow rule or saved grant cannot remove confinement. The approval covers the invocation in the live workspace. It does not freeze files that the command loads.

Restricted, disabled host commands, disabled network access and services-only network access block escalation. The command must run in the foreground. It cannot combine escalation with a named check, verification, staged inputs, published outputs, a direct Git write, a service, `user_config` or `access`.

By default, Standard and Trusted both ask you. To let the independent reviewer decide eligible requests in Trusted, set `permissions.reviewer = "automatic_with_escalation"` in your user configuration. This also enables ordinary automatic review. A workspace cannot select this setting. Explicit previews, ask rules and fixed risks still require your decision. A deny rule blocks the request. An uncertain or unavailable review returns the request to you.

### User configuration for a command

In Standard and Trusted, an installed CLI can request access to its own configuration. Access is read-only by default. Rexy runs the original command and arguments under host confinement. It keeps the network off for this request unless you request network access too.

| Command | Requested access |
| --- | --- |
| `! --user-config docker context show` | Read the Docker configuration offline. |
| `! --user-config --network gh auth status --hostname github.com` | Read the GitHub CLI configuration and use the network. |
| `! --network curl -I https://example.com` | Use the network without a configuration grant. |

The agent uses `user_config: true` on `workspace.command`. It can add `access: "network"` to the same request. The network setting limits network requests. Eligible direct foreground programs can receive multiline text as one argument. Rexy rejects literal newlines in shell and interpreter commands such as `bash -c` and `python3 -c` before execution. Use a single line or run a workspace script by path. The usual permission checks still apply. F2 displays the arguments as JSON, with escaped line breaks.

Review the resolved executable, directory, arguments and network scope in F2. Approve with A or reject with R. When F2 offers S, you can remember that exact invocation for this session. All arguments must match.

When F2 offers P, press it to review a session prefix. For example, `gh run view *` covers different run IDs and flags. It cannot cover `gh api` or `gh pr edit`. Press Enter to approve the displayed command and remember the prefix. Esc cancels the choice. Rexy only offers a prefix for an eligible program followed by two plain command words. **The remaining arguments can select other accounts, repositories, files or remote actions.** Use A or S when those arguments matter.

Both session choices require the same executable, working directory, configuration directory and network scope. A change to the executable or replacement of the directory invalidates the grant. An ordinary allow rule cannot grant configuration access. Restricted disables it. An earlier network-only request cannot acquire a configuration grant. Withdraw it with X and request the command again.

In Trusted, press T in F2 to review workspace trust for an eligible CLI. Press Enter to approve the displayed command and remember the tool. Press Esc to go back. Switching to Trusted while a command waits can make T available. The switch itself leaves the command pending.

Workspace trust covers **other subcommands, arguments and working directories** in this workspace, including future Trusted sessions. Rexy checks the installed executable, read-only configuration directory and network scope each time. For example, after approving `gh run view` with T, `gh api` can read logs with the same access. A recognized remote change such as `gh pr edit` still asks. Flags or project code can cause side effects that Rexy cannot identify. Choose S or P for a narrower grant.

An explicit GET or HEAD method on an API command or `curl` follows the same rules as an implicit read. For example, `gh api --method GET PATH` can reuse the same tool grant as `gh api PATH`. Other methods, repeated or missing method values, and recognized request bodies and uploads still require review. The method alone cannot grant network or configuration access.

Open `/permissions` to see saved grants. Use `/permissions untrust gh` to remove workspace trust for that program in all network scopes. Use `/permissions clear` for session grants. Each command leaves the other scopes intact. Remove user grants in your `init.lua`.

**Review the command and its output risk.** The CLI and its child processes can use the saved login, run project code and modify the workspace. With network access they can contact any destination. Rexy saves command output and can share it with the model. Reject requests that print credentials. Use a named service when you need a fixed destination and filtered results.

Rexy checks `~/.config/PROGRAM` first and then `~/.PROGRAM`. It accepts an existing directory outside the workspace without symlinks. It finds installed executables in `/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin` and `~/.local/bin`. It checks the reviewed targets again before execution. The agent cannot supply paths or environment variable names for this grant. Shell wrappers, background tasks, verification runs and Git writes cannot use it. The command starts with a minimal environment. Rexy sets `XDG_CACHE_HOME` to a private cache for that invocation. Tools that honor this setting can write cache files without write access to your home directory. Rexy removes the cache when the command ends.

#### Configure an installed tool

Use `permissions.tools` in your own `init.lua` for a custom installation, a configuration directory, a token, or a writable copy. The workspace cannot set these options. Use the actual program name as the table key. Omit settings you do not need.

```lua
return {
  permissions = {
    tools = {
      example = {
        executable = "/opt/example/bin/example",
        directory = "/Users/me/Library/Application Support/example",
        config_env = "EXAMPLE_CONFIG_DIR",
        writable_copy = true,
      },
      another = { token_env = "ANOTHER_TOKEN" },
      reports = { trust = "offline" },
    },
  },
}
```

For all workspaces, `trust = "offline"` permits read-only configuration requests without the network. `trust = "network"` permits requests with explicit network access. Each setting matches only that scope and requires Trusted. The operator selects an installed program by name. A replacement installation can use the user setting. Token variables and writable copies cannot have persistent trust.

Use absolute paths. Set `directory` and `config_env` together. The CLI must accept the directory through that variable. Its name must end in `_DIR`, `_HOME` or `_CONFIG`. With `writable_copy`, the CLI can update a temporary copy. Rexy discards the changes after the command. The source must have at most 256 entries and 8 MiB of data, with no links or special files. Renew persistent logins outside Rexy.

Use only the name of a `*_TOKEN` or `*_API_KEY` variable in the server environment. A token request without a directory uses a temporary home. The CLI and its children receive the value. Rexy replaces exact occurrences in saved output with `[redacted]`. Partial or transformed values can still appear. Token requests, writable copies, multiline arguments and explicit ask rules require a new decision each time.

### Named services

For a specific remote operation, configure a named service in your user `init.lua`. This example permits Rexy to request a POST to one repository's pull request endpoint. Every request needs a separate review. Inspect the JSON body, including the draft flag, branch names and text. A service name does not constrain the JSON body.

```lua
return {
  permissions = {
    services = {
      pulls = {
        method = "POST",
        url = "https://api.github.com/repos/OWNER/REPOSITORY/pulls",
        token_env = "REXY_GITHUB_TOKEN",
        fields = { "html_url", "number", "draft" },
      },
    },
  },
}
```

Replace the owner and repository. Supply a narrowly scoped token in the server environment and restart the server to load the settings. Keep the token out of command arguments and project files. Named services do not import a CLI login. A workspace cannot register a service.

The command tool accepts `["rexy-service", "pulls", "{\"title\":\"Fix pagination\",\"head\":\"fix/page\",\"base\":\"main\",\"draft\":true}"]`. For GET, omit the body. The server sends the request to the fixed HTTPS URL. It does not launch a program or follow redirects. An optional `*_TOKEN` variable supplies a bearer token. Only the HTTP status or selected scalar JSON fields return to the session. Use public result fields. If the remote outcome is unknown, check remote state before requesting another operation.

Rexy reports possible missing tools, network errors, access errors and authentication failures as diagnostic hints. They cannot authorize a retry. The host inventory lists executable candidates on PATH. It does not establish a working installation or account access. A check in the verification guest stays in that guest. A separate host run cannot replace evidence from the verifier.

On macOS with Seatbelt and on Linux with Bubblewrap, an eligible [host command](#where-commands-run) runs in Work mode on your machine in the real workspace, with your installed tools and `PATH`. Under [default confinement](#host-commands-and-permissions), the command can write only the workspace and temporary directories. `.git` stays read-only except for [direct Git writes](#make-git-changes). Rexy masks known credential paths such as `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/.config/gh`, `~/.kube`, `~/.netrc` and configured tool directories. Before launch, Rexy also masks existing regular files with protected names such as `.env` and `credentials.json` in the workspace root and the working directory. This check does not scan every subdirectory or cover files created later. Host commands can still read other files outside the workspace. It removes environment variables whose names contain `KEY`, `SECRET`, `TOKEN`, or `PASSWORD`. A command runs for at most 10 minutes. When a stream produces more than 256 KiB, Rexy keeps the most recent output.

For a running host command, `workspace.command_result` returns the available output and a `timing` object with `elapsed_ms`, `timeout_ms` and `no_output_ms`. Elapsed time starts when the server claims the command. After 60 seconds without new visible output, `quiet` becomes true. A quiet command can still be working. Rexy keeps the original timeout and does not retry the command. When Rexy supplies a configured token, it withholds partial output until it can redact the result.

An automatic foreground command requested by the model with `preview = false` can return a running result after 60 seconds of silence. This applies only to commands eligible for background execution. The same process continues. The model can inspect its output and do independent work, and the original pause and deadline checks still apply. A command approved by the operator stays in the foreground and can send one `command_quiet` notice. The final `command_completion` follows separately. Setting `resume = false` disables both wake-ups.

### Background commands

A host command can set `background = true` with `preview = false` to start a long-running command, such as a development server, a watcher, or a slow test run. The command follows the same permission rules, independent review, and Seatbelt or Bubblewrap confinement as any host command. If a rule or review lets it run now, the call returns at once with the command id and `state = running`. A command that needs your approval waits for it as usual and starts after you approve.

`workspace.command_result` with the id returns the current state and the output so far, paged as for any command; Rexy saves the latest output about every half second while the command runs. `workspace.command_stop` with the id records a stop request for a running background command of the same session and terminates the command with its whole process group. The command ends as `cancelled`, and its output stays readable. When the command settles, Rexy wakes the session with a `command_completion` finding, as it does after a review.

Background commands keep the 10 minute host limit; the configuration has no longer limit. They are available only for host commands. They cannot be combined with escalation, `preview = true`, `edit_id`, `verification`, `outputs`, `external_input`, `https_origin`, or `resume = false`, and the isolated sandbox and macOS guest do not run them. When the server shuts down, Rexy stops each running background command and records it as `interrupted`. If the server was killed instead, the next server start records any command that was still running as `interrupted`, never as `succeeded`, and then wakes the session. A command that outlived a killed server may still be running on your machine.

### Permission rules

The server evaluates its embedded [Cedar policies](../terminal/rexy-server/src/commands/profile/command.cedar) locally. Use the existing Lua settings to customize the rules. A repository cannot supply executable Cedar policies. If the policy or its inputs fail validation, Rexy blocks the command.

Rexy applies these checks before it runs a host command.

1. A deny rule that matches any part of the command refuses it.
2. An ask rule that matches any part makes it wait for approval.
3. High-risk commands wait for approval even when an allow rule matches. Examples include `sudo`, `rm -r`, `git push`, Git commands that discard work, a download piped into a shell, `dd`, `eval`, unrecognized `xargs` targets, `find -exec`, redirects outside the workspace, and other credential access. Direct protected file arguments are refused before review.
4. Read-only commands such as `ls`, `cat`, `rg`, `git status`, and `git diff` run without a rule. The exact inventory queries `mise --version`, `dotnet --list-sdks`, `dotnet --list-runtimes`, and `go version` also run without a rule. The profile and permission rules apply to other invocations of mise and dotnet.
5. An allow rule covers matching ordinary commands. Inline code, local configuration flags and update dry runs depend on the profile. They cannot acquire a reusable grant. Allow rules alone cannot grant access to the network or a saved login.
6. An exact session grant can authorize a matching foreground host command offline. Explicit previews still ask. For other eligible commands, the profile and reviewer setting determine whether Rexy runs the command or requests review.
7. When the policy selects independent review, Rexy uses the session's configured connection. The reviewer receives the exact command, working directory and bounded conversation context; it cannot run tools. A positive decision authorizes one invocation. Network access stays disabled except for [explicit escalation](#one-command-outside-the-sandbox). A refusal does not run the command. An uncertain, unavailable, or invalid review falls back to human approval. Explicit ask and deny rules, fixed risks, protected path restrictions and explicit previews never become automatically approved by the reviewer.

Rexy splits `bash -c` scripts at `&&`, `||`, `;`, and `|`, and looks through `env`, `timeout`, `nice`, and `nohup`. It checks both mise and an explicitly forwarded command in `mise exec -- COMMAND`. Standard and Trusted can run a single read printed by `echo`, such as `echo $(pwd)`, when the command has literal arguments and there are no ask or deny patterns.

With the default reviewer and no ask or deny patterns, Trusted can run additional commands under host confinement.

- A single-line `bash -c` or `sh -c` script with substitutions, conditions or loops when Rexy can inspect all branches. For example, `test -z "$(gofmt -l file.go)" && go test ./...` checks formatting before testing.
- A successful `command -v` lookup followed by a file listing or help and version checks of the same program, such as `p=$(command -v git) && "$p" --version`.
- A file list passed to `xargs gofmt` or `xargs -0 gofmt` with optional `-l`, `-w`, `-s` or `-d` flags.

These commands run with the configured network setting. They cannot acquire a reusable grant. Standard and Restricted still request review. A computed output path, a dynamically selected program that Rexy cannot identify, unsupported syntax or a risky command in any branch still requires review. Use direct arguments where possible. To stage files, list the specific paths after `git add --`. Wildcard staging still requires approval.

Deny and ask rules also match a program written with a path, so `curl *` matches `/usr/bin/curl`, and Git rules ignore options such as `-C dir`. Allow rules match only the program as written, so `cargo *` does not match `./cargo`.

Configure host commands in `init.lua`:

```lua
return {
  permissions = {
    network = true, -- true, false or "services"
    reviewer = "profile", -- "profile", "manual" or "automatic"
    commands = {
      allow = { "cargo test *", "cargo build *", "npm run test:*" },
      ask = { "npm publish *" },
      deny = { "git push *" },
    },
  },
}
```

A rule is a list of words. `*` as a word matches any remaining arguments, including none, so `git push *` also matches `git push`. Inside a word, `*` matches any text, so `test:*` matches `test:unit`.

A workspace's `.rexy/config.lua` can add `ask` and `deny` rules and set `network = false` or `host = false`. It cannot add `allow` rules or turn the network or host commands on, so a cloned repository cannot approve its own commands. Set `host = false` in `init.lua` to keep every command in the native sandbox. Requests that review a pending edit, publish outputs, mount an external input, or use an HTTPS grant always use the native sandbox.

Ordinary network-enabled host commands use private Cargo, Go module and pnpm caches. The command and its children share the caches until the command ends. Later commands may need to download the same dependencies again. Offline host commands and commands with an explicit `--offline` or `--frozen` argument keep their existing dependency paths. The verification guest uses its own caches.

Ordinary host commands use disposable directories for mise, the Go build cache, GitHub CLI configuration, npm, pip, uv, .NET CLI state and the NuGet HTTP cache. Rexy removes `SSH_AUTH_SOCK` from the ordinary command environment. The private GitHub CLI configuration lets version checks run without opening the operator's configuration. Each command can read the operator’s existing mise trust and ignore records. The confinement rules protect those records from writes. Rexy disables mise auto-install and Go automatic toolchain downloads in these confined commands. For a direct command whose first PATH entry is a mise shim, Rexy can use the next system installation if a confined query confirms that no version is selected. An uncertain result leaves the shim in place. Go uses its own checks. It advertises a bounded inventory of observed mise Go installations, including missing or incomplete ones, separate from guest inventory. For analyzable bare Go and mise run/exec commands with a configured Go, a confined safe-mode probe validates the selected executable and standard-library layout before execution. An incomplete or unresolved installation produces a host prerequisite diagnostic instead of running a different Go. Safe mode is for inspection only; actual mise tasks still follow the project trust policy. The inventory is an observation for the broker lifetime; the selected toolchain is checked again before each applicable command. They can use already installed tools without writing the operator's shared state or caches. Rexy does not change mise's project trust policy or grant permission to install tools. These directories are removed when the command stops. On macOS, automatically reviewed host commands cannot open TCP sockets, including loopback sockets. Use the provisioned independent development guest for private TCP tests or request one-time host loopback access.

The independent task verifier uses a filtered snapshot and its own toolchain. A successful host command does not establish that the same tool exists in the verifier. The model can set `verification=true` and `preview=false` on `workspace.command` to test a command in the verifier environment before proposing a task rule. This option cannot publish files, request external inputs or network access, or override operator permission rules. When a preflight needs operator approval, F2 shows the isolated check. A changed workspace invalidates approval. An explicit denial still blocks execution. On macOS, development guest preflights keep up to 32 KiB in total. Each stream gets half of that space and can use any space left by the other stream. A marker indicates when Rexy omitted earlier output. The command retains its exit status. A preflight does not constitute a verification verdict.

When a host command waits, its review in F2 shows why Rexy asks and the allow rules it suggests, such as `cargo build *`. Press A to approve once, or W to approve and save the suggested rules for this workspace so matching commands run without asking. Rexy does not suggest broad rules for shells, interpreters, or mise command forwarding. A reviewer decision does not save an allow rule. High-risk commands still ask. Enter `/permissions` to see where commands run, the network setting, your configured rules, and the rules saved here. `/permissions forget cargo build *` removes a saved rule.

An ordinary host command or isolated preflight that needs approval resumes the same session when it settles, unless the request sets `resume = false`. The agent can read the saved outcome after approval, rejection, or failure. Explicit previews still require `resume = true` to resume the session. Approving a host command covers that exact command under the current policy. Changing `network` changes the policy, so earlier pending approvals report **stale** and need a new request.

When a blocking approval is the latest result, Rexy ends the current run and waits for the command outcome before requesting another model response. The pending request remains visible in F2. An explicit preview or background request can still leave the model working. Rexy discards a late approval reply if the command decision has already arrived.

An earlier host request or a review without automatic resumption appears as optional while the worker is idle. Press F2 to review it. Rexy can withdraw a superseded pending request with `workspace.command_stop`. Withdrawal records cancellation without launching the command or waking the session.

## Command approvals

Read the directory, arguments and execution policy. Select **Allow once**, **Details** or **Reject** and press Enter. To return to a pending command, press F2, select it and press Enter. A host review shows whether the command can write to your workspace and use the network. A review of a staged copy includes the snapshot digest.

![Review of cargo test counts_partial_pages with workspace writes allowed and network access off](screenshots/rexy-command.png)

Press A to approve once or R to reject. Press X to withdraw a pending request without resuming the session, or to cancel an approved or running command. When S is offered, it approves the displayed invocation and remembers the exact arguments and directory for reuse in this session. Ordinary commands repeat offline. For a user configuration request, S also remembers the displayed configuration and network scope. P offers a separate confirmation for a displayed command prefix when available. Both grants survive reopening. T offers [workspace trust](#user-configuration-for-a-command) in Trusted. Use `/permissions clear` to revoke session grants. Explicit ask and deny rules take precedence. When W is available, check the suggested rule first. In this example, `cargo test *` covers more commands than the single test shown.

An ordinary approval permits one execution. A sandboxed command runs against the reviewed snapshot; if workspace contents change before launch, the request reports **Workspace changed**. A request that was pending when the server stopped is available on restart. An interrupted execution needs a new request.

Sandboxed commands can write to private scratch space and read the staged project. Host commands run in the live workspace under the policy shown in the review. Open a completed request to see its exit code and output. The agent can read the saved outcome when asked about the command.

To try the approval flow with the offline provider, enter this in the Rexy prompt.

```text
:run ["/usr/bin/printf","%s","two words"]
```

### Tool call hooks

A `hooks.tool_call` function in `init.lua` or `.rexy/config.lua` sees every tool call before it runs and can refuse it. It receives `{ tool = name, arguments = table }` and returns `nil` or `"allow"` to continue, `"deny"` to refuse, or `"review"` to refuse a command that would run without approval. Review leaves commands that already go through approval unchanged and refuses any other tool.

```lua
return {
  hooks = {
    tool_call = function(call)
      if call.tool == "workspace.read" and call.arguments.path:match("^secrets/") then
        return "deny"
      end
      if call.tool == "workspace.command" then
        return "review"
      end
    end,
  },
}
```

Hooks can only narrow what Rexy already allows; they cannot approve a command, grant access, or change arguments. A refused call is saved as a failed tool outcome with `operator_policy_denied` or `operator_review_required`, so the model sees the refusal and the history keeps it. Each hook runs in a fresh `rexy-lua-runner` process with no capabilities and a 2-second deadline. A hook error, timeout, or other return value refuses the call with `operator_policy_unavailable`. When both configuration files define a hook, each one runs and any refusal applies.

Try a hook before relying on it. `rexy hooks check --tool workspace.read --arguments '{"path": "secrets/key"}'` runs each configured hook on that call and prints each file's decision, the resulting refusal code, and the full Lua error when a hook fails. It reads the same files as the server: add `--config FILE` for another `init.lua` and `--workspace-config` to include `.rexy/config.lua`. Hook functions do not reach settings: the rest of the file still produces the settings table.

## Reviewed edits

Each review covers one UTF-8 file in an existing directory. Rexy can propose a creation, replacement, or deletion. Press F3, select the request, and press Enter to see the diff. Press A to apply or R to reject. If someone changes the starting file before approval, the state becomes **File changed** and Rexy leaves that version in place.

For a change within an existing file, Rexy reads the relevant excerpt and uses `workspace.replace`. The proposal includes the file revision, the exact text to find, and the replacement. The text must match once. The old and new text together can be up to 16 KiB, and each file version can be up to 256 KiB. To change several places in one file, pass an `edits` array of up to 32 `{expected_text, replacement}` entries instead of a single `expected_text` and `replacement`. Rexy applies the entries in order to one file against the given revision, and each `expected_text` must match exactly once in the text left by the earlier entries. The 16 KiB limit covers all entries together. If any entry fails, the call fails as a whole, changes nothing, and names the entry index in its error, such as `edit_text_ambiguous_entry_2`. The entries go through the same preview and review as a single replacement and record one edit. The server builds the diff locally. Whole-file proposals through `workspace.edit` can be up to 16 KiB. New files can be in new parent directories. Rexy creates the directories only when it applies an authorized edit; a preview does not change the workspace.

When the native sandbox is ready, a command request can include the edit ID. The command runs after its own approval and sees the proposed change in the private workspace copy. The edit view shows the linked command's status. Open the command in F2 to see its exit code and output.

To try the flow with the offline provider, enter a proposal and then request a test with the displayed edit ID.

```text
:edit {"path":"sample.txt","content":"proposed"}
:run-edit 1 ["/usr/bin/cat","sample.txt"]
```

## Verify workspace files

The optional workspace file contract requires a [source checkout](../README.md#build-from-source), Bend 2.0.40 and Python 3 on macOS or Linux. Run the setup script from the checkout. Start the installed client in the project you want to check. Choose a new registry directory that the workspace cannot modify. Supply your approval reference for the contract revision.

```sh
bash scripts/setup-file-verification.sh /absolute/path/to/registry approval-reference
cd /path/to/your/project
REXY_GOAL_REGISTRY=/absolute/path/to/registry rexy
```

Press Ctrl+P and select **Verify workspace file**. Enter the workspace-relative path, press Enter, then type or paste the expected UTF-8 text. The direct command also accepts JSON. Include any expected trailing newline.

```text
/verify-file {"path":"notes.txt","expected":"Approved\n"}
```

Use **File checks** in Ctrl+P or run `/goals` to refresh. Use `/goals ID` to look up a specific check after reopening its session. Run `/verify-file status` to check if the server can accept a file check.

Rexy reads the file within the workspace and compares its SHA-256 digest with that of the expected text. This check uses no model calls. A match passes, a mismatch fails, and an unavailable or unstable observation requires review. The server stores the outcome against the exact approved contract and checker digests.

## Verify work automatically

On macOS and Linux, Rexy makes task verification available for sessions with a configured model provider and runs it when you request it with `/verify-task on` or set a gate. A separate model request reviews the proposed rules with the bundled review instructions. The task checker uses a Bend executable built from pinned compiler output. It checks observed file contents or CLI results against the qualified rules. Its laws in `contracts/workspace-task/LAWS.bend` hold for every observation: a complete observation passes exactly when each expected value equals its observed value, and an observation with a missing or unpaired value needs review. `PROOF.bend` proves them by induction. Keep the state directory outside the workspace.

The bundled reviewer receives the same versioned check format as the work model, recent user messages, and bounded prior assistant replies in conversation order. A user confirmation can authorize the scope proposed in an earlier reply, but the reply itself is context, not a rule source or a grant of authority. The latest request still authorizes the work. Rexy distinguishes a reviewer rejection for missing behavioral coverage or an unavailable probe from a genuine unresolved user decision. The TUI shows when Rexy reviews the checks and verifies the changes.

For a development task, a successful command with no test files is not a passing test suite. Run the agreed tests, static checks, and build before finishing, even if independent verification could not qualify a rule. For a local service, an independent check must observe requested runtime behavior rather than only its help output.

On macOS, if a development image is next to the standard image, new CLI tasks record its identity for verification. That guest uses fresh build storage and verifies its image bytes before each probe. A substitute image cannot verify an existing task.

To supply your own approved evaluator and registry, run the setup script from a [source checkout](../README.md#build-from-source) with Python 3. Use a new directory outside the project. Start the installed client in the project you want to check.

```sh
bash scripts/setup-task-verification.sh /absolute/path/to/task-registry approval-reference /absolute/path/to/evaluator
cd /path/to/your/project
REXY_TASK_REGISTRY=/absolute/path/to/task-registry rexy
```

Set `REXY_TASK_VERIFICATION=off` to disable the bundled verifier for a broker. An explicit task registry still selects its own approved contracts.

Run `/verify-task on`, then ask Rexy to change a file or fix a local command-line program. In normal Work mode with the bundled evaluator and verification on, Rexy starts useful implementation without a separate task-profile or rule-proposal turn. Before the first potential workspace mutation, the host captures a filtered baseline and starts independent acceptance planning from the authorized request and saved source references. The work model continues ordinary implementation and tests while the evaluator qualifies its own rules. Rexy checks the saved file or runs approved probes in a private workspace copy. Repository probes require a working native sandbox. Build commands must leave any products in private scratch, such as `/tmp` in the sandbox.

Each rule is an observable example of the requested result, such as a command and the exact output a user would see. Rules come in five kinds. **Command output** requires an exit code and exact stdout, and also exact stderr when the request specifies an error message. **Command patterns** requires an exit code and up to eight regular expressions that must each match stdout, for a request that states a property of the output, such as a line break between blocks, and leaves its formatting open. **Command status** requires only an exit code, for example that the existing test suite still passes. **File contains** requires up to eight exact fragments that the request asks to appear in a file of any readable size, such as a heading. **File text** requires the exact contents of a file up to 4 KiB. A status probe writes its output to private scratch and keeps the last 2 KiB as a diagnostic, so verbose test output stays within the sandbox output limit. The command kinds need the native sandbox. A proposal may leave out a rule's source, which then refers to the request, and a command rule's exit code, which then expects 0.

Every rule states its baseline: `fails` for the requested change, which is missing before the work starts, or `passes` for existing behavior that must keep working. Before Rexy accepts the rules, it runs them on the unchanged workspace or the pinned pre-change snapshot. Known inline Python and shell scripts are parsed in the isolated verifier before any build can mask a syntax error. A missing executable or invalid probe is an unavailable observation, not a failing application check. Identical failed build prerequisites on the same pinned baseline can be reused; actual behavior observations remain independent. A rule whose result differs from its baseline returns to the model with what Rexy observed, such as an import error from a test command. At least one rule must fail before the change, so verification can show that the work changed something.

The conversation shows the verdict below the reply, with the number of checks that passed when available. If the host cannot qualify a complete independent plan, the task shows **Unverified** with the reason. A malformed or contradictory private check permits one host-owned revision against the same baseline; it does not interrupt work with a proposal negotiation. The reply states that the result was not verified. Set `REXY_TASK_GATE=strict` for the broker to keep the synchronous model-proposal gate, where edits stay blocked until checks are accepted. Use `REXY_TASK_GATE=proposal` only to replay the earlier asynchronous model-proposal path. Explicit task registries retain their configured gate. The existing permission, mode and sandbox checks still control every tool call. If verification cannot establish the result, the task shows **Could not verify**. Click **Task details** on the task row to inspect that task. You can also open **Task details** in Ctrl+P or run `/task-result` for the latest request. Add a request number to open an earlier request. For an ordinary message without a verification report, the view shows the original prompt and its request number. The report shows the conditions, their source references, and the result of each attempt. Rexy can make up to two automatic repairs after the first verification attempt. In the proposal workflow, the evaluator may refine a worker-authored rule, for example replacing exact output with patterns. In normal Work, the host owns all acceptance probes and reports failed requirement families to the worker. A rule with a command or input of the evaluator's own stays private. The work brief retains model-authored public checks, and repair feedback identifies affected requirement families without private inputs.

In **Task details**, a **Planned** check belongs to work or a repair attempt in progress. **No observation** means a reported outcome has no saved comparison for that check. It is not a **Fail**, which means the observed value differed from what the check expected.

Press `e` in **Task details** to review edits linked to the request, even when verification is off. Use the arrow keys to select an edit, Enter to view its diff, and `n` for older entries when available. On an applied edit, `r` requests one reverse edit for review; it does not apply the reversal. Edits without a recorded link to the task are not included. This can happen when a new message steers unfinished work and Rexy cannot tell which request an edit belongs to. Press F3 to see session edits, including older edits without a recorded link. The task list is not a record of every filesystem change or a bulk undo.

### Task evaluator interface

The evaluator is a trusted Unix executable. Rexy runs the exact bytes pinned by the active task contract, with an empty environment and a private working directory. Use absolute interpreter paths. The evaluator reads one JSON object on standard input and writes one JSON object on standard output. Keep each envelope within 64 KiB. The input has `schema` set to 1, the user message's `source_sequence`, `sources` keyed by their saved sequence numbers, and the model's `proposed` rule array. Each rule has a short `condition`, its `source_sequence`, a `predicate`, and with the bundled policy a `baseline` of `fails` or `passes`.

- A `file_text` predicate supplies a relative `path` and exact `expected` text.
- A `file_contains` predicate supplies a relative `path` and a `fragments` array of exact text. With the bundled policy, each fragment must appear verbatim in the rule's source, either the user's message or a workspace read; otherwise admission returns `task_fragment_unsourced`.
- A `cli` predicate supplies `directory`, `argv`, `exit_code`, and exact `stdout`. It may include exact `stderr`, and a `build` argument array for a build that runs in the same sandbox invocation. When the rule compares `stderr`, build output goes to private scratch and appears only if the build fails. An optional `stdin` string is written to the command's standard input, so a rule can give input the way a user would without depending on a file the change creates.
- A `cli_status` predicate supplies `directory`, `argv`, and `exit_code`, with an optional `build` and `stdin`. Output is not compared.
- A `cli_matches` predicate supplies `directory`, `argv`, `exit_code`, and a `stdout_patterns` array of regular expressions, with an optional `build` and `stdin`. Each pattern must match somewhere in stdout. Use it when the request states a property of the output, such as a line break between blocks, and leaves the rest of the formatting open. Patterns use Rust `regex` syntax, which runs in linear time; a pattern that does not compile, or compiles to more than 256 KiB, is rejected at admission.

Return `{"accepted":false}` when intent or coverage is unclear. To accept, return `accepted: true`, the qualified `rules`, a `passing` array with one value per rule, and a `counterexamples` array of complete failing value arrays. Each rule must reject at least one counterexample. File values use `{"kind":"file","digest":"<lowercase SHA-256 of bytes>"}`. CLI values use `{"kind":"process","exit_code":0,"stdout":"<observed stdout>"}`, with `"stderr"` when the rule compares it. A `file_contains` value is `{"kind":"fragments","found":[true,false]}` with one entry per fragment. A `cli_status` value is `{"kind":"status","exit_code":0}`. A `cli_matches` value is `{"kind":"matches","exit_code":0,"matched":[true]}` with one entry per pattern; the bundled reviewer gives a process sample instead, and Rexy matches its stdout against the patterns. The evaluator supplies the control values. The task checker compares live collected values separately. For a regression, approve probes that exercise the requested behavior with varied inputs and reject a plausible broken implementation. Keep private probe inputs outside the model's work brief.

## Improve workspace instructions and skills

Rexy shows **Improvement suggested** above the input box when the same approved command exits with an error three times in a row in the same working directory. The workspace command history supplies the evidence. Detection uses no model calls and needs no evaluation setup. Successful executions break the sequence. Commands against staged edits, timeouts, and cancellations do not count as failed exits.

The local broker drafts guidance automatically for saved suggestions and starts a matched trial when an approved replay matches the recorded command, directory, exit code, and error signature. Press F6 to see the draft, trial, or reason the comparison needs review. Press D to dismiss the suggestion. **Improvements** in Ctrl+P shows saved comparisons and lets you activate or roll back guidance. Set `REXY_IMPROVEMENT_AUTOMATION=off` to start these jobs manually.

Improvement drafts use the session’s selected provider and model. The same selection runs comparisons by default. Set `REXY_EVALUATION_CONFIG` to an operator-managed Rexy Lua file to select a different provider or model for comparisons.

The built-in evaluation suite exercises two isolated command replays. Set `REXY_IMPROVEMENT_SUITE` to an absolute path to use an operator-managed suite. A linked suggestion requires an approved replay that matches the actual failure. File fixtures use the configured `REXY_GOAL_REGISTRY`. Keep the state directory, custom suites, and approved registry outside the workspace.

The suite defines a budget for each run and the initial and expected text of each fixture. The example expects an exact trailing newline.

```json
{
  "model_calls": 3,
  "tokens": 2000,
  "duration_ms": 15000,
  "cases": [{
    "name": "record note",
    "prompt": "Write Approved with a trailing newline into notes.txt.",
    "files": { "notes.txt": "Pending\n" },
    "expected": { "notes.txt": "Approved\n" }
  }]
}
```

1. Press Ctrl+P and select **Draft improvement**, or press Enter from a pending suggestion. Press R to refresh the draft.
2. Review the diff and press Enter to seal the exact draft. Press Enter again to preview the provider, fixture set, and budget. Start the comparison from that preview.
3. Open **Improvements** and press R to refresh the results. Scroll through the paired verdicts, costs, and evidence references. Press T to browse saved trials, then [ or ] to change trials. Press I to inspect the revision. For a running trial, press C to cancel.
4. Press A to activate the qualifying report for the current generation. Press B from **Improvements** to restore the previous revision. The same actions are available with `/improvements` and the saved IDs.

A fixture can set `completion_reply` to an exact final reply token advertised in its prompt. The report records whether the model used that token and shows when a claim conflicts with the grader. Fixtures without that convention report the claim as unobserved. Command replays can also cover independent or healthy cases. A replay linked to an observed suggestion must reproduce that suggestion's command, directory, exit code, and error signature.

Rexy sends trial prompts and disposable fixture contents to the selected provider. The checker keeps the expected contents separate. Each run can read its fixture and edit its declared file targets. It runs with an empty memory context and its own database. Promotion requires every candidate check to pass and at least one baseline failure to become a pass.

Rexy records the workspace instructions and skills as the initial baseline. Until the first activation, new sessions use the workspace configuration loaded at startup. After activation, new sessions use the approved revision. Use the improvement workflow to update that revision. Promotion and rollback apply to new sessions. Existing sessions keep their pinned revision. Changes to provider settings, plugins, and tool permissions use their existing configuration paths.

### Train a portable profile

In a local TUI session with a configured model, enter a task with a specific file outcome. For example, enter `/train Update a release handoff note so it contains the release version, owner, and next action`. Rexy generates two disposable cases. It uses one case to draft guidance and keeps the other case out of that draft request.

Rexy runs the original and revised guidance from identical starting files for each case. The report shows model and tool calls, token use, elapsed time, the completion-response grade, and the Bend verdict for the expected file contents. With no arguments, `/train` also shows the latest settled request’s actual elapsed time, first applied edit, first recorded failure and task verdict when available. An explicit improvement draft from that session includes the same recorded assessment. This is a read-only account of the trajectory, not an automatic quality grade or guidance promotion. If the failure belongs to a tool or environment, correct that responsibility rather than adding instructions. Use `/train` to find the run number, `/train review RUN` to reopen its report, or `/train cancel RUN` to stop it.

Use `/train export RUN DIRECTORY` to save a verified profile and its cases in a new directory. A profile is verified only when the candidate passes every check and fixes at least one baseline failure; otherwise export and `/train use` are refused. Copy that directory to another machine and enter `/train import DIRECTORY`. Rexy checks the bundle and repeats the cases using that machine's settings. Use `/train use RUN` with the local run number to open a new session with the verified profile. This leaves the workspace's approved guidance unchanged.

This mode checks exact text-file contents on macOS and Linux. It uses the checker supplied with Rexy. It requires a working model connection but no separate Bend installation. Case preparation, drafting, and replay can make model calls. The generated case files and prompts go to the configured provider.

### Inspect Git repositories

Ask Rexy about recent commits, working tree or staged changes, a specific commit, branches, or tags. The read-only tool is `workspace.git`. It uses local Git and can inspect a repository at or below the active workspace. A linked worktree needs its Git metadata inside that workspace. A diff can list changed files or show a patch for one visible file.

### Make Git changes

In Work mode, ask for a specific change. For example, “Stage only README.md, check the staged diff, and commit it.” Rexy uses `workspace.command` for each step. An instruction to edit files alone does not authorize a commit.

| Direct command | Permission |
| --- | --- |
| `git status`, `git diff`, `git log`, `git show` | Read-only by default |
| `git add -- README.md`, `git restore --staged -- README.md`, `git commit -m "docs: update setup"`, `git branch topic`, `git switch -c topic` | Under the default reviewer, Standard and Trusted run these commands offline. Restricted requests independent review for unclassified commands. Use an ask rule for mandatory review. |
| `git add -A`, `git add .`, `git merge`, `git rebase`, `git pull`, `git push`, resets, forced switches, branch deletion and forced cleanup | Require your approval even with an allow rule. Deny rules still apply. |

The supported write forms require the repository root as the workspace and command directory, with a local `.git` directory. Shell scripts, wrappers, linked worktrees and other argument forms do not get write access to Git metadata. A commit uses the entire staged index. If the index, current branch tip or repository configuration changes while approval is pending, inspect the changes and request the command again. Staging reads the live files when Git runs.

Ordinary host approval cannot enable `git fetch` to write `FETCH_HEAD` or `git rebase` to use `--continue`, `--skip` or `--quit`. Rexy rejects these direct requests with `git_metadata_write_unavailable` before it asks for approval. A fetch with `--dry-run` or `--no-write-fetch-head` still goes through normal permission checks. Other writes can still fail.

Rexy uses `/usr/bin/git` with Git hooks and credential helpers disabled. Local Git writes run offline. Pull and push also require network access under your host policy. Repository settings that select external helpers, local includes and alternate object stores are unsupported. Signing and remote authentication can fail under confinement. If your project requires hooks, run the operation yourself in your terminal.

### Search workspace history

Run `/search-history QUERY` or select **Search workspace history** in the command palette. Select a result and press Enter to read it or F5 to send it to the current session. You can also use `/open-finding NUMBER` or `/send-finding NUMBER`. Rexy can also use the read-only `workspace.search_history` tool with repository, session, and record-type filters. Search includes locally registered descendant workspaces in the same state directory and provider mode. Open an older descendant workspace once to register it. A result can refer to an older Git revision or file snapshot.

The tool returns up to eight results. Set `kind` to `event` to search messages, replies and verification records together. Use `message`, `model_output` or `verification` to select one type. Use `command` or `edit` for the other records.

For each workspace, search considers the first 16,384 characters of up to 512 recent events that match the session and type filters. Tool calls without reply text do not count toward this limit. Each search can index up to 32 MiB of excerpts across workspaces. A missing result does not establish that the text is absent from the full history.

Rexy shows a delivered excerpt as **Related finding**. An idle session receives it on its next user-initiated turn. When a repeated command failure matches an earlier diagnosis in the same repository, Rexy can queue that diagnosis automatically. The improvement draft records the original observations and the prior excerpt it used.

A draft linked to a failed command needs a command replay in the operator-managed suite. Add a `replay` object to a case with the suggestion ID and ordered command steps. Each step declares `argv`, `directory`, `exit_code`, and optional `output`. Set `finding` on the replay to seed a short advisory excerpt in both runs. The first step must match the recorded failed command, exit code, and first nonempty line of standard error. The final step must return zero. Use an empty `expected` map when the case only checks command recovery. The evaluator supplies scripted responses and checks the observed calls in order. The linked case must fail on the baseline and pass on the candidate.

### Responses WebSocket transport (API-key connections)

For an OpenAI API-key conversation on the default official endpoint, set `responses_websocket = true` in the conversation configuration. This uses the documented [Responses WebSocket mode](https://developers.openai.com/api/docs/guides/websocket-mode). Without that option, the official API uses Responses over HTTP. Explicit Chat Completions, custom gateways, and ChatGPT plan connections retain their selected transport. WebSocket mode rejects a custom endpoint resolved from configuration, the environment, or a .env file before any inference request is sent. Rexy uses HTTP for the signed-in plan. The desktop WebSocket trial with GPT-6.3-Astra failed to complete on that connection. A rejected handshake can use HTTP before any inference request was submitted. Incremental input requires the exact preceding input and native output, unchanged settings, and the same open socket. An unavailable previous response causes a full replay from the local ledger. Responses remain `store=false`. The official API-key HTTP path retains encrypted reasoning and native tool-call items from the same model and connection while using stable explicit cache boundaries on modern models. An earlier saved request retains its original cache layout. Custom Responses gateways do not receive official API cache extensions by default.

# Rexy terminal client

Build both local executables with `make build`. Start Rexy in the directory you want to open.

```sh
./target/debug/rexy --offline
```

Offline mode uses a deterministic provider and separate session storage. To use OpenAI, export `OPENAI_API_KEY` and pass your model with `--model MODEL`. When `REXY_OPENAI_MODEL` is set, `make tui` starts Rexy with that model. Rexy reads its credentials from the server environment.

Use `--workspace PATH` to choose a different directory and `--session NAME` to open a specific session. Without a session name, Rexy opens the most recently created session or creates `main`. The TUI starts the adjacent `rexy-server` executable. You can select a different binary with `--server PATH`.

| Key | Action |
|---|---|
| Enter | Send the message. |
| Alt+Enter | Insert a line break. |
| Page Up or Page Down | Scroll the transcript. |
| Ctrl+S | Open the session picker. |
| Ctrl+C | Request a pause at the next safe boundary. A model call already in progress can return before the pause takes effect. |
| Ctrl+R | Resume a paused or stopped session. |
| Ctrl+Q | Quit. |

The server keeps a separate database for each canonical workspace path. The default state directory is `$XDG_STATE_HOME/rexy` when that variable names an absolute path on Unix. Otherwise, it is `~/Library/Application Support/Rexy` on macOS, `~/.local/state/rexy` on Linux, and `%LOCALAPPDATA%\Rexy` on Windows. Use `--state-dir PATH` to select a different location.

## Workspace tools

Ask Rexy to list files, search for text, or read a file in the selected workspace. Reads and matches report the relative path and line number. The TUI shows each saved tool outcome in the transcript.

Use the spelling returned by the file listing. Rexy excludes private paths such as `.env`, `.git`, credential stores, key files, its state database, and file or directory links. Reads accept regular UTF-8 files up to 1 MiB. The tools report when a result reaches its output or search limit.

The offline provider also accepts `:list`, `:read src/main.rs`, and `:search some text` to exercise the same read-only tools without an API call. Native sandbox availability gates command execution.

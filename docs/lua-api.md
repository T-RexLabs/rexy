# ui.lua reference

The terminal client loads `ui.lua` from the Rexy configuration directory, or from `--ui-config PATH`. The file returns a table. This page lists every key, callback, and function. The [terminal guide](rexy.md#customize-the-terminal-client) explains them with examples.

Run `rexy ui check` to load the file outside the terminal. It runs the view callbacks once with sample state and reports what the file defines or the first error. Add [`docs/lua`](lua/rexy.lua) to `workspace.library` in the Lua language server settings to get completion and type checks.

## Configuration table

| Key | Type | Purpose |
| --- | --- | --- |
| `layout.max_width` | integer 12–65535 or `"full"` | Width of the conversation and composer. |
| `transcript.user_alignment` | `"left"` or `"right"` | Side for sent messages. |
| `transcript.tools` | `"summary"`, `"expanded"`, or `"hidden"` | Startup tool view. |
| `transcript.activity_notices` | boolean | Startup notice visibility. |
| `composer.model_alignment` | `"left"` or `"right"` | Side for the model label. |
| `theme` | table | Choose a `preset` (`"default"` or `"flight-deck"`). Override `components` and colors in `metadata`, `markdown`, `activity`, and `surface`. See [terminal themes](rexy.md#terminal-themes). |
| `commands` | table of `{ description, takes_arguments, run, complete }` | Palette and slash commands. Up to 32. `complete(typed, state)` returns up to 50 strings or `{ value, description }` tables for Tab. |
| `keymaps` | table of key → command name or `false` | Key maps in the conversation. A nested table named `edits`, `commands`, `queue`, `history`, or `palette` holds maps for that screen. Up to 64 in total. |
| `on` | table of event → function | Event handlers. |
| `on_change` | `function(state, previous)` | Runs when the view state changes. |
| `panel` | `function(state) -> panel?` | One panel. |
| `panels` | table of name → `function(state) -> panel?` | Up to four more panels, drawn in name order. |
| `status` | `function(state) -> line?` | Segment at the right of the shortcut row. |
| `annotate` | `function(message, state) -> lines?` | Up to 8 lines under a transcript message. `message` has `role`, `text`, and `sequence`. |

Unknown keys in `layout`, `transcript`, `composer`, `theme`, `on`, panel tables, and span tables are errors.

## View state

| Field | Type |
| --- | --- |
| `workspace`, `session`, `model` | string or `nil` |
| `mode` | `"work"`, `"read_only"`, `"plan"`, or `nil` |
| `phase` | string, such as `"Ready"` or `"Working"` |
| `working` | boolean |
| `transcript_lines`, `columns`, `rows` | integer |

## Events

| Event | Arguments | Return |
| --- | --- | --- |
| `submit` | `text`, `state` | Replacement text, `false` to hold the prompt, or `nil` |
| `turn_start`, `turn_end` | `state` | Ignored |
| `session` | `state`, `previous_session` | Ignored |
| `tool` | `{ kind = "tool", name, outcome }`, `state` | Ignored |
| `edit` | `{ kind = "edit", files }`, `state` | Ignored |

## rexy module

| Function | Result |
| --- | --- |
| `rexy.notify(text, level)` | Status message, or error when `level` is `"error"`. |
| `rexy.log(...)`, `print(...)` | Line in `/lua-messages`. Tables print as with `rexy.inspect`. |
| `rexy.inspect(value)` | Readable description of a value. |
| `rexy.api_version`, `rexy.version` | API version (`2`) and Rexy version. |
| `rexy.messages(limit)` | Up to `limit` (1–50, default 20) recent messages, oldest first, as `{ role, text, at_ms }`. |
| `rexy.last_reply()` | Latest assistant message text, or `nil`. |
| `rexy.edits()` | Reviewed edits as `{ id, path, state, detail }`. |
| `rexy.ui.select(items, options, on_choice)` | List of 1–200 strings or `{ label, detail }`. Calls `on_choice(item, index)` or `on_choice(nil)`. |
| `rexy.ui.input(options, on_confirm)` | One line of text. Calls `on_confirm(text)` or `on_confirm(nil)`. `options` has `prompt` and `default`. |
| `rexy.composer.text()` | Current draft. |
| `rexy.composer.set(text)`, `rexy.composer.insert(text)` | Replace the draft or insert at the cursor. |
| `rexy.send(text)` | Submit text as typed. Keeps a different unsent draft. |
| `rexy.run(name, arguments)` | Run a built-in action. |
| `rexy.store.get(key)`, `rexy.store.set(key, value)`, `rexy.store.keys()` | Values kept across restarts. |
| `rexy.defer(ms, fn)`, `rexy.every(ms, fn)`, `rexy.cancel(id)` | Timers. |
| `require(name)` | Module from the `lua` directory next to `ui.lua`. |

## Panels and lines

A panel is `{ placement, title, lines }`. `placement` is `top`, `bottom`, `left`, `right`, or `replace`. A line is a string or a list of spans. A span is a string or `{ text, role, fg, bg, bold, italic, dim }`. Roles are `working`, `success`, `warning`, `error`, `notice`, `muted`, `metadata`, `heading`, `link`, and `code`.

## Key names

A key is `Ctrl+`, `Alt+`, or `Ctrl+Alt+` followed by a lowercase letter or digit, `F1`–`F12` without a modifier, or `Shift+Tab`. A sequence has up to three keys separated by spaces. Its first key needs a modifier or is a function key. A sequence cannot also start a longer one. These keys are reserved: Ctrl+C, Ctrl+H, Ctrl+I, Ctrl+J, Ctrl+M, Ctrl+Q, Ctrl+R, Ctrl+W, Ctrl+Z, F1, F2, F3, F6, and F7.

## API versions

| Version | Adds |
| --- | --- |
| 1 | The functions above except those listed for later versions. |
| 2 | `rexy.messages`, `rexy.last_reply`, `rexy.edits`, `theme.surface`, `complete` in commands, screen key maps, `rexy.ui.select`, `rexy.ui.input`, and `annotate`. |

## Limits

| Limit | Value |
| --- | --- |
| Source file or module | 256 KiB |
| Modules per load | 32 |
| Memory | 8 MiB |
| Instructions per callback | about 100,000 |
| Effects per callback | 16 |
| Text in an effect or submit result | 4 KiB |
| Panel | 100-byte title, 32 lines |
| Line | 32 spans, 512 bytes |
| Store | 256 keys, 64-byte keys, 64 KiB |
| Timers | 16 active, 100 ms minimum interval, 24-hour maximum delay |
| Message log | 200 lines of up to 512 bytes |

## Sandbox

The interpreter is Lua 5.4 with the `table`, `string`, `math`, and `utf8` libraries. It has no `io`, `os`, `debug`, `load`, `dofile`, or `pcall`. `require` reads only regular files under the `lua` directory. A failing callback is turned off until restart or `/reload-ui`, and its requested effects are discarded. A failing command stays available.

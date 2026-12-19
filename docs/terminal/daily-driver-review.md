# Terminal daily-driver review

This assessment covers repository checks, headless tests and scripted tmux sessions on macOS. It does not measure usability or latency. The original confined run could not create a tmux window. An independent terminal ran the daily and recovery fixtures with temporary workspaces. See the [interactive fixtures and limits](../development.md) and the [daily workflow guide](../rexy.md#daily-workflows).

## Existing workflows and remaining boundaries

| Area | What Rexy provides | What this pass does not establish |
| --- | --- | --- |
| Startup and setup | [Installation and uninstall](../rexy.md#install-and-uninstall), guided provider setup, local path doctor, and F1 reporting for loaded server configuration sources and the startup model's source. | Fresh install and live credential repair were not exercised. Doctor checks paths, not compatibility, credentials, or execution readiness. F1 does not report per-field origins for other settings or later session model selections. |
| Discovery and terminal layout | `/help`, searchable command aliases, [shortcut reference](../rexy.md#keyboard-shortcuts), common argument completion, and scrollable F1 diagnostics. | The short F1 view was tested headlessly; this does not establish terminal-wide accessibility or narrow-layout usability. |
| Session and composer | Session search and tags, per-workspace draft recovery, recent workspace completion, queued prompts and reconnect guidance. | The daily fixture switched workspaces and checked trust after restart. The recovery fixture reconnected after a broker restart, preserved the draft and cursor, and delivered the edited queued prompt once. The two fixtures exercise separate sessions. |
| Trust and review | [Workspace modes](../rexy.md#workspace-modes), separate command and edit reviews, guarded reverse edits, named checks, and task details that distinguish missing observations from mismatches. | The daily fixture opened a recorded diff from an ordinary request with no verification event. It also checked a reviewed reversal via the session workflow. Headless tests check reversal preparation from the task list. F3 includes session edits without a recorded request link. |
| Customization | [A choice of UI settings, skills, named checks, hooks, and extensions](../rexy.md#choose-a-customization). | The guide links to existing examples; it is not an end-to-end extension failure or recovery test. |

## Capability candidates

| Candidate | Existing route | Disposition |
| --- | --- | --- |
| Repository intelligence | Workspace list, read and search, [Git inspection](../rexy.md#inspect-git-repositories), and [workspace history search](../rexy.md#search-workspace-history). | Use these for repository reconnaissance. Consider an index only after a measured gap; keep workspace scoping and freshness explicit. |
| Semantic navigation | Path, text and Git search. | Defer a built-in symbol index. A design should specify language coverage, stale results, and how the index follows workspace switches. |
| Diagnostics integration | [Project checks](../rexy.md#project-checks) can retain Cargo diagnostics from JSON output. | Prefer named checks first; a live multi-language diagnostic feed would need a separate lifecycle and source-revision design. |
| Background processes | [Background commands](../rexy.md#background-commands) have saved output, stop, and completion behavior. | Reuse the existing host command workflow; do not add another process manager. Its confinement and lifetime limits still apply. |
| Browser verification | The [native sandbox](../rexy.md#native-sandbox) documents development-guest private loopback. | Defer a built-in browser runner. Private TCP support alone does not establish a browser runtime, screenshot support, or independent verification coverage. |
| Visual inputs | The terminal workflow documented here covers text, file links, and references. | Defer a built-in attachment flow until provider support, storage, and redaction boundaries are specified. |
| Git worktrees | Git reads are scoped to visible metadata; [native Git writes](../rexy.md#make-git-changes) do not cover linked worktrees. | Do not widen Git metadata writes to add a picker. Worktree lifecycle and cleanup need a design before implementation. |
| Issue and PR integrations | [Named services](../rexy.md#named-services) can scope and review a specific remote operation; tools can also be added through MCP. | Keep that explicit boundary. Defer a built-in forge UI rather than add implicit account access or writes. |
| Test discovery | [Named project checks](../rexy.md#project-checks) declare exact commands. | Prefer declared commands over guessed project commands. Consider non-executing suggestions only when there is evidence that check setup is the bottleneck. |

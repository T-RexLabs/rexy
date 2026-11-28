---
name: rexy-development
description: Implement or debug changes in the Rexy repository, from a reproducible symptom through a candidate build. Use for Rust harness, server, protocol, and TUI changes.
---

# Develop Rexy

Use the repository's root [AGENTS.md](../../../AGENTS.md) as the starting point. Check which checkout and state directory reproduce the symptom. For client behavior, record the launch command, terminal size when relevant, and the input sequence. Use a temporary workspace and state directory to keep test sessions out of ordinary work.

Make a small change at the boundary that owns the behavior. Follow the affected path through the TUI, protocol, and server before changing a shared contract. Reuse the existing harness path and preserve behavior for callers that use earlier data.

Build with `make build`. Use `make tui-smoke` for the interactive offline smoke flow, or run the built `target/debug/rexy` with `--offline --workspace PATH --state-dir PATH` for an isolated check after building. A deterministic provider or local loopback fixture can reproduce tool and UI behavior without API credits. Test the original input path on the candidate and record the visible result. See the [Rexy guide](../../../docs/rexy.md) for launch and sandbox options.

Use the checks in [Development plan and quality gates](../../../docs/development.md) for the affected code and the full change. Record the candidate revision, the observed behavior, and any check that could not run in the current environment.

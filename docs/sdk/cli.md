# Local CLI

The `harness-cli` executable is a separate host for the framework. The [TUI archive](../rexy.md#install-a-release) contains `rexy` and its helpers. To work with `harness-cli`, start in a [source checkout](../../README.md#build-from-source).

Use `cargo run --locked -p harness-cli -- --help` for command syntax. The CLI operates on a local SQLite database. Access to the process and the database is controlled by the host account. The actor argument identifies the session owner within that local trust boundary.

## Run a provider-backed session

Set `HARNESS_OPENAI_API_KEY` in the worker's environment, and set `HARNESS_MODEL` to the model you intend to use. If a local `.env` uses the name `OPENAI_API_KEY`, pass that value as `HARNESS_OPENAI_API_KEY` to the worker. The CLI reads the process environment.

```sh
cargo build --locked -p harness-cli
target/debug/harness-cli open-session --session first --actor local
target/debug/harness-cli send --session first --actor local --id 1 --text 'Say hello in one sentence.'
target/debug/harness-cli serve --once --model "$HARNESS_MODEL"
target/debug/harness-cli events --session first --payload
```

`--once` handles at most one ready session. Run `serve --model MODEL --workers N` under a supervisor for a continuous worker. The worker checks for new session work and timers. On Unix, `SIGINT` and `SIGTERM` request a stop at a work boundary. Keep the model and provider policy revision available when resuming pending requests.

The CLI can open sessions, process text, and inspect goals saved by an application. To run workloads with custom tools and collectors, [embed the framework](../integration.md).

## Inspect durable state

The default database is `build/harness.sqlite`. Give all client and worker processes the same `--db PATH`. To check approved verifier artifacts, supply `--registry PATH` to `doctor` or `inspect-contract`.

| Command | Result |
|---|---|
| `doctor` | Database schema and readiness of any supplied registry or model configuration. A model configuration check does not consume a request. |
| `open-session`, `send` | Session identity and whether the operation created a record. Use stable message IDs to retry an admission. |
| `events`, `activations` | Ordered history and scheduler activations. Add `--payload` to `events` to include saved content. |
| `status --goal ID` | Goal status, attempts, verification, parent, and pinned tools. |
| `verification-executions --goal ID` | Read the verifier runs recorded for a goal. [Inspect attempts and certificates](../contracts.md#from-request-to-observed-result) |
| `cancel`, `resume`, `retry` | Acknowledgment of the authorized lifecycle request. |
| `notifications`, `ack-notification` | Durable outcomes and acknowledgment by the owner. |
| `schedule-timer` | The saved timer ID and admission result. |
| `inspect-contract` | An approved contract manifest and its checked digest. |

Pass `--json` for compact JSON. A successful command exits with code 0. Operational errors use code 1. Argument errors use code 2. A one-shot worker can report an idle, finished, or suspended run.

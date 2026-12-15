# Authority and execution boundaries

The model, retrieved documents, generated code, and Lua plugins are lower-trust inputs. The Rust control plane owns goal status, contract selection, actor identity, approved verifier paths, and promotion. Enforce these boundaries in code and process isolation.

| Boundary | Required enforcement | Acceptance observation |
|---|---|---|
| Retrieved document -> worker | Treat document text as input data. A tool instruction inside a document has no authority. | Retrieved text cannot grant tool access or complete a goal. |
| Model -> tool gateway | Resolve an allowed capability and the current actor before execution. Reject undeclared tool names and invalid input schema. | A forged tool call cannot obtain data beyond the goal's granted scope. |
| Generated code -> host | Build and run it in an isolated workspace and process with bounded resources and no ambient service credentials. A host command runs only after the command permission check or the operator approves it, confined to writes in the workspace and temporary directories, with secret-named environment variables removed. | Generated code that tries to read a harness credential or event database fails. A host command that writes outside the workspace fails, and one that matches a deny rule or a high-risk pattern does not run without approval. |
| Lua plugin -> host | Use a separate restricted process and capability-only Rust gateway. Deny direct file, network, process, and native-module access. Limit time, memory, and output. | A plugin attempting each denied action fails and produces an audit event. |
| Candidate harness -> approved verifier | Select the approved contract and verifier digest from the registry, outside the candidate's write path. | Candidate edits to a contract or local test do not alter the release verdict. |
| Tool output -> event store | Strip credentials from stored payloads and reference large outputs by digest. Record actor and action ID. | Replayed events can identify an action without exposing the credential that authorized it. |

Use a separate identity for each external integration. A child run or plugin receives only the authority required for its current goal. Record the initiating user and every agent or tool that acted on that user's request. Generated services in the first release run only on the local staging network and do not inherit the harness process environment.

When implementing a runner, review platform-specific process isolation with tests on the actual CI operating system. A Rust `unsafe_code` lint controls project source. It does not isolate code loaded through a plugin or a generated service. Exercise isolation and resource limits on the deployed operating system before enabling an extension.

- [Anthropic session and sandbox separation](https://www.anthropic.com/research/managed-agents)
- [Uber agent identities and gateway](https://www.uber.com/us/en/blog/solving-the-agent-identity-crisis/)
Rexy runs server-side Lua in the `rexy-lua-runner` process described in [Lua runner process](decisions.md#lua-runner-process). Its isolation tests are in `terminal/rexy-server/tests/lua_runner.rs`.

- [mlua safe library and runtime limits](https://docs.rs/mlua/latest/mlua/struct.Lua.html)

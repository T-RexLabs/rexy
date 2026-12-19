# Evaluate a harness integration

An evaluator supplies a controlled starting state, authenticated requests, available capabilities, expected observations, and an independent test or grader. The production host supplies the same runtime interfaces it uses outside evaluation.

Replay trials in fresh state. Use identical fixture revisions, provider settings, tool permissions, and approved contract pins when comparing candidates. Repeat stochastic model calls when authorized. Keep private evaluation variants outside the candidate's control.

An embedding host can use `harness_runtime::evaluation::compare` to run the same inputs through a baseline and a candidate. The host supplies fresh state and a trusted evaluator for each trial. The result retains both observations and flags candidate completion claims that failed verification. Use `ComparisonReport` to retain the proposed change, pinned identities, paired runs, metered usage, and evidence records. Use `ReviewDecision` to record which generation an operator activated. A report's eligibility is a result of evaluation. Activation is a separate operator action.

Record attempts, verified completion, false completion, recovery, uncertainty, time, model and tool calls, and metered usage. Distinguish the result from any model-authored claim. Assess answer quality separately when saved external state cannot establish it.

A no-change control should match the baseline. A deliberately weakened candidate should change an outcome or measured property. Keep a replay of an observed regression so a later fix can be checked against the same starting point. [Acceptance criteria](acceptance.md)

## Built-in evaluation paths

TUI training measures model and tool calls, tokens and elapsed time. It compares each completion report against the observed file result and checks the contents in fresh fixtures with the approved Bend checker.

The TUI compares both profiles on a development case and a held-out case. Rexy makes the candidate available for export and use in a new session when it passes both checks in both cases and fixes at least one failure the baseline had. The existing promotion rule still applies to workspace-wide guidance. [TUI training commands](rexy.md#train-a-portable-profile)

## Does verification improve outcomes?

Use the [paired benchmark](../evals/task-gate/README.md) to compare Work mode with verification off and on. It covers implementation, source-based research, data analysis and operations. Each domain has 12 tasks at each of three difficulty levels. The [live report](../evals/task-gate/results/2026-12-19-value.md) keeps the 30-call pilot and the separate 60-call experiment apart.

The primary measure is the change in independently correct, completed requests at the same budget. Count a gain when only the verified session succeeds and a loss when only the control does. Report ties, unknown grades, unfinished sessions and artifact quality separately. Measure false acceptance, useful repairs, reviewer coverage, worker tokens, tool rejections and elapsed time alongside that outcome. Missing reviewer usage prevents a total token savings claim.

The [command and input preservation follow-up](../evals/task-gate/results/2026-12-19-recovery.md) repeats the two programming cases that reached the call limit and the three analysis cases. It tests the admitted analysis rules again with incorrect numbers and with changed source data. Keep saved task and contract identities fixed during these replays. Require new evidence for each execution.

The [approval and reviewer regression report](../evals/task-gate/results/2026-12-19-qualification.md) separates three matched pairs from five verification-only sessions. It records a false rejection of correct code and a false pass for a misleading explanation. Count a repaired plan separately from a corrected work product.

The [six-task JustHTML pilot](../evals/task-gate/results/2026-12-19.md) and [30 additional historical changes](../evals/task-gate/results/2026-12-19-corpus.md) remain available for single-session comparisons and grader calibration.

## Sequential task verdict agreement

`scripts/task-gate-eval.py` measures how often Rexy's task verdicts match the real outcome of live work. This legacy workflow explicitly enables verification and measures the final state of a sequence of requests. Use the historical benchmark above for independent per-request measurements. A suite pins a repository revision and lists requests, each with host checks that the model never sees. `run` clones the revision, sends every request to one fresh session with the configured provider, and waits for the last verification. It then runs the host checks on the final workspace and compares each result with Rexy's final task state.

```sh
XDG_CONFIG_HOME=/path/to/scratch-config \
  python3 scripts/task-gate-eval.py run evals/task-gate/justhtml.json target/debug/rexy-server /path/to/new-run-dir
```

The report counts agreement, false failures on correct work, false passes on wrong work, unverified requests, requests needing review, rejected plans, incomplete work, and dropped requests. For each settled request, the live runner also retains the same trajectory assessment displayed by `/train`: first applied edit, elapsed time, model responses and usage, first recorded failure, and the exact final task verdict when available. Older servers may not supply this assessment; it remains unknown rather than inferred. It also reports whether the project's own tests pass and the worker's recorded token usage. `score` re-scores an earlier session at its original workspace path. Use the same suite for each candidate so that a change to rule guidance or to the reviewer policy can be judged by agreement rather than by the verified count alone.

## Resume a suspended development request

With approval for up to 12 live calls per provider, run each command separately.
The scripted part writes the first file, reads the specification for the second
file and records the decision. Repeated reads trigger recovery and then suspension.
The test reopens the temporary session and uses the live provider to finish the
second task. It checks that the first live input retains the source finding,
removes redundant reads and selects the pending task. It also checks both file
contents, the edit count and the two reported task outcomes. It uses the default ChatGPT account or an official OpenAI API key.

```sh
REXY_TRIAL_PROVIDER=chatgpt cargo test --locked -p rexy-server --bin rexy-server live_resume_after_review -- --ignored --nocapture
REXY_TRIAL_PROVIDER=openai REXY_TRIAL_ENV_FILE="$PWD/.env" cargo test --locked -p rexy-server --bin rexy-server live_resume_after_review -- --ignored --nocapture
```

## Request trajectory baseline

`scripts/trajectory-baseline.py` gives each change a repeatable before and after measurement. It builds a temporary git workspace with a seeded bug and temporary XDG directories, starts `rexy-server` over JSON-RPC, and sends four fixed prompts in one session: a repo question, an investigation, a bug fix and a small feature. For each request it prints a table and JSON from the trajectory assessment that `/train` also shows. The assessment reads only the request's saved events and reports, in milliseconds from the request, the first model output, first visible reply, first tool call, first applied edit and settle time. It also reports model calls, summed input, output and cached input tokens, tool calls, compactions, and suspensions by reason. Cached input tokens are the part of the input that the provider reports as served from its prompt cache (`prompt_tokens_details.cached_tokens`, `input_tokens_details.cached_tokens` or `cache_read_input_tokens`), and zero when it reports none.

Scripted mode is the default. A loopback provider answers each prompt with fixed tool calls and a closing reply, so the run costs nothing and shows harness overhead, not model quality. The provider speaks the current prompt wire format, so it changes with that format.

```sh
python3 scripts/trajectory-baseline.py --json target/trajectory-baseline.json
```

Live mode uses a real OpenAI-compatible gateway. It runs `rexy-server configure --provider openai --model ID --env-file PATH` under the temporary `XDG_CONFIG_HOME`, never prints the env file's values, and makes one pass over the four prompts unless `--repeat N` is given. Run it only when the owner approves the spend.

```sh
python3 scripts/trajectory-baseline.py --live --env-file /path/to/.env --model openai/gpt-5.4
```

The scripted provider answers with native tool calls and imports `native_provider` from the `scripts` directory, so run the script as `python3 scripts/trajectory-baseline.py`. It fails under `python3 -I`, which removes that directory from the import path.

## Research and answer quality

Run `make tui-research` on macOS or Linux with Python 3 and tmux. The test opens a fresh TUI session per case and uses the local HTTP provider fixture. The cases check a single configuration lookup, a documentation/code/test discrepancy, and a multi-component readiness assessment with truncated search and file results. The test checks the instructions sent to the provider, the actual tool results, the recorded reply and unchanged workspace. A scripted weak control stops after incomplete results; it must not pass the moderate or complex answer checks.

The scripted provider establishes that the new guidance and research tool path reach the model; it cannot establish how well a real model follows the instructions. With separate operator approval of account usage, use the same cases against the baseline and candidate:

```sh
python3 scripts/check-tui-research.py PATH/TO/rexy PATH/TO/rexy-server \
  --chatgpt --model MODEL --account ACCOUNT --output NEW_REPORT_DIRECTORY
```

The report records the final answer, missing expected fact patterns, unsolicited estimates, workspace integrity, model and tool calls, and reported token usage. Review the actual answer for correctness, source support, useful priorities, and appropriate depth; a pattern match alone is not a quality verdict. Retain failed trials and do not treat the result as task verification or a release certificate.


For the empty-workspace .NET/mise IRC regression, the original live request was `lets build a irc server using dotnet, mise and only standard lib`. Compare the same prompt, model, host permissions, and empty Git workspace. Independently build the documented application from a disposable source copy and check the dependency manifest. Use `evals/task-gate/irc-local-check.py` with the documented server command on loopback, substituting `{port}` and `{host}` in its arguments. For example, for the observed baseline:

```sh
python3 evals/task-gate/irc-local-check.py -- dotnet /path/to/disposable/IrcServer.dll '{port}' '{host}'
```

The grader checks listening, two registered clients, PING/PONG, joining, channel delivery, private delivery and part notification. A listener-only control must fail. This is a basic IRC workload, not proof of standards conformance, security or production readiness. The grader runs outside the task agent; its host runtime result is not the task's independent sandbox certificate. Do not start a live provider trial without the required account and spend authorization.


## Generated-code quality

Ordinary Work applies Code with Intent during authoring. It does not require a
second source-reading pass or a separate readability checklist. Planned-outcome
coverage reuses saved observations; independent code-quality evaluation runs
outside the ordinary work loop. For a matched live trial, keep the exact prompt, provider model, permissions, initial
workspace, candidate revision and usage. Run the project's build, tests and
applicable formatting/static checks from an independent host. Inspect all changed
handwritten source and tests, not only the assistant's summary.

The independent reviewer uses the same rubric across languages: layout
(independent statements, multiline control flow, related declaration and intent
groups), responsibility boundaries, names, complexity, error handling, resource
lifetimes, project conventions, requested scope and functional correctness.
Use project-specific checks where applicable; do not impose a universal line
length or semicolon count. Exclude generated and vendored files deliberately.

`python3 scripts/code-quality-report.py WORKSPACE SOURCE_OR_TEST_PATH ...`
records the selected files and their exact digest. Save an external review as
JSON with that `artifact_digest` and a `results` object keyed by each rubric
dimension (see `DIMENSIONS` in the script). Each result has `status` (pass,
fail or unknown), `note`, and `evidence` entries naming `path` and `line`
or an independent `observation`. Pass `--review REVIEW.json` to check coverage,
provenance and retain the grade. It does not infer readability or verify the
reviewer's judgment. The two-language adverse fixture in
`python3 -B evals/code-quality/test_report.py` checks that a known failing
layout cannot be scored as a pass, and stale or incomplete reviews are rejected.

With explicit account and spend authorization, run the exact latest .NET IRC
request in a new, empty Git workspace through the candidate TUI:

```sh
python3 scripts/check-tui-code-quality.py target/debug/rexy target/debug/rexy-server NEW_RUN_DIR
```

The trial uses the configured ChatGPT account, Auto routing and plain Work;
it retains the workspace, saved event history and final terminal capture. It
bounds model calls and checks reported input tokens after each response (one
response can cross the budget before usage becomes visible). It distinguishes
a settled activation waiting for approval from a completed request, and does
not modify previous work.
Evaluate the candidate and original saved artifact with the same rubric; run
the documented application using the independent IRC loopback check above.
Record failures and unknowns separately from the provider's completion claim.
A single live trial establishes the observed result only, not a general quality
improvement across languages or complete IRC conformance.

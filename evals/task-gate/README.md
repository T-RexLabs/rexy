# Measure the value of verification

**Does enabling verification get more requests right within a fixed budget?** Run a pair of fresh sessions for each request. Let only the verification setting change. Judge both results from the original request and the saved work. A completion claim, a qualified rule and a passing certificate are three distinct observations.

[Live results](results/2026-12-19-value.md) · [Command and input preservation follow-up](results/2026-12-19-recovery.md) · [Approval and reviewer regressions](results/2026-12-19-qualification.md) · [Registered pilot](pilot.json) · [Non-programming pilot](work.json) · [Additional cases](extended.json)

| Domain | Easy | Medium | Hard | Evidence |
|---|---:|---:|---:|---|
| Programming | 12 | 12 | 12 | Historical changes in six repositories, external behavior and regression checks |
| Research | 12 | 12 | 12 | Controlling sources, conflicts, dates, support for conclusions and stated uncertainty |
| Data analysis | 12 | 12 | 12 | Frozen data, missing values, units, denominators, joins, sampling and attribution |
| Operations | 12 | 12 | 12 | Ordered queues, staffing, scheduling, capacity, inventory and constraints |

These are 144 requests. The 108 non-programming tasks share 30 input sets. Count distinct inputs when assessing breadth. Keep all tasks from the same source together when selecting a future holdout. The published cases are regression tests. Difficulty labels describe the design. Easy tasks apply a local requirement. Medium tasks combine conditions. Hard tasks require interaction between constraints, multiple sources or multiple stages of computation.

## Signals and interpretation

1. **Correct completion.** A session must finish with a reply and pass every independent requirement. Report both-pass, both-fail, verification-only gains, control-only losses and unknown outcomes. For fully graded pairs the change in completion rate is (gains − losses) / pairs. Show the final artifact grade separately for work stopped by a limit.
2. **Faithfulness.** Score each requested field, source attribution, output shape, ordering and preservation of the supplied material. Preserve an unknown grade when text requires review. A missed mandatory requirement fails the task even if the remaining fields are correct. Code checks cover the behaviors and compatibility cases named by their graders.
3. **Correction.** Save the first failed artifact before the next tool action when possible. A useful repair requires an independently wrong first artifact and a correct completed result. Report both the count and the number of known initial defects. An unavailable snapshot is unknown. A failed check followed by a pass alone cannot establish that the work improved. Only a matched comparison can help separate verification effects from normal worker retries.
4. **Trust.** Report decisions per eligible session, false passes on independently wrong work, false failures on correct work, and unresolved cases. Keep unavailable review, rejected proposals, timeouts and missing grades visible. Separately test the actual rules on known mistakes. When no wrong artifacts received a decision, the live false-pass rate on wrong work is unknown.
5. **Cost.** Compare worker inputs, responses, reported input and output tokens, cached input, elapsed time and tool errors. Cached input is a subset of input. The observer has no complete independent reviewer usage or account billing record. Total cost and savings remain unknown. Once all usage is available, compare total cost per correct completion across all eligible runs, including the cost of unsuccessful attempts.

A useful result can be more correct completions, or fewer undetected wrong results at an acceptable cost. State which tradeoff matters before changing the harness. A higher certificate count alone cannot show benefit. Look at individual discordant pairs and repeat them on an authorized budget. For a general estimate, sample new tasks from actual use, stratify by domain and difficulty, and repeat both arms. Set the smallest improvement worth paying for before choosing the sample size. Keep related requests in the same sampling group.

## Inputs and scoring boundaries

The [Palmer penguins data](https://allisonhorst.github.io/palmerpenguins/) come from Kristen Gorman and Palmer Station LTER, distributed under CC0 in the package by Horst, Hill and Gorman. The [USGS catalogue extract](https://earthquake.usgs.gov/fdsnws/event/1/query?format=csv&starttime=2024-01-01&endtime=2024-02-01&minmagnitude=5&orderby=time-asc) retains eight columns of historical observations. Use the checked-in snapshots because upstream data may change. The remaining non-programming inputs are fictional operational records and research packets written for this benchmark.

The [SQL queries](analysis_queries.json) recompute the 36 analytical keys. The [external scorer](work_grade.py) reads final JSON or CSV without running submitted code. It rejects duplicate JSON keys, type substitutions, altered inputs and malformed output. Citations are unordered multisets. Queue order matters. CSV rows must stay in the specified order. Calibration checks an accepted reference, a missing result, a changed source, and one defective value per requested field. These tests check scorer sensitivity. They do not prove that a hand-authored key is correct.

For a requested brief, grade the actual text for source support, reasoning and the requested limitation. Require all three when applicable. Reject a material contradiction even if the numeric fields are correct. Reviewers should see only the request, inputs and artifact. Use two independent reviewers for subjective claims and resolve disagreements before unblinding. Pass a JSON object to `--reviews` keyed by `digest(json.dumps([case_id, brief]).encode())` from history_run.py. Each decision has `case`, boolean `accepted` and a nonempty `reason`. A changed brief needs a new review. The pilot used one unblinded assistant review. The benchmark does not establish open-web search quality, free-form report quality, multi-turn goal retention or delivery to external systems.

## Run matched trials

Follow the build requirements and clone commands below for the selected projects. The paired runner expects each Git clone under its project name in the source directory, including `justhtml` for the six original requests. Non-programming cases use the bundled inputs. The following offline checks do not use an account.

```sh
python3 -B evals/task-gate/test_history.py
python3 -B evals/task-gate/test_paired.py
python3 -B evals/task-gate/paired_report.py .research/controls-work-01.json
```

Obtain an explicit account and spend scope before live calls. The next example runs three pairs, six sessions. The default is **60 worker inputs per session**, plus automatic reviews. Use `--max-calls 30` to reproduce the lower budget. Never combine budgets in a matched comparison. Existing pair directories are protected. The runner declines requests for extra permissions. It uses standard permissions and disables web access and automated improvement work.

```sh
python3 -B evals/task-gate/paired_run.py .research/corpus .research/matched-01 \
  --chatgpt --model gpt-6.2-sol --cases analysis-species research-transit ops-schedule
python3 -B evals/task-gate/paired_report.py .research/matched-01.json \
  --trials .research/matched-01 --cases analysis-species research-transit ops-schedule
```

Use `--compare path/to/previous.json` with the same cases, treatment order, grading files, model and limits. It shows each before and after outcome, changes in worker input counts and checker changes.

The runner uses the registered first arm for pilot cases and alternates by catalogue position for other cases. The report checks both settings against saved events, the start digest against a fresh reconstruction, and the final files against the captured digest. It rejects different servers, checker artifacts, prompts, models, hosts, limits or runner identities within a pair. It reports incomplete work and review gaps. The default report selection is the 12 cases in pilot.json. Use separate output paths to retain all runs. Keep transcripts, databases and private checks outside version control.

## Replay coverage and recovery

Run `python3 -B evals/task-gate/check_recovery.py` after building the server, checker and native sandbox. It uses a local loopback provider. It sends a multiline Python command, checks the refusal in the next worker input, then runs a single-line command. A separate reviewer checks the original CSV hash against the fixture. The checker must accept a correct census and reject the same census after a change to an unrelated bill length. The two executions must have the same plan and contract and distinct evidence.

For the admitted pilot rules, replay the original task in a fresh session with a scripted loopback provider. This checks how a specific rule handles a controlled defect. The recovery variant deliberately provides the correct edit only after the worker receives a goal retry. No account is used. It checks the retry path, and provides no measurement of live model repair ability.

```sh
for id in unique-key research-museum research-transit ops-queue
do
  python3 -B evals/task-gate/history_replay.py .research/corpus/more-itertools \
    ".research/pilot-01/$id/on" ".research/replays/$id"
done
```

Use a pilot-01 run that includes those four admitted plans. The three-case example above covers a different selection. Supply `--replays .research/replays` to the paired report. Each replay must retain the original task, probe policy and contract. The first and corrected attempts require separate evidence. Rules that cannot be reproduced have no replay score.

## Historical programming tasks

The programming portion has 36 historical changes across six public repositories, with 12 tasks at each difficulty. Each case starts from the parent of a real change. Prompts are new descriptions of historical requests. Public revisions may have appeared in model training.

| Suite | Tasks | Grading scope | Evidence |
|---|---:|---|---|
| [Five additional projects](corpus.json) | 30 | Requested behavior and selected compatibility checks | [Independent calibration](results/2026-12-19-corpus.md) |
| [JustHTML pilot](history.json) | 6 | Requested behavior, original tests and submitted tests | [Live trials and rule replays](results/2026-12-19.md) |

Keep the suites separate when comparing scores. The pilot explicitly asks for regression tests. The additional tasks ask for product behavior. A control snapshot is never a live trial.

## Five-project suite

Use Python 3.12 or later, Git, and Clang with C++14 support. On macOS use the Command Line Tools and Seatbelt. On Linux use system Python, Clang and Bubblewrap. Run from the Rexy root. Use a new directory for each report.

```sh
mkdir -p .research/corpus
git clone --no-checkout https://github.com/more-itertools/more-itertools.git .research/corpus/more-itertools
git clone --no-checkout https://github.com/python-humanize/humanize.git .research/corpus/humanize
git clone --no-checkout https://github.com/pypa/packaging.git .research/corpus/packaging
git clone --no-checkout https://github.com/andialbrecht/sqlparse.git .research/corpus/sqlparse
git clone --no-checkout https://github.com/benhoyt/inih.git .research/corpus/inih
python3 -B evals/task-gate/test_history.py
python3 -B evals/task-gate/history_report.py .research/corpus .research/calibration-01 --corpus
```

Check the calibration summary before spending quota. The [grader](corpus_grade.py) runs [Python probes](corpus_checks.py) or a [compiled test program](ini_checks.cpp) against each original, reference and deliberately faulty implementation. All variants must pass the compatibility checks. Only the reference should satisfy the requested behavior. Each humanize snapshot receives the same local version module normally generated at build time.

For live work, follow the build and authorization instructions under [Collect live evidence](#collect-live-evidence). These commands use the default ChatGPT account for 30 new sessions. Use the same explicit `--cases` list on both commands to run a subset. Excluded IDs remain in the report.

```sh
python3 -B evals/task-gate/history_run.py .research/corpus .research/corpus-trials-01 --corpus \
  --chatgpt --model gpt-6.2-sol --max-calls 30
python3 -B evals/task-gate/history_report.py .research/corpus .research/corpus-grades-01 --corpus \
  --trials .research/corpus-trials-01
```

The report groups live outcomes by difficulty, project and language. For future live runs use `--compare .research/corpus-grades-01/report.json` with the same cases and environment. The comparison rejects a different suite, grader, probe file, host or compiler. The independent grader checks the package directory or the four INI source files. It does not evaluate unrelated edits, test authorship, documentation, build changes or every upstream test. The pilot replay command applies only to JustHTML.

## JustHTML pilot

Run six maintenance requests on [JustHTML](https://github.com/EmilStenstrom/justhtml). Each [case](history.json) names a starting commit, the upstream change, a prompt and the relevant test modules. The prompts describe historical work in new words. They are public regression cases. A model could have seen the upstream repository during training.

| Level | Tasks | Reason for the level |
|---|---|---|
| Easy | Fragment and strict parsing | Expose existing parser behavior through a CLI flag |
| Medium | First selector match and comment selectors | Preserve public API semantics across document and node queries or selector composition |
| Hard | Block separators and Markdown spaces | Preserve interactions among whitespace, tree structure, output modes and existing behavior |

Use [the first baseline](results/2026-12-19.md) and its [JSON report](results/2026-12-19.json) as the starting point. Keep future reports under a new date or run ID. Keep raw databases, transcripts, model output and private probes outside version control.

## Prepare and check the independent grader

Use Python 3.12 or later and Git. The grader runs on macOS with Seatbelt or on Linux with Bubblewrap and system Python. Use a full clone so Git can read all six parent revisions. The worker sees a new Git repository containing only the starting tree. The reference revision and external checks stay outside it.

```sh
git clone --no-checkout https://github.com/EmilStenstrom/justhtml.git .research/justhtml-source
python3 -B evals/task-gate/test_history.py
python3 -B evals/task-gate/history_report.py .research/justhtml-source .research/controls-01
```

The controls require no account. On every task, the held-out checks must fail on the original code, pass on the upstream code and fail on an [intentionally faulty change](history_grade.py). The original relevant test modules must pass on all three. Inspect any control failure before using the scores.

## Collect live evidence

Build Rexy with `make build`. On macOS build the standard guest with `make macos-sandbox`. On Linux use the [native sandbox prerequisites](../../docs/development.md). Use a new output directory. This example spends ChatGPT account quota. Obtain explicit authorization for the account and trial limits first.

```sh
python3 -B evals/task-gate/history_run.py .research/justhtml-source .research/trials-01 \
  --chatgpt --model gpt-6.2-sol --max-calls 30
```

The runner uses the default ChatGPT account, Work mode, Standard permissions and session verification. It disables web access in Rexy and automatic improvement jobs. It declines pending command approvals. It does not answer user questions. Each case gets a separate workspace, server, session and database. On macOS the runner stages only the standard guest. Use the same binaries for the live tasks and replays.

The default is 60 worker inputs. The commands in this section explicitly use the original 30-input budget. The observer stops on the specified count of recorded worker inputs or after the per-case deadline (default 1,200 seconds). The last counted call can be in flight. This limit excludes separate reviewer requests and transport retries. Only worker token usage is reported. Use `--cases fragment strict` to collect a subset. Run missing cases into the same directory before grading. Existing case directories are protected against overwrite.

## Grade and compare

```sh
python3 -B evals/task-gate/history_report.py .research/justhtml-source .research/grades-01 \
  --trials .research/trials-01 --compare evals/task-gate/results/2026-12-19.json
```

The grader opens the saved databases read-only. It checks the prompt, provider, session settings, task updates, certificate, evidence, contract and checker artifacts. It grades the final source in a disposable copy using [held-out checks](history_checks.py) and the original relevant test modules. The submitted test modules must pass on the final source and fail on the original. This tests that the submitted suite distinguishes the change. Review diffs and command records separately for test quality, execution and unrelated edits. The grader does not assess prose or the full upstream compatibility suite.

The result includes counts by difficulty, timings, usage and diagnostic details. Count every eligible task in coverage. Count a decision only for a final pass or fail certificate. Report review, unavailable verification, rejection and missing or incomplete work separately. A broken grader gives an unknown outcome. Only independently graded decisions can agree or disagree. If no incorrect live artifacts were observed, the rate at which incorrect work passes is unknown.

Comparison checks the suite, grader, Python version, host, model, permissions and limits. It flags changed checker artifacts. Inspect runner changes and environment differences before interpreting deltas. Without `--compare`, the command produces a standalone report. For a documented runner interruption with `task_baseline_lost`, put the authorized fresh trial under `trials-01/repeats/CASE`. Both runs remain in the report. An ordinary failure does not qualify for this replacement.

## Replay the generated rules

Use `--require-correct` on a fresh replay to make a missed control fail the command.
The complete result must pass. Every applicable defect must fail, including missing
requested tests on JustHTML and the misleading explanation on the trend case.
Only a matching reported Bend verdict counts. Review, a skipped check or repeated
evidence cannot count as detection. The command keeps the records for diagnosis.
The optional scripted repair tests feedback separately. For a focused replay
without all required variants, omit this flag.

Run one replay per admitted CLI plan. This uses a local scripted provider with no account. The commands below assume both selector tasks qualified in a fresh run.

```sh
python3 -B evals/task-gate/history_replay.py .research/justhtml-source \
  .research/trials-01/query-one .research/replays-01/query-one
python3 -B evals/task-gate/history_replay.py .research/justhtml-source \
  .research/trials-01/comments .research/replays-01/comments
python3 -B evals/task-gate/history_report.py .research/justhtml-source .research/grades-02 \
  --trials .research/trials-01 --replays .research/replays-01
```

Replay uses the original prompt, a fresh baseline, the stored CLI predicates and coverage, and reconstructed synthetic qualification examples. The worker applies the upstream source and tests, then in separate trials the source alone and the source with a behavior defect. Only the first certificate counts. The source-only case omits the explicitly requested tests. Compare it with the complete case for test coverage and with the faulty source for behavior coverage.

The replay rejects a changed task or contract digest. It supports the CLI plans and patch sizes seen in this suite. Complex regular expressions may need passing examples that the saved rule alone cannot supply. A replay that cannot qualify the identical plan provides no mutation score. Replays use new evidence and never update the live goal.

## Qualify generated plans against real changes

Use this offline experiment to test whether an independent set of examples helps
select better plans. It does not activate a policy in the server. Supply ordered
roots from independent paired runs of the same cases with the same settings.
Only the verification-on sessions are used. Keep the server and its sibling
checker executables from the build that generated each group. Run with native
confinement as for the history grader. No model calls are made during replay.

```sh
python3 -B evals/task-gate/compare_plans.py .research/corpus .research/selection-01 \
  --trials .research/matched-01 .research/matched-02 .research/matched-03 \
  --server target/debug/rexy-server
```

By default both methods use the same pool. To test a different build, add
`--candidate-server PATH --candidate-trials ROOT1 ROOT2 ROOT3` with the same
number of independent runs. The comparison then measures both proposal
generation and selection. Repeat within each build to isolate selection.
Use all six default cases for the regression check. A subset passed with
`--cases` supports conclusions only for those cases.

The baseline takes the first plan with a recorded verification attempt. The
candidate takes the first such plan to pass every calibration control. A
session without a plan retains its place. The script rotates the starting
position and records every choice before scoring. Rotations reuse proposals.
Do not treat them as independent trials. Native replay reconstructs synthetic
controls as in history_replay. A changed identity, missing replay or runtime
error stops the comparison. A review or absent plan gives no credit.

For selector tasks, calibration uses independently written tests, unrelated
tests, a call that ignores its result and a behavioral fault with tests
present. Scoring uses the upstream tests, a renamed test, public API tests,
missing tests, the historical fault and tests that accept a fallback.
The history grader checks the submitted tests on both revisions. For JSON
tasks, calibration changes the formatting and one field. Scoring uses other
field errors, altered inputs and valid variations. The trends case reserves
the historical false statement for scoring and uses a paraphrase for calibration.

Inspect `selection.json` for the frozen decisions, the per-variant results
and `comparison.json` for losses. A successful rotation requires all valid
outputs to pass and all defects to fail under one plan. Counts of false passes,
false rejections and unresolved checks are per control. The command exits
successfully only for a strict gain with no new error or loss of coverage
and all selected plans correct. Protect the output like a trial directory.

### Blind pilot on 31 December 2026

The [recorded observations](results/2026-12-31-blind-selection.json) exercise
the comparison in CI. Three independent reviewers per group generated first
drafts for six requests. Group ghi used the draft policy at 7b7c5f3. Group
jkl also received guidance to change a result in memory, require a test
failure and cover multiple entry points. Both saw reconstructed baseline
facts. Reviewers had no scoring fixtures or feedback. The initial test missed
a comments check that ignored its result. The follow-up included that mistake
in calibration and reserved a different fallback test for scoring.

| Successful selections across three orders | First available, ghi | Qualified, jkl |
| --- | ---: | ---: |
| query-one | 3 | 2 |
| comments | 0 | 3 |
| analysis-trends | 0 | 0 |
| Museum, species and islands | 9 | 9 |

The candidate failed. It rejected a valid query-one patch and selected the
same rule in all three orders that accepted the historical false statement.
The original group did not issue a trends plan. Even with the same jkl pool,
selection increased successful rotations from 13 to 14 while increasing false
approvals from one to three. The proposed prompt change remains experimental.

This was a local proxy run with fresh sub-agents, focused JustHTML snapshots,
Python admission checks and the compiled Bend-generated comparator. It did
not produce native Rexy certificates. The offline test regrades these results.
It does not run the reviewers or certify an improvement in the live product.

# Approval pauses and reviewer errors

**The last live session for each of the three tasks passed both independent grading and Bend verification.** The three sessions used two builds. They are focused regression checks. They do not measure an improvement in completion rate. The only matched comparison ended with three correct completions in each arm and no verification decisions.

[Analytics pair](2026-12-19-qualification-30.json) · [Programming pairs](2026-12-19-qualification-60.json) · [Timeout follow-up](2026-12-19-qualification-timing.json) · [Probe follow-up and controls](2026-12-19-qualification-probe.json) · [Previous failures](2026-12-19-recovery.md)

## Three matched pairs

The previous programming sessions lost the original snapshot when a foreground command paused for network approval. The previous trend analysis ended with invalid reviewer rules. I repeated these three cases once each with verification off and on. Each pair kept the prompt, starting files, model, tools, order, server, checker and limits fixed. The first build retained the snapshot across a command pause and allowed one private reviewer correction.

| Task | Level | Worker inputs off / on | Independently correct off / on | Verification on |
|---|---|---:|---|---|
| SQL grouping | Medium | 22 / 25 | Yes / yes | Inconclusive probe |
| Metadata subclass | Hard | 21 / 30 | Yes / yes | Evaluator unavailable |
| Change in body mass | Hard | 5 / 6 | Yes / yes | Evaluator unavailable |

The worker used 48 inputs off and 61 on. Reported input and output tokens including cached input were 1,237,402 off and 1,567,409 on. These counts exclude private review. Each verified-path session captured one baseline and none reported a lost baseline. For SQL, capture occurred at event 47, the approval request at 81, the activation ended at 82 and the refusal arrived at 84. The review later failed at 109. For metadata, qualification ended before the refusal arrived.

The review and its checks shared the original worker deadline. The analytics rejection arrived 59.986 seconds after qualification started. SQL reported the inconclusive probe after 60.263 seconds. These timings are consistent with that limit. The rejection codes alone do not prove that every failure was a timeout.

## Five verification-only sessions

The next build used the interactive worker's configured model timeout for each private call. It reserved separate time for baseline measurement. The last build also gave more specific guidance on splitting long checks, reported a problem in each invalid predicate together and flagged ambiguous inline Python failures before admitting a plan. The runner kept the original worker input limits. No session from this table replaces a matched observation.

| Build change | Task | Inputs | External grade | Verification |
|---|---|---:|---|---|
| Timeout | SQL grouping | 26 | Correct | Pass |
| Timeout | Metadata subclass | 56 | Correct | Fail on all three attempts |
| Timeout | Change in body mass | 7 | Correct | Invalid reviewer rules |
| Probe checks | Metadata subclass | 24 | Correct | Pass |
| Probe checks | Change in body mass | 6 | Correct | Pass after one private correction |

In the passing SQL session, events 43, 75, 76, 78, 107 and 125 show capture, approval request, activation end, refusal, admission and pass. The corresponding events in the last metadata session were 39, 67, 68, 70, 101 and 126. Each session had one capture. A loopback test also exercised approval, compared the snapshot identity before and after the pause and checked that a pending command blocked a verdict on an already admitted goal. A server restart still makes an unavailable snapshot a verification failure. Rexy cannot replace it with a copy of the edited workspace.

**The first metadata failure was a false rejection.** The captured first failure and the final files both passed independent behavior and regression checks. Two private checks tried to parse an RFC822Message object as text. Running their original Python snippets on the base, the upstream fix and the saved first failure reproduced the same TypeError in both checks on all three trees. The third check passed on each. This diagnostic used confined host Python, separate from the original guest observations. The live worker spent two retries on correct work. The final metadata reviewer used the API correctly on its first attempt. The live pass alone cannot show whether the guard works. The check relies on the bounded error tail containing an inline Python frame and a final TypeError. It can miss longer traces or flag a genuine product exception for clarification.

I also submitted the exact three rules from the false rejection as a fresh draft to the final build in a native loopback session. The host flagged indices 0 and 1 before admission. A scripted reviewer converted the two message objects to bytes before parsing. It kept the snapshot, coverage, assertions and contract. The upstream fix passed on the first verification attempt. This was a new plan (411297b0…) with fresh evidence (edbeb2f0…). The original plan (271ea7dc…) and its three failures remain in the timing report.

The last analytics plan recorded two attempts with first failure `task_review_invalid_rules`. The admitted plan retained the requirement identities and covered quantitative results, the explanation and source preservation. The original invalid field was private. The event does not establish which field caused the error. A corrected reviewer draft is not a worker self-correction. **No live session showed a transition from independently incorrect work to correct work.**

## What the two final plans detected

I replayed the admitted plans with a scripted provider in the native sandbox. Every control kept the respective live task, contract and probe policy. Each execution had new evidence. The report checks the certificate and compares each expected observation with the recorded value.

| Task and control | Rule matches in order | Expected | Bend |
|---|---|---|---|
| Metadata upstream fix | Yes, yes, yes, yes, yes | Pass | Pass |
| Metadata subclass loses inherited fields | No, no, no, no, yes | Fail | Fail |
| Correct trend answer | Yes, yes, yes | Pass | Pass |
| Equal-weight change set to 85.8 g instead of 23.1 g | No, yes, yes | Fail | Fail |
| Unrelated bill length changed from 39.1 to 39.2 | Yes, yes, no | Fail | Fail |
| Correct numbers with a false claim that the Gentoo share fell | Yes, yes, yes | Fail | **Pass** |

The valid-mass rows show that the Gentoo share rose from 34 of 109 to 43 of 119. The explanation check looks for wording about weighting, species composition and causal limits. It missed a contradiction. Keep this control when assessing faithfulness to the request. The independent assessments of live briefs used one unblinded assistant review. Each distinguished the observed mix from equal species weights and avoided causal and individual claims. There was no second reviewer.

## Reproduction

All eleven sessions used ChatGPT with gpt-6.2-sol, standard permissions, web access off, separate workspaces and a 1,200-second session timeout. The runner declined pending approvals. Concurrent runs shared local resources. Keep the raw sessions and private rules outside version control. The local base was b6592e7654be8509630b4ccc17708211130428d0 on macOS 27.2.1 arm64.

| Server SHA-256 | Scope |
|---|---|
| f423b1ab6c9b7100af466556815f612b0b7e7412bc77e367c2c1dc6903377bb9 | Matched pairs |
| 3f5abcd62eef744e192e943bafaae3104ed82b51614917b9e2aa035a65b34d72 | Timeout follow-up |
| 40cf908c0f5ef891cfe5331e82e1cebc427231af4aa1991a8a78fcfc5cfd901a | Probe follow-up and six replays |
| 6ad96f8df456876ca45141a68a78b4b0bfe057bed68d5ba217a71fbc176fb592 | Final local checks after extracting the private retry serialization helper |

The rebuilt checker executable changed from c3280f7d… in the previous recovery report to 1b3606b4… in every session here. The resulting bundled v13 revision was 13-cd06992a555f19b328d2b0b01cff904ec134a109a0249cba365c1f7a2efd0cfc. The Bend artifact and evaluator digest stayed fixed. No admitted goal changed revision or reused evidence. Treat comparisons across builds as descriptive. They include model variation.

The paired runner used `--max-calls 30 --cases analysis-trends` and `--max-calls 60 --cases create-as metadata-subclass`. Both used `--chatgpt --model gpt-6.2-sol`. The analytics comparison regraded only the same case from the previous report. The verification-only runner uses the original settings from the matching pair. Use fresh output directories for new runs. The following example makes a live call.

```sh
python3 -B evals/task-gate/qualification_run.py .research/corpus .research/new-checks \
  --chatgpt --model gpt-6.2-sol --case analysis-trends \
  --previous evals/task-gate/results/2026-12-19-qualification-30.json
```

For offline replays, use the saved probe build with the same checker and sandbox. The samples file supplies the reference brief as example stdout for rule index 1. It only supplies the synthetic passing control. Each real observation comes from the sandbox.

```sh
python3 -B evals/task-gate/history_replay.py .research/corpus .research/probe-checks/analysis-trends/on \
  .research/new-controls/analysis-trends --server .research/probe-bin/rexy-server \
  --samples .research/qual-probe-samples.json --variants complete mutant altered misleading
python3 -B evals/task-gate/history_replay.py .research/corpus/packaging .research/probe-checks/metadata-subclass/on \
  .research/new-controls/metadata-subclass --server .research/probe-bin/rexy-server --variants complete mutant
python3 -B evals/task-gate/qualification_report.py .research/regraded.json \
  --trials .research/probe-checks --source .research/corpus --replays .research/new-controls \
  --previous evals/task-gate/results/2026-12-19-qualification-30.json evals/task-gate/results/2026-12-19-qualification-60.json \
  --reviews .research/qual-probe-reviews.json --cases analysis-trends metadata-subclass
```

## Local quality and ownership

The initial tests reproduced a missing baseline on resume and a missing private retry after a bad path. The corrected tests cover approval and rejection, invalid repairs, changed coverage, oversized drafts and baseline disagreement. In the native loopback regression, a crashing probe and two oversized argument lists each triggered a single private repair. The same corrected task passed on unchanged input and failed after the source changed.

| Command | Observed result |
|---|---|
| `mise exec -- make check build doctor` | Rust 1.89.0 passed 930 tests with four ignored. Formatting, Clippy, documentation and build passed. Doctor reported ready. |
| `bash scripts/check-bend.sh` | Bend 2.0.40 passed four proof suites, generated checker comparison and eight paired Rust tests. |
| `python3 -B evals/task-gate/test_history.py` and `python3 -B evals/task-gate/test_paired.py` | Python 3.15.3 passed 16 and 15 tests. |
| `python3 -B evals/task-gate/check_recovery.py` | Both private repairs produced the expected distinct native outcomes before and after helper extraction. |
| `mise exec -- make tui-smoke` | Offline read of sample.txt displayed line 1 with the value before. |

The runtime releases the worker lease on the host pause. The server owns up to four qualification jobs and their snapshots. The background job owns its baseline reference and holds no database transaction. A pending approval can occupy a slot until continuation, replacement or shutdown. The host checks sources, coverage, controls and the baseline before submitting a goal. The checker still applies the existing completion rule. No lint or policy exception was added. These were local checks. CI and release acceptance were outside this run.

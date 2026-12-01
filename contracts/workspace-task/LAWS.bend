import Base
import ./check.bend as Check

law all_pairs_must_match:
  {Check.run(["task-check", "file", "file", "cli", "cli"]) == "pass" : String}

law later_mismatch_fails:
  {Check.run(["task-check", "file", "file", "cli", "wrong"]) == "fail" : String}

law later_match_cannot_clear_failure:
  {Check.run(["task-check", "file", "wrong", "cli", "cli"]) == "fail" : String}

law incomplete_observation_requires_review:
  {Check.run(["task-check", "file", "wrong", "cli"]) == "needs_review" : String}

law empty_observation_requires_review:
  {Check.run(["task-check"]) == "needs_review" : String}

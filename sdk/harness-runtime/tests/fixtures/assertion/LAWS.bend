import Base
import ./check.bend as Check

law observed_assertion_passes:
  {Check.read_flag(["assertion", "1", "0"]) == "pass" : String}

law contradicted_assertion_fails:
  {Check.read_flag(["assertion", "0", "1"]) == "fail" : String}

law missing_assertion_requires_review:
  {Check.read_flag(["assertion", "0", "0"]) == "needs_review" : String}

law conflicting_assertions_require_review:
  {Check.read_flag(["assertion", "1", "1"]) == "needs_review" : String}

law malformed_assertions_require_review:
  {Check.read_flag(["assertion", "1", "invalid"]) == "needs_review" : String}

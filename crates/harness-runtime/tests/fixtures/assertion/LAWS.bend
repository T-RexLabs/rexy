import Base
import ./check.bend as Check

law observed_assertion_passes:
  {Check.verdict(True{}, False{}) == "pass" : String}

law contradicted_assertion_fails:
  {Check.verdict(False{}, True{}) == "fail" : String}

law missing_assertion_requires_review:
  {Check.verdict(False{}, False{}) == "needs_review" : String}

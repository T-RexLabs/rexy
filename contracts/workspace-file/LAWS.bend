import Base
import ./check.bend as Check

law equal_digests_pass:
  {Check.verdict("abcd", "abcd") == "pass" : String}

law different_digests_fail:
  {Check.verdict("abcd", "1234") == "fail" : String}

law missing_arguments_require_review:
  {Check.run(["file-check"]) == "needs_review" : String}

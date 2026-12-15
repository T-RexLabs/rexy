import Base
import ./check.bend as Check

def is_completed(decision: Check.Decision) -> Bool:
  match decision:
    case Check.Completed{}: True{}
    case _: False{}

def completion_requirements(stage: Check.Stage, binding: Check.Binding, verdict: Check.Verdict, revision: Check.Revision) -> Bool:
  match stage binding verdict revision:
    case Check.AwaitingVerification{} Check.Bound{} Check.CheckPassed{} Check.Current{}: True{}
    case _ _ _ _: False{}

law completion_matches_requirements:
  for stage: Check.Stage
  for binding: Check.Binding
  for verdict: Check.Verdict
  for revision: Check.Revision
  {is_completed(Check.decide(stage, binding, verdict, revision)) == completion_requirements(stage, binding, verdict, revision) : Bool}

law outside_verification_rejects:
  for binding: Check.Binding
  for verdict: Check.Verdict
  for revision: Check.Revision
  {Check.decide(Check.OutsideVerification{}, binding, verdict, revision) == Check.Rejected{} : Check.Decision}

law unbound_evidence_rejects:
  for stage: Check.Stage
  for verdict: Check.Verdict
  for revision: Check.Revision
  {Check.decide(stage, Check.Unbound{}, verdict, revision) == Check.Rejected{} : Check.Decision}

law current_pass_completes:
  {Check.decide(Check.AwaitingVerification{}, Check.Bound{}, Check.CheckPassed{}, Check.Current{}) == Check.Completed{} : Check.Decision}

law unconfirmed_pass_requires_review:
  {Check.decide(Check.AwaitingVerification{}, Check.Bound{}, Check.CheckPassed{}, Check.Unconfirmed{}) == Check.Review{} : Check.Decision}

law failure_records_failed:
  for revision: Check.Revision
  {Check.decide(Check.AwaitingVerification{}, Check.Bound{}, Check.CheckFailed{}, revision) == Check.Failed{} : Check.Decision}

law review_records_review:
  for revision: Check.Revision
  {Check.decide(Check.AwaitingVerification{}, Check.Bound{}, Check.CheckNeedsReview{}, revision) == Check.Review{} : Check.Decision}

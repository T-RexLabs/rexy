import Base
import ./check.bend as Check
import ./LAWS.bend as Laws

def Laws.completion_matches_requirements(stage, binding, verdict, revision):
  match stage binding verdict revision:
    case Check.OutsideVerification{} _ _ _: {==}
    case Check.AwaitingVerification{} Check.Unbound{} _ _: {==}
    case Check.AwaitingVerification{} Check.Bound{} Check.CheckFailed{} _: {==}
    case Check.AwaitingVerification{} Check.Bound{} Check.CheckNeedsReview{} _: {==}
    case Check.AwaitingVerification{} Check.Bound{} Check.CheckPassed{} Check.Current{}: {==}
    case Check.AwaitingVerification{} Check.Bound{} Check.CheckPassed{} Check.Unconfirmed{}: {==}

def Laws.outside_verification_rejects(binding, verdict, revision):
  {==}

def Laws.unbound_evidence_rejects(stage, verdict, revision):
  match stage:
    case Check.AwaitingVerification{}: {==}
    case Check.OutsideVerification{}: {==}

def Laws.current_pass_completes():
  {==}

def Laws.unconfirmed_pass_requires_review():
  {==}

def Laws.failure_records_failed(revision):
  {==}

def Laws.review_records_review(revision):
  {==}

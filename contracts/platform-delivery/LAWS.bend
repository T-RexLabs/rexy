import Base
import ./check.bend as Check

law same_fingerprint_reuses_delivery:
  {Check.retry(True{}) == "reuse" : String}

law different_fingerprint_conflicts:
  {Check.retry(False{}) == "conflict" : String}

law missing_approval_blocks_send:
  for grant: Bool
  {Check.send(False{}, grant) == "deny" : String}

law revoked_grant_blocks_send:
  for approved: Bool
  {Check.send(approved, False{}) == "deny" : String}

law approval_and_current_grant_allow_send:
  {Check.send(True{}, True{}) == "send" : String}

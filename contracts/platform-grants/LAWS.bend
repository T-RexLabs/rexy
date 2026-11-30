import Base
import ./check.bend as Check

law revoked_grant_hides_result:
  {Check.visible(Check.Revoked{}) == False{} : Bool}

law changed_revision_hides_result:
  {Check.visible(Check.Active{False{}}) == False{} : Bool}

law matching_active_grant_can_show_result:
  {Check.visible(Check.Active{True{}}) == True{} : Bool}

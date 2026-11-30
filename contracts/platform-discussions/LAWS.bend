import Base
import ./check.bend as Check

law other_activity_stays_out_of_home:
  for started: Bool
  {Check.visible(False{}, started) == False{} : Bool}

law previews_and_queued_discussions_stay_out_of_home:
  for discussion: Bool
  {Check.visible(discussion, False{}) == False{} : Bool}

law started_discussion_appears_in_home:
  {Check.visible(True{}, True{}) == True{} : Bool}

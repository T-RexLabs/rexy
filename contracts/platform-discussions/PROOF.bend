import Base
import ./LAWS.bend as Laws

def Laws.other_activity_stays_out_of_home(started):
  {==}

def Laws.previews_and_queued_discussions_stay_out_of_home(discussion):
  match discussion:
    case True{}: {==}
    case False{}: {==}

def Laws.started_discussion_appears_in_home():
  {==}

import Base
import ./check.bend as Check

law test_uses_draft_revision:
  for draft: String
  for published: String
  {Check.pin(Check.DraftTest{}, draft, published) == draft : String}

law published_run_uses_published_revision:
  for draft: String
  for published: String
  {Check.pin(Check.Published{}, draft, published) == published : String}

law no_published_revision_means_no_published_run:
  for draft: String
  {Check.pin(Check.Published{}, draft, "none") == "none" : String}

import Base
import ./LAWS.bend as Laws
import ./check.bend as Check

# The accumulated result and the remaining pairs decide the verdict together.
law remaining_flat:
  for pairs: List<Laws.Observed>
  for matched: Bool
  {Check.remaining(Laws.flat(pairs, Nil{}), matched) == Check.verdict(Bool.and(matched, Laws.all_equal(pairs))) : String}

def remaining_flat(pairs, matched):
  match pairs matched:
    case Nil{} True{}:
      {==}
    case Nil{} False{}:
      {==}
    case Con{Laws.P{expected, observed}, rest} True{}:
      remaining_flat(rest, String.eq(expected, observed))
    case Con{Laws.P{expected, observed}, rest} False{}:
      remaining_flat(rest, False{})

# A trailing unpaired value needs review whatever was accumulated before it.
law remaining_unpaired:
  for pairs: List<Laws.Observed>
  for extra: String
  for matched: Bool
  {Check.remaining(Laws.flat(pairs, [extra]), matched) == "needs_review" : String}

def remaining_unpaired(pairs, extra, matched):
  match pairs:
    case Nil{}:
      {==}
    case Con{Laws.P{expected, observed}, rest}:
      remaining_unpaired(rest, extra, Bool.and(matched, String.eq(expected, observed)))

def Laws.complete_observation_passes_exactly_when_every_pair_matches(program, first, rest):
  match first:
    case Laws.P{expected, observed}:
      remaining_flat(Con{Laws.P{expected, observed}, rest}, True{})

def Laws.unpaired_value_requires_review(program, pairs, extra):
  match pairs:
    case Nil{}:
      {==}
    case Con{Laws.P{expected, observed}, rest}:
      remaining_unpaired(Con{Laws.P{expected, observed}, rest}, extra, True{})

def Laws.missing_observation_requires_review(program):
  {==}

def Laws.empty_observation_requires_review():
  {==}

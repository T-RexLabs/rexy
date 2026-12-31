import Base
import ./check.bend as Check

# One expected value and the value observed for it.
type Observed is Data:
  P{expected: String, observed: String}

# The checker's arguments after the program name: each pair in order, then `tail`.
def flat(pairs: List<Observed>, tail: List<String>) -> List<String>:
  match pairs:
    case Nil{}:
      tail
    case Con{pair, rest}:
      match pair:
        case P{expected, observed}:
          Con{expected, Con{observed, flat(rest, tail)}}

# Whether every expected value equals its observed value.
def all_equal(pairs: List<Observed>) -> Bool:
  match pairs:
    case Nil{}:
      True{}
    case Con{pair, rest}:
      match pair:
        case P{expected, observed}:
          Bool.and(String.eq(expected, observed), all_equal(rest))

# Specify the wire values independently of the executable's verdict function.
def outcome(matched: Bool) -> String:
  match matched:
    case True{}: "pass"
    case False{}: "fail"

# A complete observation passes exactly when every pair matches, and fails otherwise.
law complete_observation_passes_exactly_when_every_pair_matches:
  for program: String
  for first: Observed
  for rest: List<Observed>
  {Check.run(Con{program, flat(Con{first, rest}, Nil{})}) == outcome(all_equal(Con{first, rest})) : String}

# A value without its partner needs review, whatever the pairs before it.
law unpaired_value_requires_review:
  for program: String
  for pairs: List<Observed>
  for extra: String
  {Check.run(Con{program, flat(pairs, [extra])}) == "needs_review" : String}

# An observation with no values needs review.
law missing_observation_requires_review:
  for program: String
  {Check.run([program]) == "needs_review" : String}

law empty_observation_requires_review:
  {Check.run([]) == "needs_review" : String}

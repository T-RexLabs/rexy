import Base

type Evidence is Data:
  Observed{}
  Contradicted{}
  Conflicting{}
  Inconclusive{}

def verdict(evidence: Evidence) -> String:
  match evidence:
    case Observed{}: "pass"
    case Contradicted{}: "fail"
    case Conflicting{}: "needs_review"
    case Inconclusive{}: "needs_review"

type Flag is Data:
  Set{}
  Clear{}
  Invalid{}

def flag(set: Bool, clear: Bool) -> Flag:
  match set:
    case True{}: Set{}
    case False{}:
      match clear:
        case True{}: Clear{}
        case False{}: Invalid{}

def decode_flag(+text: String) -> Flag:
  flag(String.eq(text, "1"), String.eq(text, "0"))

def evidence(observed: Flag, contradicted: Flag) -> Evidence:
  match observed contradicted:
    case Set{} Clear{}: Observed{}
    case Clear{} Set{}: Contradicted{}
    case Set{} Set{}: Conflicting{}
    case _ _: Inconclusive{}

def read_flag(values: List<String>) -> String:
  match values:
    case [program, observed, contradicted]:
      verdict(evidence(decode_flag(observed), decode_flag(contradicted)))
    case _: "needs_review"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(read_flag(values))

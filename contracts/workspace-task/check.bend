import Base

def verdict(all_match: Bool) -> String:
  match all_match:
    case True{}: "pass"
    case False{}: "fail"

def remaining(values: List<String>, all_match: Bool) -> String:
  match values:
    case Nil{}: verdict(all_match)
    case Con{expected, tail}:
      match tail:
        case Nil{}: "needs_review"
        case Con{observed, rest}:
          remaining(rest, Bool.and(all_match, String.eq(expected, observed)))

def run(values: List<String>) -> String:
  match values:
    case Con{program, values}:
      match values:
        case Nil{}: "needs_review"
        case Con{expected, tail}: remaining(Con{expected, tail}, True{})
    case Nil{}: "needs_review"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

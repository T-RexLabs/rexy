import Base

def verdict(observed: Bool, contradicted: Bool) -> String:
  match observed:
    case True{}: "pass"
    case False{}:
      match contradicted:
        case True{}: "fail"
        case False{}: "needs_review"

def read_flag(values: List<String>) -> String:
  match values:
    case [program, observed, contradicted]:
      verdict(String.eq(observed, "1"), String.eq(contradicted, "1"))
    case _: "needs_review"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(read_flag(values))

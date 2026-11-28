import Base

def from_match(same: Bool) -> String:
  match same:
    case True{}: "pass"
    case False{}: "fail"

def verdict(expected: String, observed: String) -> String:
  from_match(String.eq(expected, observed))

def run(values: List<String>) -> String:
  match values:
    case [program, expected, observed]: verdict(expected, observed)
    case _: "needs_review"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

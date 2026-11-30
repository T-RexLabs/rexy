import Base

def retry(same: Bool) -> String:
  match same:
    case True{}: "reuse"
    case False{}: "conflict"

def send(approved: Bool, current: Bool) -> String:
  match approved:
    case False{}: "deny"
    case True{}:
      match current:
        case False{}: "deny"
        case True{}: "send"

def run(values: List<String>) -> String:
  match values:
    case [program, "duplicate", previous, received]:
      retry(String.eq(previous, received))
    case [program, "send", approved, current]:
      send(String.eq(approved, "yes"), String.eq(current, "yes"))
    case _: "deny"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

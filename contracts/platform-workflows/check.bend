import Base

type Mode is Data:
  DraftTest{}
  Published{}

def pin(mode: Mode, +draft: String, +published: String) -> String:
  match mode:
    case DraftTest{}: draft
    case Published{}: published

def mode(value: String) -> Mode:
  match value:
    case "test": DraftTest{}
    case _: Published{}

def run(values: List<String>) -> String:
  match values:
    case [program, kind, draft, published]:
      pin(mode(kind), draft, published)
    case _: "none"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

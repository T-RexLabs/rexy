import Base

def visible(discussion: Bool, started: Bool) -> Bool:
  match discussion started:
    case True{} True{}: True{}
    case _ _: False{}

def label(value: Bool) -> String:
  match value:
    case True{}: "true"
    case False{}: "false"

def run(values: List<String>) -> String:
  match values:
    case [program, discussion, started]:
      label(visible(String.eq(discussion, "true"), String.eq(started, "true")))
    case _: "false"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

import Base

type Grant is Data:
  Revoked{}
  Active{same_revision: Bool}

def visible(grant: Grant) -> Bool:
  match grant:
    case Revoked{}: False{}
    case Active{same_revision}: same_revision

def label(value: Bool) -> String:
  match value:
    case True{}: "true"
    case False{}: "false"

def compare(revoked: Bool, same_revision: Bool) -> Grant:
  match revoked:
    case True{}: Revoked{}
    case False{}: Active{same_revision}

def decode(pin: String, +revision: String) -> Grant:
  compare(String.eq(revision, "revoked"), String.eq(revision, pin))

def run(values: List<String>) -> String:
  match values:
    case [program, pin, revision]:
      label(visible(decode(pin, revision)))
    case _: "false"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

import Base

type Stage is Data:
  AwaitingVerification{}
  OutsideVerification{}

# Bound means the evidence belongs to the same goal, attempt and pinned contract.
type Binding is Data:
  Bound{}
  Unbound{}

type Verdict is Data:
  CheckPassed{}
  CheckFailed{}
  CheckNeedsReview{}

type Revision is Data:
  Current{}
  Unconfirmed{}

type Decision is Data:
  Rejected{}
  Completed{}
  Failed{}
  Review{}

def decide(stage: Stage, binding: Binding, verdict: Verdict, revision: Revision) -> Decision:
  match stage:
    case OutsideVerification{}: Rejected{}
    case AwaitingVerification{}:
      match binding:
        case Unbound{}: Rejected{}
        case Bound{}:
          match verdict:
            case CheckFailed{}: Failed{}
            case CheckNeedsReview{}: Review{}
            case CheckPassed{}:
              match revision:
                case Current{}: Completed{}
                case Unconfirmed{}: Review{}

def decode_stage(awaiting: Bool) -> Stage:
  match awaiting:
    case True{}: AwaitingVerification{}
    case False{}: OutsideVerification{}

def decode_binding(bound: Bool) -> Binding:
  match bound:
    case True{}: Bound{}
    case False{}: Unbound{}

def report(passed: Bool, failed: Bool) -> Verdict:
  match passed:
    case True{}: CheckPassed{}
    case False{}:
      match failed:
        case True{}: CheckFailed{}
        case False{}: CheckNeedsReview{}

def decode_verdict(+value: String) -> Verdict:
  report(String.eq(value, "pass"), String.eq(value, "fail"))

def decode_revision(current: Bool) -> Revision:
  match current:
    case True{}: Current{}
    case False{}: Unconfirmed{}

def result(decision: Decision) -> String:
  match decision:
    case Rejected{}: "rejected"
    case Completed{}: "completed"
    case Failed{}: "failed"
    case Review{}: "needs_review"

def run(values: List<String>) -> String:
  match values:
    case [program, stage, binding, verdict, revision]:
      state = decode_stage(String.eq(stage, "awaiting"))
      evidence = decode_binding(String.eq(binding, "bound"))
      checked = decode_verdict(verdict)
      source = decode_revision(String.eq(revision, "current"))
      result(decide(state, evidence, checked, source))
    case _: "rejected"

def main() -> IO(Unit):
  do IO<Unit>:
    values : List<String> <- IO.args()
    IO.print(run(values))

"""Run one verification-only regression with the settings of a saved pair."""
import argparse
import json
from pathlib import Path

from history_run import CORPUS, ROOT, SUITE, digest, prepare, run_case
from paired_run import capture_rejection, load_cases, prepare_work, source_for


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--previous", type=Path, required=True)
    parser.add_argument("--case", required=True)
    parser.add_argument("--chatgpt", action="store_true", required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--server", type=Path, default=ROOT / "target/debug/rexy-server")
    args = parser.parse_args()
    pairs = json.loads(args.previous.read_text())["pairs"]
    pair, = (p for p in pairs if p["id"] == args.case)
    settings = pair["settings"]
    args.suite, case = load_cases()[args.case]
    if (settings["model"] != args.model or settings["provider"] != "chatgpt"
            or settings["suite"] != digest(args.suite.read_bytes())):
        parser.error("Use the original model and task suite")
    args.max_calls = settings["max_calls"]
    args.timeout = settings["timeout"]
    args.server = args.server.resolve()
    args.source = source_for(args.source.resolve(), args.suite, case)
    root = args.output.resolve() / args.case / "on"
    root.parent.mkdir(mode=0o700, parents=True)
    setup = prepare if args.suite in (CORPUS, SUITE) else prepare_work
    run_case(root, case, args, verification=True, setup=setup, observer=capture_rejection(root, case))


if __name__ == "__main__":
    main()

"""Run individual matched Work sessions. Only this entry point uses account quota."""
import argparse
import json
from pathlib import Path
import shutil

from history_run import (CORPUS, DEFAULT_MAX_CALLS, HERE, ROOT, SESSION, SUITE, init_workspace, prepare, run_case,
                         save, work_digest)

WORK = HERE / "work.json"
EXTENDED = HERE / "extended.json"
PILOT = HERE / "pilot.json"


def load_cases():
    cases = {}
    for suite in (CORPUS, WORK, EXTENDED, SUITE):
        for case in json.loads(suite.read_text())["cases"]:
            if case["id"] in cases:
                raise ValueError("Duplicate case ID")
            cases[case["id"]] = (suite, case)
    return cases


def prepare_work(source, case, path):
    path.mkdir()
    for name in case["inputs"]:
        if name != Path(name).name or name.startswith("."):
            raise ValueError("Invalid input name")
        shutil.copyfile(source / case["project"] / name, path / name)
    init_workspace(path)


def source_for(source, suite, case):
    if suite == SUITE:
        return source / "justhtml"
    if suite == CORPUS:
        return source / case["project"]
    return HERE / "inputs"


def capture_rejection(root, case):
    """Keep the first failed artifact only if no subsequent tool started during capture."""
    last = 0
    captured = False

    def observe(db, sequence):
        nonlocal last, captured
        if captured or not sequence or sequence == last:
            return
        rows = db.execute("""
            SELECT sequence, bytes FROM events JOIN payloads ON digest=payload_digest
            WHERE session_id=? AND kind='verification' AND sequence>? ORDER BY sequence
        """, (SESSION, last)).fetchall()
        last = sequence
        for seq, data in rows:
            certificate = json.loads(data)
            if certificate["verdict"] != "fail":
                continue
            captured = True
            path = root / "first-failure"
            source = root / "workspace"
            before = work_digest(source, case)
            shutil.copytree(source, path, symlinks=True, ignore=shutil.ignore_patterns(".git", "__pycache__", "*.pyc"))
            if before != work_digest(path, case) or before != work_digest(source, case):
                return
            later = db.execute("""
                SELECT 1 FROM events WHERE session_id=? AND sequence>? AND kind IN ('tool_intent','tool_result')
            """, (SESSION, seq)).fetchone()
            if not later:
                save(root / "failure.json", {"sequence": seq, "work_digest": before,
                                             "evidence": certificate["evidence_digest"]})
            return
    return observe


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="Parent of any required Git clones")
    parser.add_argument("output", type=Path)
    parser.add_argument("--chatgpt", action="store_true", required=True)
    parser.add_argument("--model", required=True)
    parser.add_argument("--max-calls", type=int, default=DEFAULT_MAX_CALLS,
                        help="Worker inputs per session (default %(default)s), excluding independent reviews")
    parser.add_argument("--timeout", type=int, default=1200)
    parser.add_argument("--server", type=Path, default=ROOT / "target/debug/rexy-server")
    parser.add_argument("--cases", nargs="+", required=True)
    args = parser.parse_args()
    cases = load_cases()
    if args.max_calls < 1 or args.timeout < 1 or set(args.cases) - cases.keys():
        parser.error("Use positive limits and known IDs")
    if len(set(args.cases)) != len(args.cases):
        parser.error("Each case can run only once")
    args.server = args.server.resolve()
    output = args.output.resolve()
    output.mkdir(mode=0o700, parents=True, exist_ok=True)
    if any((output / key).exists() for key in args.cases):
        parser.error("Use fresh case directories")
    order = json.loads(PILOT.read_text())["first"]
    for key in args.cases:
        suite, case = cases[key]
        options = argparse.Namespace(**vars(args))
        options.suite = suite
        options.source = source_for(args.source, suite, case)
        setup = prepare if suite in (CORPUS, SUITE) else prepare_work
        pair = output / key
        pair.mkdir(mode=0o700)
        first = order.get(key, ("off", "on")[list(cases).index(key) % 2])
        for arm in [first, "on" if first == "off" else "off"]:
            root = pair / arm
            print(key, arm, flush=True)
            run_case(root, case, options, verification=arm == "on", setup=setup,
                     observer=capture_rejection(root, case) if arm == "on" else None)


if __name__ == "__main__":
    main()

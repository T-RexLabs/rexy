"""Run authorized ChatGPT trials on isolated snapshots of historical changes."""
import argparse
from contextlib import closing
from datetime import datetime, timezone
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import runpy
import shutil
import sqlite3
import subprocess
import sys
import tarfile
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
SUITE = HERE / "history.json"
CORPUS = HERE / "corpus.json"
SESSION = "history"
DEFAULT_MAX_CALLS = 60
sys.path.insert(0, str(ROOT / "scripts"))
rpc = runpy.run_path(str(ROOT / "scripts/trajectory-baseline.py"))
gate = runpy.run_path(str(ROOT / "scripts/task-gate-eval.py"))


def digest(data):
    return "sha256:" + hashlib.sha256(data).hexdigest()


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def git(repo, *args):
    return subprocess.check_output(["git", "-C", repo, *args])


def work_digest(workspace, case=None):
    files = {}
    expanded = case and "project" in case
    for folder in ((".",) if expanded else ("src", "tests")):
        root = workspace / folder
        if root.is_symlink() or not root.is_dir():
            raise ValueError(f"Expected a directory for {folder}")
        for path in sorted(root.rglob("*")):
            if expanded and path.relative_to(root).parts[0] == ".git":
                continue
            if path.is_symlink():
                if expanded and path.relative_to(root).parts[0] == ".venv":
                    # Record the link itself. Never follow a guest Python interpreter on the host.
                    files[str(path.relative_to(root))] = "link:" + os.readlink(path)
                    continue
                raise ValueError("Unexpected symlink in trial")
            if path.is_file() and "__pycache__" not in path.parts and path.suffix != ".pyc":
                files[str(path.relative_to(workspace))] = digest(path.read_bytes())
    return digest(json.dumps(files, sort_keys=True).encode())


def unpack(repo, revision, path):
    # No remotes, later commits or hidden reference tests in the worker checkout.
    archive = git(repo, "archive", "--format=tar", revision)
    with tarfile.open(fileobj=io.BytesIO(archive)) as files:
        files.extractall(path, filter="data")


def generated_files(case, path):
    # The source distribution normally generates this module at build time.
    if case.get("project") == "humanize":
        version = path / "src/humanize/_version.py"
        if not version.exists():
            version.write_text('__version__ = "0+local"\n')


def prepare(repo, case, path):
    if git(repo, "rev-parse", case["reference"] + "^").decode().strip() != case["base"]:
        raise ValueError("Reference must directly follow the pinned starting revision")
    unpack(repo, case["base"], path)
    generated_files(case, path)
    init_workspace(path)


def init_workspace(path):
    git(path, "init", "-q")
    git(path, "add", "-f", ".")
    git(path, "-c", "user.name=Evaluation", "-c", "user.email=eval@example.invalid",
        "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null", "commit", "-qm", "Starting state")


def database(root):
    db, = (p for p in (root / "state").glob("workspace-*.sqlite3") if "." not in p.stem)
    return closing(sqlite3.connect(db.resolve().as_uri() + "?mode=ro", uri=True))


def standard_server(server, scratch):
    """Keep these Python cases on the standard guest even beside a development build."""
    if sys.platform != "darwin":
        return server
    staging = Path(scratch) / "bin"
    staging.mkdir()
    for binary in (server, server.with_name("rexy-task-checker"), server.with_name("rexy-lua-runner")):
        shutil.copy2(binary, staging / binary.name)
    shutil.copytree(server.with_name("rexy-macos-sandbox"), staging / "rexy-macos-sandbox")
    return staging / server.name


def wait_for_result(db, server, deadline, limit, decisions, observe=None):
    """Wait across automatic retries. Stop even if a model response is still pending."""
    query = """
        SELECT (SELECT count(*) FROM events WHERE session_id=? AND kind='model_input'),
               (SELECT kind FROM events WHERE session_id=? ORDER BY sequence DESC LIMIT 1),
               (SELECT max(sequence) FROM events WHERE session_id=?),
               EXISTS(SELECT 1 FROM activations WHERE session_id=? AND status='pending')
    """
    rejected_at = None
    while time.monotonic() < deadline:
        calls, kind, sequence, pending = db.execute(query, (SESSION,) * 4).fetchone()
        if observe:
            observe(db, sequence)
        if server.process.poll() is not None:
            return "server_exit"
        if calls >= limit:
            return "call_limit"
        if kind == "run_ended" and not pending and sequence != rejected_at:
            page = server.call("session.events", {"session": SESSION, "after": sequence})
            commands = [c for c in page["commands"] if c["state"] == "pending"]
            if not commands:
                return "settled"
            for command in commands:
                server.call("command.decide", {"session": SESSION, "id": command["id"],
                                               "snapshot": command["snapshot"], "decision": "reject"})
                decisions.append(command["id"])
            rejected_at = sequence
        time.sleep(0.2)
    return "deadline"


def run_case(root, case, args, *, verification=True, setup=prepare, observer=None):
    root.mkdir(mode=0o700)
    workspace = root / "workspace"
    setup(args.source, case, workspace)
    config = root / "user.lua"
    config.write_text('return {conversation={provider="chatgpt", model=' + json.dumps(args.model)
                      + ', account="default"}, extensions={web={enabled=false}}}\n')
    trial = {
        "schema": 1, "case": case, "suite": digest(args.suite.read_bytes()),
        "verification": verification, "start_digest": work_digest(workspace, case),
        "runner": digest(Path(__file__).read_bytes()), "server": digest(args.server.read_bytes()),
        "revision": git(ROOT, "rev-parse", "HEAD").decode().strip(),
        "host": platform.platform(), "provider": "chatgpt", "model": args.model,
        "max_calls": args.max_calls, "timeout": args.timeout, "profile": "standard",
        "started": datetime.now(timezone.utc).isoformat(), "stop": "interrupted",
    }
    save(root / "trial.json", trial)
    print(case["id"], "starting", flush=True)
    env = {k: v for k, v in os.environ.items() if not k.startswith("REXY_")}
    with tempfile.TemporaryDirectory(prefix="rexy-trial-") as scratch:
        env.update(REXY_IMPROVEMENT_AUTOMATION="off", TMPDIR=scratch)
        executable = standard_server(args.server, scratch)
        server = rpc["Server"](executable, workspace, root / "state", env, ["--config", str(config)])
        session = {"session": SESSION}
        try:
            server.call("initialize", {"version": rpc["PROTOCOL_VERSION"]})
            server.call("session.open", session)
            policy = server.call("permissions.session", {**session, "profile": "standard"})
            if policy["profile"] != "standard":
                raise RuntimeError("Unexpected permission profile")
            enabled = server.call("session.verification", {**session, "enabled": verification})
            if enabled["enabled"] != verification:
                raise RuntimeError("Incorrect verification setting")
            with database(root) as db:
                start = time.monotonic()
                server.call("session.send", {**session, "message_id": case["id"], "text": case["prompt"]})
                trial["rejected_commands"] = []
                trial["stop"] = wait_for_result(db, server, start + args.timeout, args.max_calls,
                                                trial["rejected_commands"], observer)
                trial["elapsed_ms"] = round((time.monotonic() - start) * 1000)
                if trial["stop"] == "settled":
                    users, updates, _ = gate["history"](server, SESSION)
                    user, = [event for event in users if event["text"] == case["prompt"]]
                    trial["source"] = user["sequence"]
                    trial["updates"] = [u for u in updates if u["source_sequence"] == trial["source"]]
                    trial["assessment"] = gate["assessment"](server, SESSION)
        finally:
            server.close()
            trial["work_digest"] = work_digest(workspace, case)
            save(root / "trial.json", trial)
    print(case["id"], trial["stop"], [u["state"] for u in trial.get("updates", [])], flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--server", type=Path, default=ROOT / "target/debug/rexy-server")
    parser.add_argument("--chatgpt", action="store_true", required=True, help="Use the default account quota")
    parser.add_argument("--model", required=True)
    parser.add_argument("--max-calls", type=int, default=DEFAULT_MAX_CALLS,
                        help="Worker inputs per session (default %(default)s), excluding independent reviews")
    parser.add_argument("--timeout", type=int, default=1200)
    parser.add_argument("--corpus", action="store_const", const=CORPUS, default=SUITE, dest="suite",
                        help="Use the multi-project suite and a parent directory of clones")
    parser.add_argument("--cases", nargs="+")
    args = parser.parse_args()
    cases = json.loads(args.suite.read_text())["cases"]
    if args.cases and set(args.cases) - {case["id"] for case in cases}:
        parser.error("Unknown case for this suite")
    if args.max_calls < 1 or args.timeout < 1:
        parser.error("Use positive limits")
    args.server = args.server.resolve()
    output = args.output.resolve()
    output.mkdir(mode=0o700, parents=True, exist_ok=True)
    selected = [case for case in cases if not args.cases or case["id"] in args.cases]
    if any((output / case["id"]).exists() for case in selected):
        parser.error("Use a new output directory or select cases that have not run")
    for case in selected:
        options = argparse.Namespace(**vars(args))
        if args.suite == CORPUS:
            options.source = args.source / case["project"]
        run_case(output / case["id"], case, options)


if __name__ == "__main__":
    main()

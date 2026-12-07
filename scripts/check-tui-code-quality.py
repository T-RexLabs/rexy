#!/usr/bin/env python3
"""One authorized live TUI trial in a fresh Git workspace; retain all evidence."""

import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import time

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)
SESSION = "code-quality-dotnet"
PROMPT = "let's build a complete irc server using mise, .net and standard lib only"
DATABASE = "workspace-" + "[0-9a-f]" * 64 + ".sqlite3"


def events(fixture):
    return fixture.rows(
        DATABASE,
        "SELECT e.sequence,e.kind,p.bytes FROM events e JOIN payloads p "
        "ON e.payload_digest=p.digest WHERE e.session_id=? ORDER BY sequence",
        (SESSION,),
    )


def await_trial(fixture, deadline, max_calls, max_input):
    while time.monotonic() < deadline:
        rows = events(fixture)
        outputs = [json.loads(value) for _, kind, value in rows if kind == "model_output"]
        usage = [output.get("usage", {}) for output in outputs]
        input_tokens = sum(item.get("input_tokens", 0) for item in usage)
        if rows and rows[-1][1] == "run_ended":
            return json.loads(rows[-1][2]), outputs
        if len(outputs) >= max_calls or input_tokens >= max_input:
            raise RuntimeError("Authorized trial call or input budget reached")
        time.sleep(2)
    raise RuntimeError("Trial deadline reached")


def run(root, client, server, account, max_calls, max_input):
    root.mkdir()
    fixture = TERMINAL.Fixture(root, client, server, attached=False)
    project = root / "simple_irc"
    fixture.project.rename(project)
    fixture.project = project
    assert not list(project.iterdir())
    subprocess.run(["git", "init", "-q", str(project)], check=True)
    assert list(project.iterdir()) == [project / ".git"]
    config = root / "user.lua"
    config.write_text(
        'return { conversation = { provider = "chatgpt", model = "gpt-6.2-astra", account = '
        + json.dumps(account) + ' }, routing = { classifier = "gpt-6-luna", fast = "gpt-6-luna", '
        'balanced = "gpt-6.2-sol", deep = "gpt-6.2-astra" } }\n'
    )
    # Keep the authorized account's ordinary credential store. Session state
    # and workspace are isolated, and optional improvement calls are disabled.
    if "XDG_STATE_HOME" in os.environ:
        fixture.env["XDG_STATE_HOME"] = os.environ["XDG_STATE_HOME"]
    else:
        fixture.env.pop("XDG_STATE_HOME", None)
    fixture.env.update(REXY_TASK_VERIFICATION="off", REXY_IMPROVEMENT_AUTOMATION="off")
    fixture.client = [
        str(client), "--server", str(server), "--standalone",
        "--workspace", str(project), "--state-dir", str(fixture.state),
        "--session", SESSION, "--config", str(config),
        "--ui-config", str(root / "ui.lua"),
    ]
    started = time.monotonic()
    try:
        fixture.start()
        fixture.screen("Write a prompt")
        fixture.key("C-l")
        fixture.screen("Auto")
        fixture.paste("Auto")
        fixture.key("Enter")
        fixture.wait_closed("Switch model")
        fixture.submit(PROMPT)
        print(f"Submitted {SESSION}: {PROMPT}", flush=True)
        result, outputs = await_trial(fixture, started + 900, max_calls, max_input)
        elapsed = time.monotonic() - started
        report = {
            "prompt": PROMPT, "session": SESSION, "elapsed_seconds": elapsed,
            "run": result, "model_calls": len(outputs),
            "input_tokens": sum(o.get("usage", {}).get("input_tokens", 0) for o in outputs),
            "cached_input_tokens": sum(o.get("usage", {}).get("cached_input_tokens", 0) for o in outputs),
            "output_tokens": sum(o.get("usage", {}).get("output_tokens", 0) for o in outputs),
            "prompt_revisions": sorted({o["prompt_revision"] for o in outputs if o.get("prompt_revision")}),
            "final": outputs[-1]["content"] if outputs else None,
        }
        (root / "trial.json").write_text(json.dumps(report, indent=2))
        print(json.dumps(report, indent=2), flush=True)
        if result.get("status") != "succeeded":
            raise RuntimeError("Trial stopped without a successful run")
    finally:
        try:
            (root / "screen.txt").write_text(fixture.capture())
        finally:
            fixture.close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("root", type=Path)
    parser.add_argument("--account", default="default")
    parser.add_argument("--max-calls", type=int, default=32)
    parser.add_argument("--max-input", type=int, default=500_000)
    args = parser.parse_args()
    run(args.root.resolve(), args.client.resolve(), args.server.resolve(),
        args.account, args.max_calls, args.max_input)

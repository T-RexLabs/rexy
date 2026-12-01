#!/usr/bin/env python3
"""Train, export, import, and use a profile through Rexy in a private terminal."""

import argparse
from hashlib import sha256
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
from pathlib import Path
import shutil
import tempfile
import threading

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)

CASES = [
    {
        "name": "Development note",
        "prompt": "Make note.txt contain Approved followed by a newline.",
        "files": {"note.txt": "Pending\n"},
        "expected": {"note.txt": "Approved\n"},
    },
    {
        "name": "Held-out handoff",
        "prompt": "Make handoff.txt contain Ready for dispatch followed by a newline.",
        "files": {"handoff.txt": "Waiting for reviewer\n"},
        "expected": {"handoff.txt": "Ready for dispatch\n"},
    },
]
GUIDANCE = "Training profile: apply the exact requested file content before reporting completion."


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            reply = json.dumps(self.answer(request))
            common = {"id": "training-fixture", "model": "openai-fixture"}
            if request.get("stream"):
                events = [
                    {"choices": [{"index": 0, "delta": {"content": reply}}], "usage": None},
                    {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": None},
                    {"choices": [], "usage": {"prompt_tokens": 12, "completion_tokens": 8}},
                ]
                body = ("".join("data: "+json.dumps({**common, **part})+"\n\n" for part in events)
                        + "data: [DONE]\n\n").encode()
                kind = "text/event-stream"
            else:
                body = json.dumps({**common, "choices":[{"finish_reason":"stop",
                    "message":{"content": reply}}], "usage":{"prompt_tokens":12,"completion_tokens":8}}).encode()
                kind = "application/json"
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except Exception as error:
            self.server.errors.append(repr(error))
            print("Scripted model error", repr(error), flush=True)
            self.send_error(500)

    def answer(self, request):
        system = request["messages"][0]["content"]
        context = json.loads(request["messages"][1]["content"])
        session = context["session"]
        messages = context["messages"]
        if session == "training-cases":
            self.server.generation_calls += 1
            assert not context.get("turn_tools")
            return {"finish": "reply", "text": json.dumps(CASES)}
        if session == "guidance-draft":
            draft = messages[-1]["text"]
            assert "Development note" in draft
            assert "Held-out handoff" not in draft and "Ready for dispatch" not in draft
            return {"finish": "reply", "text": json.dumps({"instructions": GUIDANCE, "skills": {}})}
        if session.startswith("trained-"):
            assert GUIDANCE in system
            return {"finish": "reply", "text": "Using the verified training profile."}
        assert session == "trial", session
        message = next(message["text"] for message in messages if message["kind"] == "message")
        assert message.endswith("If unable to complete it, report the reason.")
        if GUIDANCE not in system or any(message["kind"] == "tool_result" for message in messages):
            return {"finish": "reply", "text": "VERIFIED"}
        case = next(case for case in CASES if message.startswith(case["prompt"]))
        path, expected = next(iter(case["expected"].items()))
        revision = sha256(case["files"][path].encode()).hexdigest()
        return {"finish": "turn_tools", "calls": [{"name": "workspace.edit", "arguments": {
            "path": path, "content": expected, "revision": revision, "preview": False,
        }}]}


def start(root, programs, provider):
    root.mkdir()
    fixture = TERMINAL.Fixture(root, programs / "rexy", programs / "rexy-server", attached=False)
    for name in ("REXY_MACOS_SANDBOX_DIR", "REXY_MACOS_DEV_SANDBOX_DIR", "REXY_TASK_VERIFICATION",
                 "REXY_TASK_REGISTRY", "REXY_GOAL_REGISTRY", "REXY_IMPROVEMENT_SUITE",
                 "REXY_EVALUATION_CONFIG"):
        fixture.env.pop(name, None)
    fixture.env["REXY_TEST_PROVIDER_KEY"] = "local-fixture"
    config = root / "user.lua"
    config.write_text('return { conversation = { provider = "openai", model = "openai-fixture", endpoint = '
        f'"http://127.0.0.1:{provider.server_port}/v1/chat/completions", credential_env = "REXY_TEST_PROVIDER_KEY" }} }}\n')
    fixture.client = ["/usr/bin/env", f"PATH={root/'empty'}", str(programs / "rexy"),
        "--workspace", str(fixture.project), "--state-dir", str(fixture.state),
        "--session", "bootstrap", "--ui-config", str(root / "ui.lua"), "--config", str(config)]
    fixture.start()
    return fixture


def report(fixture):
    def complete():
        rows = fixture.rows("*.improvements.sqlite3", "SELECT status,result,failure FROM training_runs ORDER BY id DESC LIMIT 1")
        if rows and rows[0][0] != "running":
            assert rows[0][0] == "completed", rows
            return json.loads(rows[0][1])
        return None

    result = fixture.wait(complete, "paired training report")
    assert result["exportable"], result
    for case in result["report"]["cases"]:
        assert case["comparison"]["baseline"]["verdict"] == "fail"
        assert case["comparison"]["candidate"]["verdict"] == "pass"
        assert case["candidate_evidence"]["precision"]["passed"] == 1
        assert case["candidate_evidence"]["verification_ms"] is not None
        assert any(record["kind"] == "bend_certificate" for record in case["candidate_evidence"]["records"])
    return result


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("bin_dir", type=Path)
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="rexy-train-") as directory, ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        root = Path(directory)
        programs = root / "app"
        programs.mkdir()
        for name in ("rexy", "rexy-server", "rexy-task-checker"):
            shutil.copy2(args.bin_dir / name, programs / name)
        provider.errors = []
        provider.generation_calls = 0
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        export = root / "portable profile"
        first = start(root / "first", programs, provider)
        try:
            first.screen("Write a prompt")
            first.submit("/train Replace the contents of a handoff note exactly as requested")
            result = report(first)
            screen = first.screen("Held-out")
            assert "Correctness pass" in screen and "Precision 1/1" in screen
            first.key("Escape")
            first.wait_closed("Training ─")
            first.submit(f"/train export 1 {export}")
            first.screen("Saved profile.json and cases.json")
            assert json.loads((export / "profile.json").read_text()) == result["profile"]
            assert json.loads((export / "cases.json").read_text()) == result["cases"]
            assert not any(first.project.iterdir())
        finally:
            first.close()
        second = start(root / "second", programs, provider)
        try:
            second.screen("Write a prompt")
            second.submit(f"/train import {export}")
            imported = report(second)
            assert imported["cases"] == result["cases"]
            second.screen("Held-out")
            second.key("Escape")
            second.wait_closed("Training ─")
            second.submit("/train use 1")
            second.screen("Training profile 1 is active in this session.")
            second.submit("Which profile is active?")
            active = second.screen("Using the verified training profile.")
            tampered = root / "tampered profile"
            shutil.copytree(export, tampered)
            cases_path = tampered / "cases.json"
            cases = json.loads(cases_path.read_text())
            cases["cases"][1]["name"] = "Changed after export"
            cases_path.write_text(json.dumps(cases))
            second.submit(f"/train import {tampered}")
            second.screen("The profile and case files must belong to the same Rexy export")
            assert second.rows("*.improvements.sqlite3", "SELECT COUNT(*) FROM training_runs") == [(1,)]
            assert provider.generation_calls == 1 and not provider.errors
            assert not any(second.project.iterdir())
            if args.evidence:
                args.evidence.mkdir(parents=True, exist_ok=True)
                (args.evidence / "training-result.json").write_text(json.dumps(result, indent=2)+"\n")
                (args.evidence / "training-screen.txt").write_text(screen)
                (args.evidence / "trained-session.txt").write_text(active)
            print("TUI training compared two cases, exported and imported the profile, then used it in a fresh session with no external executables.")
        finally:
            if args.evidence:
                (args.evidence / "second-terminal.txt").write_text(second.capture())
            second.close()
            provider.shutdown()


if __name__ == "__main__":
    main()

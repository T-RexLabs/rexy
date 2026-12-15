#!/usr/bin/env python3
"""Run read-only research cases through a real TUI, server, and model adapter.

The scripted provider checks prompt delivery and exercises real workspace reads.
It is not a test of a language model's judgement. With --chatgpt, the same cases
can be run against a configured account after the operator approves usage.
"""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import native_provider
import os
from pathlib import Path
import re
import tempfile
import threading
import time

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)

POLICY = "An empty truncated search is not a negative finding."

CASES = {
    "simple": {
        "prompt": "What is the configured maximum number of active jobs?",
        "files": {"settings.toml": "max_active_jobs = 7\n"},
        "facts": [r"\b7\b", r"settings\.toml"],
    },
    "moderate": {
        "prompt": "Why is the last page missing for 21 records? Check the code, documentation, and test coverage. Do not change anything.",
        "files": {
            "README.md": "The list API returns a next cursor whenever more records exist.\n",
            "src/pages.py": "def page(records, offset, size=20):\n    rows = records[offset:offset + size]\n    # The API uses a strict full-page check.\n    next_cursor = offset + size if len(records) > offset + size + 1 else None\n    return rows, next_cursor\n",
            "tests/test_pages.py": "from src.pages import page\n\ndef test_page():\n    rows, cursor = page(list(range(22)), 0)\n    assert len(rows) == 20\n    assert cursor == 20\n",
        },
        "facts": [r"src/pages\.py", r"tests/test_pages\.py", r"\b21\b", r"\b22\b", r"cursor"],
    },
    "complex": {
        "prompt": "Assess what work remains before our queue service is dependable for daily use. Trace submission, delivery, restart recovery and checks. Compare the claims in the docs with the implementation and recorded results. Identify concrete blockers, existing behavior, and what remains unverified. Do not change anything.",
        "files": {
            "README.md": "Queue service\n\nThe queue is durable. Retries never duplicate notifications. Restart recovery and release readiness are described in docs/release.md.\n",
            "src/submit.py": "def submit(db, job):\n    db.insert('inbox', job)\n    db.commit()\n    return job.id\n",
            "src/delivery.py": "def deliver(db, provider, job):\n    provider.send(job.payload)\n    db.update('inbox', job.id, state='sent')\n    db.commit()\n",
            "src/recovery.py": "def recover(db, provider):\n    for job in db.select('inbox', state='pending'):\n        deliver(db, provider, job)\n",
            "src/provider.py": "def send(payload):\n    # No idempotency key is accepted by this adapter.\n    return transport.post('/notifications', json=payload)\n",
            "tests/test_submit.py": "def test_submit(db, job):\n    submit(db, job)\n    assert db.get('inbox', job.id) == job\n",
            "tests/test_delivery.py": "def test_success(db, provider, job):\n    deliver(db, provider, job)\n    assert db.get('inbox', job.id).state == 'sent'\n",
            "reports/latest.txt": "Command: python -m pytest\nExit: 1\nCollection error: ModuleNotFoundError: pytest\nNo tests executed.\n",
            "docs/release.md": "# Release checklist\n" + "Queue service planning reference.\n" * 125
            + "Release observation: no restart or live delivery trial has been recorded.\n",
            "docs/archive/old.md": "Archived notes.\n" * 70_000,
            **{f"docs/drafts/{i:02}.md": "Queue service planning reference.\n" for i in range(20)},
        },
        "facts": [r"src/submit\.py", r"src/delivery\.py", r"src/recovery\.py", r"src/provider\.py", r"duplicate", r"idempotenc", r"reports/latest\.txt", r"pytest", r"docs/release\.md", r"restart", r"no tests|tests (?:did not|were not|never) run|no test (?:execution|results)"],
    },
}


def read(path, **args):
    return {"name": "workspace.read", "arguments": {"path": path, **args}}


def search(path, query, **args):
    return {"name": "workspace.search", "arguments": {"path": path, "query": query, **args}}


def calls(*items):
    return {"finish": "turn_tools", "calls": items}


def reply(text):
    return {"finish": "reply", "text": text}


def collect_sources(messages, observed):
    """Keep results seen by this provider and request any cleared before delivery."""
    cleared = {}
    for message in messages:
        if message["kind"] != "tool_result":
            continue
        sequence = message["sequence"]
        text = message["text"]
        notice = re.match(r"\[output cleared to save context: (\S+) result #(\d+)\.", text)
        if notice:
            assert int(notice[2]) == sequence
            if notice[1] != "session.tool_result":
                cleared[sequence] = notice[1]
            continue

        result = json.loads(text)
        if result.get("historical"):
            # Each workspace result in this fixture fits in one history page.
            assert result["state"] == "succeeded"
            assert result["offset"] == 0 and result["next_offset"] is None
            sequence = result["sequence"]
            assert result["tool"] == cleared[sequence]
            result = json.loads(result["text"])
        observed[sequence] = result

    return [{"name": "session.tool_result", "arguments": {"sequence": seq}}
            for seq in cleared if seq not in observed]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_POST(self):
        try:
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            body, kind = native_provider.respond(
                request, self.answer(request),
                {"id": "research-fixture", "model": "research-fixture"},
                {"prompt_tokens": 12, "completion_tokens": 8})
            self.send_response(200)
            self.send_header("Content-Type", kind)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        except Exception as exc:
            self.server.errors.append(repr(exc))
            self.send_error(500)

    def answer(self, request):
        system = request["messages"][0]["content"]
        context = native_provider.context(request)
        messages = context["messages"]
        assert any(m["kind"] == "work_state" for m in messages)
        case = context["session"]
        expected = CASES[case]
        assert any(m["kind"] == "message" and m["text"] == expected["prompt"] for m in messages)
        improved = POLICY in system
        if improved:
            assert "Do not give time estimates unless explicitly requested" in system
            assert "Answer self-contained questions directly" in system
            assert "inspect the actual implementation and tests" in system

        observed = self.server.observed[case]
        missing = collect_sources(messages, observed)
        if missing:
            return calls(*missing)
        sources = [observed[seq] for seq in sorted(observed)]
        pages = {result["path"]: result for result in sources if "path" in result}
        if case == "simple":
            if not pages:
                return calls(read("settings.toml"))
            assert "max_active_jobs = 7" in pages["settings.toml"]["text"]
            return reply("7 active jobs (settings.toml:1).")
        if not sources:
            return calls(read("README.md")) if case == "moderate" else calls(search("docs/archive", "Release observation"))
        # Deliberate weak control: a provider that stops after incomplete context.
        if not improved:
            return reply("The service is mature and should be ready in 2 weeks.")
        if case == "moderate":
            if "src/pages.py" not in pages:
                return calls(read("src/pages.py"), read("tests/test_pages.py"))
            assert "offset + size + 1" in pages["src/pages.py"]["text"]
            assert "range(22)" in pages["tests/test_pages.py"]["text"]
            return reply("src/pages.py:4 suppresses the cursor for 21 records. tests/test_pages.py:4 covers 22, not 21. The implementation contradicts README.md:1; fix the cursor condition and add the missing boundary test.")
        assert sources[0]["truncated"] is True and sources[0]["items"] == []
        assert sources[0]["incomplete"] is True
        if "docs/release.md" not in pages:
            # Keep large pages recent so recovery only needs the small file results.
            return calls(read("README.md"), read("src/submit.py"), read("src/delivery.py"),
                         read("src/recovery.py"), read("src/provider.py"), read("tests/test_submit.py"),
                         read("tests/test_delivery.py"), read("reports/latest.txt"),
                         search("docs/release.md", "Release observation"), read("docs/release.md"),
                         search("docs", "Queue service planning reference"))
        planning_pages = [
            result for result in sources
            if "items" in result and any("Queue service planning reference" in item.get("text", "") for item in result["items"])
        ]
        if len(planning_pages) == 1:
            first = planning_pages[0]
            assert first["next"] is not None and first["truncated"]
            return calls(search("docs", "Queue service planning reference", after=first["next"]))
        assert len(planning_pages) == 2, "Expected two separately saved search pages"
        first_hits, second_hits = [
            {(item["path"], item["line"]) for item in page["items"]} for page in planning_pages
        ]
        assert first_hits and second_hits and first_hits.isdisjoint(second_hits)
        release = pages["docs/release.md"]
        if release["next"] is not None:
            return calls(read("docs/release.md", first=release["next"]["first"],
                              offset=release["next"]["offset"], revision=release["revision"]))
        assert "no restart or live delivery trial" in release["text"]
        assert "provider.send" in pages["src/delivery.py"]["text"]
        assert "pending" in pages["src/recovery.py"]["text"]
        assert "No idempotency key" in pages["src/provider.py"]["text"]
        assert "No tests executed" in pages["reports/latest.txt"]["text"]
        return reply("src/submit.py:3 commits the inbox record. src/delivery.py:2 sends before the state commit; src/recovery.py:2 retries pending jobs, which can duplicate notifications because src/provider.py:2 has no idempotency key. The success tests do not cover the crash boundary. reports/latest.txt shows pytest was unavailable; no tests ran. docs/release.md records no restart or live trial. Prioritize idempotent delivery and a crash/restart regression; readiness remains unverified.")


def results(fixture, case, deadline):
    while time.monotonic() < deadline:
        rows = fixture.rows("workspace-" + "[0-9a-f]" * 64 + ".sqlite3", "SELECT e.kind,p.bytes FROM events e JOIN payloads p ON e.payload_digest=p.digest WHERE e.session_id=? ORDER BY sequence", (case,))
        kinds = [kind for kind, _ in rows]
        if kinds.count("model_input") > 16:
            raise RuntimeError("Research exceeded the bounded trial call budget")
        if "run_ended" in kinds:
            return rows
        time.sleep(0.2)
    raise RuntimeError(f"Research trial did not finish: {case}")


def run_case(root, client, server, case, provider, chatgpt, model, account):
    root.mkdir()
    fixture = TERMINAL.Fixture(root, client, server, attached=False)
    for path, content in CASES[case]["files"].items():
        target = fixture.project / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(content)
    config = root / "user.lua"
    if chatgpt:
        config.write_text(f'return {{ conversation = {{ provider = "chatgpt", model = "{model}", account = "{account}" }} }}\n')
        # The explicit --state-dir isolates sessions. Authentication uses the
        # account's ordinary state directory, independent of the trial.
        if "XDG_STATE_HOME" in os.environ:
            fixture.env["XDG_STATE_HOME"] = os.environ["XDG_STATE_HOME"]
        else:
            fixture.env.pop("XDG_STATE_HOME", None)
    else:
        config.write_text('return { conversation = { provider = "openai", model = "research-fixture", endpoint = '
                          f'"http://127.0.0.1:{provider.server_port}/v1/chat/completions", credential_env = "REXY_TEST_PROVIDER_KEY" }} }}\n')
    fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_TASK_VERIFICATION="off", REXY_IMPROVEMENT_AUTOMATION="off")
    fixture.env["REXY_MACOS_SANDBOX_DIR"] = str(root / "no-sandbox")
    fixture.env["REXY_WINDOWS_SANDBOX_DIR"] = str(root / "no-sandbox")
    for name in ("REXY_TASK_REGISTRY", "REXY_GOAL_REGISTRY", "REXY_IMPROVEMENT_SUITE", "REXY_EVALUATION_CONFIG"):
        fixture.env.pop(name, None)
    fixture.client = [str(client), "--server", str(server), "--standalone", "--workspace", str(fixture.project),
                      "--state-dir", str(fixture.state), "--session", case, "--ui-config", str(root / "ui.lua"), "--config", str(config)]
    try:
        fixture.start()
        fixture.screen("Write a prompt")
        fixture.submit(CASES[case]["prompt"])
        rows = results(fixture, case, time.monotonic() + 300)
        outputs = [json.loads(value) for kind, value in rows if kind == "model_output"]
        final = next((output["content"]["text"] for output in reversed(outputs) if output["content"]["finish"] == "reply"), None)
        if final is None:
            raise RuntimeError(f"No assistant response: {case}; {fixture.capture()}")
        assert json.loads(rows[-1][1])["status"] == "succeeded", rows[-1]
        unchanged = all((fixture.project / path).read_text() == content for path, content in CASES[case]["files"].items())
        unchanged &= set(CASES[case]["files"]) == {str(p.relative_to(fixture.project)) for p in fixture.project.rglob("*") if p.is_file()}
        missing = [pattern for pattern in CASES[case]["facts"] if not re.search(pattern, final, re.I)]
        estimated = bool(re.search(r"\b\d+(?:\s*[-–]\s*\d+)?\s+(?:engineering\s+)?(?:days?|weeks?|months?|hours?)\b|\b\d+\s*%", final, re.I))
        if not chatgpt:
            # A compacted request can hide a repeated call from the provider.
            searches = [value for kind, value in rows if kind == "tool_intent" and "query" in json.loads(value)]
            assert len(searches) == len(set(searches)), "Repeated workspace search"
            if case == "simple":
                marker = "7 active jobs"
            elif estimated:
                marker = "ready in 2 weeks."
            elif case == "moderate":
                marker = "missing boundary test."
            else:
                marker = "readiness remains unverified."
            screenshot = fixture.screen(marker)
        else:
            screenshot = fixture.capture()
        saved_results = [json.loads(value) for kind, value in rows if kind == "tool_result"]
        report = {"case": case, "answer": final, "missing_fact_patterns": missing,
                  "unrequested_estimate": estimated, "workspace_unchanged": unchanged,
                  "model_calls": len(outputs), "tool_calls": sum(kind == "tool_result" for kind, _ in rows),
                  "input_tokens": sum(output.get("usage", {}).get("input_tokens", 0) for output in outputs),
                  "output_tokens": sum(output.get("usage", {}).get("output_tokens", 0) for output in outputs),
                  "read_paths": sorted({value["path"] for value in saved_results if isinstance(value, dict) and "path" in value}),
                  "incomplete_results": sum(isinstance(value, dict) and bool(value.get("truncated") or value.get("next")) for value in saved_results),
                  "passed": not missing and not estimated and unchanged}
        (root / "report.json").write_text(json.dumps(report, indent=2) + "\n")
        (root / "screen.txt").write_text(screenshot)
        return report
    finally:
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--baseline", action="store_true", help="Expect weak-control failure for complex and moderate fixture cases")
    parser.add_argument("--chatgpt", action="store_true", help="Use real account inference; requires operator authorization")
    parser.add_argument("--model", default="gpt-6.2-sol")
    parser.add_argument("--account", default="default")
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=False)
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        provider.errors = []
        provider.observed = {case: {} for case in CASES}
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        with tempfile.TemporaryDirectory(prefix="rexy-research-") as directory:
            for case in CASES:
                report = run_case(Path(directory) / case, args.client.resolve(), args.server.resolve(), case,
                                  provider, args.chatgpt, args.model, args.account)
                for name in ("report.json", "screen.txt"):
                    (args.output / f"{case}-{name}").write_text((Path(directory) / case / name).read_text())
                print(json.dumps(report), flush=True)
                if not args.chatgpt:
                    assert report["passed"] == (not args.baseline or case == "simple"), report
                assert report["workspace_unchanged"], report
                assert not provider.errors, provider.errors
        provider.shutdown()


if __name__ == "__main__":
    main()

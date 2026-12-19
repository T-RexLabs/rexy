#!/usr/bin/env python3
"""Check opt-in semantic routing through the installed TUI path and local provider."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import threading

import native_provider

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)

SESSION = "semantic-routing"
DATABASE = "workspace-" + "[0-9a-f]" * 64 + ".sqlite3"
STEPS = [
    ("router-fixture", {"finish": "reply", "text": "fast inspect"}),
    ("fast-fixture", {"finish": "turn_tools", "calls": [
        {"name": "workspace.list", "arguments": {"path": "."}},
    ]}),
    ("fast-fixture", {"finish": "reply", "text": "First routed reply."}),
    ("router-fixture", {"finish": "reply", "text": "deep change"}),
    ("deep-fixture", {"finish": "work", "progress": {
        "objective": "Create the requested README", "findings": [],
        "next_step": "Write the README",
        "intent": {"profile": "feature", "constraints": [],
                   "steps": ["Create the README", "Check its contents"],
                   "acceptance": ["README contains the routed fixture heading"]},
    }, "calls": [
        {"name": "workspace.apply_patch", "arguments": {
            "patch": "*** Begin Patch\n*** Add File: README.md\n+# Routed fixture\n*** End Patch",
            "revisions": {}, "preview": False,
        }},
    ]}),
    ("deep-fixture", {"finish": "reply", "text": "Premature report one."}),
    ("deep-fixture", {"finish": "reply", "text": "Premature report two."}),
    ("deep-fixture", {"finish": "work", "progress": {
        "objective": "Create the requested README", "findings": [],
        "next_step": "Report the result",
        "intent": {"profile": "feature", "constraints": [],
                   "steps": ["Create the README", "Check its contents"],
                   "acceptance": ["README contains the routed fixture heading"],
                   "review": {"coverage": [{"requirement": 0, "status": "done", "checked": True,
                                            "evidence": [], "note": "Observed applied patch"}]}},
    }, "calls": []}),
    ("deep-fixture", {"finish": "reply", "text": "Second routed reply."}),
    ("fixed-fixture", {"finish": "reply", "text": "Manual reply."}),
]


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send_body(self, data, content_type):
        self.send_response(200)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        assert self.path == "/v1/models"
        models = ["fixed-fixture", "fast-fixture", "balanced-fixture", "deep-fixture"]
        self.send_body(json.dumps({"data": [{"id": model} for model in models]}).encode(),
                       "application/json")

    def do_POST(self):
        try:
            body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            model, answer = STEPS[len(self.server.requests)]
            self.server.requests.append(body)
            assert body["model"] == model, (body["model"], model)
            if model == "router-fixture":
                assert not body.get("tools") and not body.get("stream")
            else:
                names = {tool["function"]["name"] for tool in body["tools"]}
                if model == "fast-fixture":
                    if len(self.server.requests) == 3:
                        assert body["tools"] == self.server.requests[1]["tools"]
                    assert "workspace_list" in names and "tool_search" in names
                    assert "workspace_edit" not in names and "web_search" not in names
                elif model == "deep-fixture":
                    assert "workspace_edit" in names and "workspace_apply_patch" in names
                    assert "web_search" not in names
                    if len(self.server.requests) == 6:
                        assert body["tools"] == self.server.requests[4]["tools"]
                elif model == "fixed-fixture":
                    assert "workspace_edit" in names and "web_search" in names

            if answer.get("progress", {}).get("intent", {}).get("review"):
                answer = json.loads(json.dumps(answer))
                records = native_provider.context(body)["messages"]
                result = max(record["sequence"] for record in records if record["kind"] == "tool_result")
                answer["progress"]["intent"]["review"]["coverage"][0]["evidence"] = [result]
            data, content_type = native_provider.respond(
                body, answer, {"id": "route-fixture", "model": model},
                {"prompt_tokens": 10, "completion_tokens": 1},
            )
            self.send_body(data, content_type)
        except Exception as error:
            self.server.errors.append(repr(error))
            self.send_error(500)


def pick(fixture, text):
    fixture.key("C-l")
    fixture.screen("Switch model")
    fixture.paste(text)
    fixture.screen(text)
    fixture.key("Enter")
    fixture.wait_closed("Switch model")


def run(root, client, server):
    root.mkdir()
    fixture = TERMINAL.Fixture(root, client, server, attached=False)
    project = root / "simple_irc"
    fixture.project.rename(project)
    fixture.project = project
    assert not list(project.iterdir())
    subprocess.run(["git", "init", "-q", str(project)], check=True)
    assert list(project.iterdir()) == [project / ".git"]
    provider = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    provider.requests, provider.errors = [], []
    thread = threading.Thread(target=provider.serve_forever, daemon=True)
    thread.start()
    config = root / "user.lua"
    config.write_text(
        'return { conversation = { provider = "openai", model = "fixed-fixture", '
        f'endpoint = "http://127.0.0.1:{provider.server_port}/v1/chat/completions", '
        'credential_env = "REXY_TEST_PROVIDER_KEY" }, permissions = { host = false }, '
        'routing = { classifier = "router-fixture", fast = "fast-fixture", '
        'balanced = "balanced-fixture", deep = "deep-fixture" } }\n'
    )
    fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_TASK_VERIFICATION="off",
                       REXY_IMPROVEMENT_AUTOMATION="off")
    for name in ("OPENAI_API_KEY", "HARNESS_OPENAI_API_KEY", "ANTHROPIC_API_KEY",
                 "REXY_GOAL_REGISTRY", "REXY_IMPROVEMENT_SUITE", "REXY_EVALUATION_CONFIG"):
        fixture.env.pop(name, None)
    fixture.client = [
        str(client), "--server", str(server), "--standalone", "--workspace", str(project),
        "--state-dir", str(fixture.state), "--session", SESSION,
        "--config", str(config), "--ui-config", str(root / "ui.lua"),
    ]
    try:
        fixture.start()
        fixture.screen("Write a prompt")
        fixture.key("C-l")
        fixture.screen("Auto · semantic routing")
        fixture.paste("Auto")
        fixture.key("Enter")
        fixture.wait_closed("Switch model")
        fixture.submit("List the workspace.")
        fixture.screen("First routed reply.")
        fixture.screen("Auto · Fast · fast-fixture · Inspect")
        fixture.wait(lambda: fixture.rows(DATABASE,
            "SELECT status FROM runs ORDER BY id DESC LIMIT 1") == [("succeeded",)], "settled run")
        (root / "screen-fast.txt").write_text(fixture.capture())
        fixture.close()

        fixture.start()
        fixture.screen("Auto · Fast · fast-fixture · Inspect")
        fixture.submit("Create a README.md for this fixture.")
        stopped = fixture.screen("Ctrl+R Retry")
        (root / "screen-stopped.txt").write_text(stopped)
        assert "Premature report" not in stopped, stopped
        assert fixture.rows(DATABASE, "SELECT count(*) FROM model_turns WHERE suppressed=1") == [(2,)]
        fixture.key("C-r")
        resumed = fixture.screen("Second routed reply.")
        assert "Premature report" not in resumed, resumed
        assert fixture.rows(DATABASE, "SELECT count(*) FROM actions WHERE tool='workspace.apply_patch'") == [(1,)]
        assert (project / "README.md").read_text() == "# Routed fixture\n"
        fixture.screen("Auto · Deep · deep-fixture · Change")
        fixture.wait(lambda: fixture.rows(DATABASE,
            "SELECT status FROM runs ORDER BY id DESC LIMIT 1") == [("succeeded",)], "settled run")
        (root / "screen-deep.txt").write_text(fixture.capture())
        fixture.submit("/roadmap")
        fixture.screen("Reported done 1/1")
        fixture.screen("README contains the routed fixture heading")
        (root / "screen-roadmap.txt").write_text(fixture.capture())
        fixture.key("Escape")
        fixture.wait_closed("Work roadmap")
        pick(fixture, "fixed-fixture")
        fixture.submit("Manual model check.")
        fixture.screen("Manual reply.")
        assert not provider.errors, provider.errors
        assert [request["model"] for request in provider.requests] == [
            model for model, _ in STEPS
        ]
        routes = fixture.rows(DATABASE, "SELECT count(*) FROM model_routes WHERE response_digest IS NOT NULL")
        assert routes == [(2,)], routes
        schemas = {name: (len(body["tools"]), len(json.dumps(body["tools"], separators=(",", ":")).encode()))
                   for name, body in [("inspect", provider.requests[1]), ("change", provider.requests[4]),
                                      ("manual", provider.requests[-1])]}
        assert schemas["inspect"][1] < schemas["manual"][1]
        assert schemas["change"][1] < schemas["manual"][1]
        print("TUI selected Auto, narrowed Inspect tools across a tool call and restart, retried a stopped review without repeating the edit, and switched to manual.")
        print(json.dumps({"native_tool_definitions": schemas, "fields": ["count", "serialized_bytes"]}))
    finally:
        try:
            (root / "screen-last.txt").write_text(fixture.capture())
            (root / "requests.json").write_text(json.dumps(provider.requests, indent=2))
            if provider.errors:
                (root / "errors.txt").write_text("\n".join(provider.errors))
        finally:
            fixture.close()
            provider.shutdown()
            provider.server_close()
            thread.join(timeout=5)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("--root", type=Path)
    args = parser.parse_args()
    if args.root:
        run(args.root.resolve(), args.client.resolve(), args.server.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="rexy-routing-") as directory:
            run(Path(directory) / "fixture", args.client.resolve(), args.server.resolve())

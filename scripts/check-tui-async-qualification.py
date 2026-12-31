#!/usr/bin/env python3
"""Prove that work can edit before qualification completes, without changing its baseline."""

import importlib.util
import json
import native_provider
import os
from pathlib import Path
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("development_fixture", ROOT / "scripts/check-tui-work-development.py")
dev = importlib.util.module_from_spec(spec)
spec.loader.exec_module(dev)
base = dev.base

REQUEST = "Build a standard-library Go greeting command and its tests."
DONE = "Implementation complete; project tests passed."
FILES = {
    "go.mod": "module example.invalid/greeting\n\ngo 1.23\n",
    "main.go": 'package main\nimport "fmt"\nfunc greeting() string { return "Hello" }\nfunc main() { fmt.Println(greeting()) }\n',
    "main_test.go": 'package main\nimport "testing"\nfunc TestGreeting(t *testing.T) { if greeting() != "Hello" { t.Fatal("wrong greeting") } }\n',
}
PRIVATE_MARKER = "private-held-out-fixture"


def rule(source, script):
    return {"source_sequence": source, "baseline": "fails", "predicate": {
        "kind": "cli_status", "argv": ["python3", "-c", script], "directory": ".",
        "build": ["go", "build", "-o", "/tmp/fixture-greeting", "."], "exit_code": 0,
    }}


def proposal(source):
    rules = [
        rule(source, 'import subprocess; assert subprocess.check_output(["/tmp/fixture-greeting"], text=True) == "Hello\\n"'),
        rule(source, 'import subprocess; assert subprocess.check_output(["/tmp/fixture-greeting"], text=True).strip() == "Hello"'),
    ]
    return {"finish": "task_request", "source_sequence": source, "rules": rules,
            "coverage": [{"requirement_id": "greeting", "requirement": "Greeting command prints Hello",
                          "reference_sequence": source, "reference": "User request", "rule_indices": [0, 1]}]}


def patch():
    lines = ["*** Begin Patch"]
    for name, content in FILES.items():
        lines.append(f"*** Add File: {name}")
        lines.extend("+" + line for line in content.splitlines())
    lines.append("*** End Patch")
    return base.calls(dev.call("workspace.apply_patch", patch="\n".join(lines), revisions={}, preview=False))


class Provider(base.Provider):
    def answer(self, request):
        data = native_provider.context(request)
        messages = data["messages"]
        if data["session"] == "task-rule-review":
            return self.review(json.loads(messages[0]["text"]))
        assert data["session"] == "async-qualification", data["session"]
        state = json.loads(next(m["text"] for m in messages if m["kind"] == "work_state"))
        source = next(m["sequence"] for m in messages if m["kind"] == "message" and m["text"] == REQUEST)
        if not state.get("task_profile"):
            return {"finish": "task_profile", "source_sequence": source, "profile": "new_application"}
        stage = self.server.stage
        self.server.stage += 1
        print("Work stage", stage, flush=True)
        if stage == 0:
            assert not (self.server.project / "main.go").exists()
            return proposal(source)
        if stage == 1:
            pending = state["task_qualification"]
            self.server.baseline = pending["baseline_revision"]
            assert pending["rules"] == proposal(source)["rules"]
            assert pending["coverage"] == proposal(source)["coverage"]
            assert state["task_rules_available"] is False
            assert self.server.reviews == 0, "Work was blocked on review"
            return patch()
        if stage == 2:
            assert (self.server.project / "main.go").is_file()
            assert state.get("task_qualification"), state
            self.server.edited.set()
            return base.reply("Initial implementation written; qualification is pending.")
        if stage == 3:
            rejection = next(json.loads(m["text"]) for m in reversed(messages) if m["kind"] == "goal_proposal_rejected")
            assert rejection["code"] == "task_review_probe_invalid", rejection
            assert rejection["retrying"] and not rejection["unverified"], rejection
            assert rejection["rejection_class"] == "qualification"
            assert PRIVATE_MARKER not in json.dumps(data), "Private script disclosed"
            assert state["task_draft"]["rules"] == proposal(source)["rules"], state
            return proposal(source)
        if stage == 4:
            pending = state["task_qualification"]
            assert pending["baseline_revision"] == self.server.baseline
            return base.reply("Implementation ready; awaiting renewed qualification.")
        if stage == 5:
            assert not state.get("task_qualification"), state
            brief = next(json.loads(m["text"]) for m in reversed(messages) if m["kind"] == "request")
            assert brief["private_checks"] == 2, brief
            assert len(brief["public_checks"]) == 2, brief
            assert PRIVATE_MARKER not in json.dumps(data), "Private script disclosed"
            return base.calls(dev.command("go", "test", "-race", "./...", verification=True))
        if stage == 6:
            assert dev.command_results(messages)[-1]["state"] == "succeeded"
            return base.reply(DONE)
        raise AssertionError(f"Unexpected stage {stage}")

    def review(self, review):
        self.server.reviews += 1
        n = self.server.reviews
        print("Independent review", n, "baseline", review.get("baseline_revision"), flush=True)
        # Wait for work to write its code *before* sending the review decision.
        # This is the regression: synchronous qualification cannot satisfy it.
        assert self.server.edited.wait(30), "Implementation could not proceed while review was outstanding"
        assert (self.server.project / "main.go").is_file()
        assert review["baseline_revision"] == self.server.baseline, review
        assert all(x["baseline_matched"] and x["build_failed"] for x in review["baseline_observations"]), review
        source = review["source_sequence"]
        if n == 1:
            # A failed build on the old, empty snapshot used to conceal this exact
            # inline syntax error. It must be rejected before the build.
            broken = f"assert '{PRIVATE_MARKER}\r\n' == 'no'"
            rules = [rule(source, broken), review["proposed"][1]]
        elif n == 2:
            assert review["prior_draft"]["rejection"]["code"] == "task_review_probe_invalid"
            # Distinct private probe text, same authorized requirement; both executable.
            rules = [
                rule(source, f'import subprocess; text=subprocess.check_output(["/tmp/fixture-greeting"],text=True); assert text=="Hello\\n", "{PRIVATE_MARKER}"'),
                rule(source, f'import subprocess; data=subprocess.check_output(["/tmp/fixture-greeting"]); assert data==b"Hello\\n", "{PRIVATE_MARKER}"'),
            ]
        else:
            raise AssertionError(f"Unexpected review {n}")
        evaluation = {"accepted": True, "rules": rules, "coverage": review["coverage"],
                      "passing": [{"kind": "process", "exit_code": 0, "stdout": ""}] * 2,
                      "counterexamples": [[{"kind": "process", "exit_code": 1, "stdout": ""}] * 2]}
        if n == 2:
            evaluation["reconciliation"] = [{"prior_index": 0, "current_indices": [0], "reason": "Both checks retained and reviewer syntax corrected."}]
        return base.reply(json.dumps(evaluation))



class WorkFirstProvider(Provider):
    """Same job and private counterexample as the proposal-first fixture."""

    def answer(self, request):
        data = native_provider.context(request)
        messages = data["messages"]
        if data["session"] == "task-rule-review":
            return self.review(json.loads(messages[0]["text"]))
        state = json.loads(next(m["text"] for m in messages if m["kind"] == "work_state"))
        assert state["host_owned_verification"] is True
        assert not state.get("task_profile_source") and not state.get("task_rule_schema")
        assert PRIVATE_MARKER not in json.dumps(data), "Private script disclosed"
        inventory = state["host"]["verification"]["toolchains"]
        assert "dotnet" in inventory["not_provisioned_by_bundled_images"]
        assert "qualify the outcome before changing" not in request["messages"][0]["content"]
        stage = self.server.stage
        self.server.stage += 1
        print("Work stage", stage, flush=True)
        if stage == 0:
            assert not (self.server.project / "main.go").exists()
            response = patch()
            response["finish"] = "work"
            response["progress"] = {
                "objective": REQUEST,
                "next_step": "Create the bounded greeting command and tests",
                "intent": {"profile": "new_application", "constraints": ["Go standard library only"],
                           "acceptance": ["The greeting command prints Hello", "Project tests pass"]},
            }
            return response
        if stage == 1:
            assert (self.server.project / "main.go").is_file()
            pending = state["task_qualification"]
            assert pending["host_owned"] and pending["rules"] is None
            assert state["task_profile"]["profile"] == "new_application"
            assert not any(tool["name"] == "session.task_draft" for tool in data["turn_tools"])
            self.server.baseline = pending["baseline_revision"]
            self.server.edited.set()
            return base.reply("Implementation written while the independent plan is pending.")
        if stage == 2:
            assert not state.get("task_qualification"), state
            assert state["task_profile"]["profile"] == "new_application"
            assert "go" in inventory["development_detected"], inventory
            assert not state.get("task_draft") and not state.get("task_admission")
            brief = next(json.loads(m["text"]) for m in reversed(messages) if m["kind"] == "request")
            assert brief["private_checks"] == 2 and brief["public_checks"] == [], brief
            assert brief["qualification"] == {"owner":"host","attempts":2,"first_failure":"task_review_probe_invalid"}, brief
            return base.calls(dev.command("go", "test", "-race", "./...", verification=True))
        if stage == 3:
            assert dev.command_results(messages)[-1]["state"] == "succeeded"
            return base.reply(DONE)
        raise AssertionError(f"Unexpected stage {stage}")

    def review(self, review):
        self.server.reviews += 1
        n = self.server.reviews
        assert review["host_owned"] is True and review["proposed"] == []
        assert review["work_intent"]["profile"] == "new_application"
        assert review["work_intent"]["constraints"] == ["Go standard library only"]
        assert self.server.edited.wait(30), "Implementation could not proceed before review"
        assert (self.server.project / "main.go").is_file()
        assert review["baseline_revision"] == self.server.baseline
        assert review["baseline_observations"] == []
        source = review["source_sequence"]
        coverage = proposal(source)["coverage"]
        if n == 1:
            assert "host_retry" not in review
            rules = [rule(source, f"assert '{PRIVATE_MARKER}\r\n' == 'no'"), proposal(source)["rules"][1]]
        elif n == 2:
            assert review["host_retry"]["code"] == "task_review_probe_invalid", review
            assert review["host_retry"]["coverage"] == coverage
            rules = [
                rule(source, f'import subprocess; text=subprocess.check_output(["/tmp/fixture-greeting"],text=True); assert text=="Hello\\n", "{PRIVATE_MARKER}"'),
                rule(source, f'import subprocess; data=subprocess.check_output(["/tmp/fixture-greeting"]); assert data==b"Hello\\n", "{PRIVATE_MARKER}"'),
            ]
        else:
            raise AssertionError(f"Unexpected review {n}")
        return base.reply(json.dumps({
            "accepted": True, "rules": rules, "coverage": coverage,
            "passing": [{"kind": "process", "exit_code": 0, "stdout": ""}] * 2,
            "counterexamples": [
                [{"kind": "process", "exit_code": 1, "stdout": ""} if index == failed else None
                 for index in range(len(rules))]
                for failed in range(len(rules))
            ],
        }))

def run(host_owned=False):
    if os.uname().sysname != "Darwin":
        raise RuntimeError("This fixture requires the macOS development guest.")
    with tempfile.TemporaryDirectory(prefix="rexy-async-qualification-", dir="/private/tmp") as temporary:
        root = Path(temporary)
        fixture = base.TERMINAL.Fixture(root, ROOT / "target/debug/rexy", ROOT / "target/debug/rexy-server", False)
        provider = ThreadingHTTPServer(("127.0.0.1", 0), WorkFirstProvider if host_owned else Provider)
        provider.errors = []
        provider.stage = 0
        provider.reviews = 0
        provider.project = fixture.project
        provider.edited = threading.Event()
        provider.baseline = None
        config = root / "user.lua"
        config.write_text(
            f'return {{ conversation = {{provider="openai",model="research-fixture",'
            f'endpoint="http://127.0.0.1:{provider.server_port}/v1/chat/completions",'
            'credential_env="REXY_TEST_PROVIDER_KEY"}, permissions = { host = false } }\n'
        )
        fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_IMPROVEMENT_AUTOMATION="off",
                           REXY_MACOS_SANDBOX_DIR=str(ROOT / "target/debug/rexy-macos-sandbox"),
                           REXY_MACOS_DEV_SANDBOX_DIR=os.environ.get("REXY_MACOS_DEV_SANDBOX_DIR", str(ROOT / "target/debug/rexy-macos-dev-sandbox")))
        for name in ("REXY_TASK_VERIFICATION", "REXY_TASK_REGISTRY", "REXY_TASK_GATE", "REXY_GOAL_REGISTRY"):
            fixture.env.pop(name, None)
        if not host_owned:
            fixture.env["REXY_TASK_GATE"] = "proposal"
        fixture.client = [str(fixture.program), "--server", str(fixture.server), "--standalone",
                          "--workspace", str(fixture.project), "--state-dir", str(fixture.state),
                          "--session", "async-qualification", "--ui-config", str(root / "ui.lua"), "--config", str(config)]
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        try:
            fixture.start()
            fixture.screen("Write a prompt")
            if host_owned:
                # Default Work runs plainly; independent verification is an explicit session choice.
                fixture.submit("/verify-task on")
                fixture.screen("Task verification on for this session.")
            fixture.submit(REQUEST)
            deadline = time.monotonic() + 900
            while True:
                if provider.errors:
                    raise RuntimeError(provider.errors)
                records = dev.task_records(fixture)
                if records and records[-1][0] == "completed":
                    break
                if time.monotonic() >= deadline:
                    raise RuntimeError(f"Timed out: {records}")
                time.sleep(0.2)
            assert provider.stage == (4 if host_owned else 7) and provider.reviews == 2, (provider.stage, provider.reviews)
            assert len(records) == 1 and records[0][1] == "pass", records
            row = records[0]
            assert row[4] == row[5]
            execution = json.loads(row[3])
            assert execution["checker"]["engine"] == "bend" and execution["checker"]["verdict"] == "pass"
            timings = dev.session_rows(fixture, """
                SELECT e.sequence,e.kind,e.at_ms,p.bytes FROM events e JOIN payloads p ON p.digest=e.payload_digest
                WHERE e.kind IN ('message','model_output','task_qualification_started','goal_proposal_rejected','request','tool_result') ORDER BY e.sequence
            """)
            starts = [(n,t,json.loads(b)) for n,k,t,b in timings if k=="task_qualification_started"]
            if host_owned:
                assert len(starts) == 1 and starts[0][2]["host_owned"]
                assert not any(k == "goal_proposal_rejected" for _, k, _, _ in timings)
                outputs = [json.loads(b)["content"]["finish"] for _, k, _, b in timings if k == "model_output"]
                assert "task_request" not in outputs and "task_profile" not in outputs, outputs
            else:
                assert len(starts) == 2 and starts[0][2]["baseline_revision"] == starts[1][2]["baseline_revision"]
            sent = next(t for _, k, t, b in timings if k == "message" and REQUEST in str(b))
            edit = next((n,t) for n,k,t,b in timings if k=="tool_result" and json.loads(b).get("state")=="applied")
            admitted = next((n,t) for n,k,t,b in timings if k=="request")
            assert starts[0][0] < edit[0] < admitted[0], timings
            print("Time from user request to first edit:", round((edit[1] - sent)/1000, 3), "seconds")
            print("Time from baseline capture to first edit:", round((edit[1] - starts[0][1])/1000, 3), "seconds")
            print("Time from baseline capture to qualification:", round((admitted[1] - starts[0][1])/1000, 3), "seconds")
            if host_owned:
                # Wait for the run boundary, then inspect the actual completed trajectory in the TUI.
                deadline = time.monotonic() + 15
                while not dev.session_rows(fixture, "SELECT sequence FROM events WHERE kind='run_ended'"):
                    assert time.monotonic() < deadline, "Missing run boundary"
                    time.sleep(0.1)
                fixture.submit("/train")
                # The command picker completes argument-bearing commands first.
                fixture.key("Enter")
                fixture.screen("Last recorded run")
                fixture.screen("Task: verified")
            print("PASS: work before qualification, immutable baseline across revision, malformed private probe rejected, private input protected, one final Bend pass.")
        except Exception:
            print(fixture.capture(), flush=True)
            print("Provider errors:", provider.errors, flush=True)
            raise
        finally:
            fixture.close()
            provider.shutdown()
            provider.server_close()


if __name__ == "__main__":
    import sys
    run(host_owned="--host-owned" in sys.argv)

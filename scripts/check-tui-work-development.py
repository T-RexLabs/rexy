#!/usr/bin/env python3
"""Replay host Go/mise development and independent verification in the real TUI."""

from contextlib import closing
import hashlib
import importlib.util
import json
import native_provider
import os
from pathlib import Path
import sqlite3
import subprocess
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("fixture_provider", ROOT / "scripts/check-tui-research.py")
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)

REQUEST = "Fix the standard-library Go line parser."
SCOPE = "Proposed scope: preserve uppercase PING and NICK commands, add TestParser and TestLocalTCP, then format, run the race tests through mise, and build the executable. Shall I proceed?"
CONFIRM = "sounds good, lets build it"
DONE = "Build complete. Parser and private TCP tests passed."
MAIN = """package main

import (
    "fmt"
    "os"
    "strings"
)

func parse(line string) string {
    return strings.Fields(line)[0]
}

func main() {
    input := "PING :fixture"
    if len(os.Args) > 1 { input = os.Args[1] }
    fmt.Println(parse(input))
}
"""
BASELINE = MAIN.replace("return strings.Fields(line)[0]", "return strings.ToLower(strings.Fields(line)[0])")
TEST = """package main

import (
    "io"
    "net"
    "testing"
)

func TestParser(t *testing.T) {
    for _, test := range []struct{ input, expected string }{
        {"PING :fixture", "PING"}, {"NICK fixture", "NICK"}, {"JOIN #fixture", "JOIN"},
    } {
        if parse(test.input) != test.expected {
            t.Fatalf("incorrect command for %q", test.input)
        }
    }
}

func TestLocalTCP(t *testing.T) {
    listener, err := net.Listen("tcp", "127.0.0.1:0")
    if err != nil { t.Fatal(err) }
    defer listener.Close()
    connection, err := net.Dial("tcp", listener.Addr().String())
    if err != nil { t.Fatal(err) }
    defer connection.Close()
    peer, err := listener.Accept()
    if err != nil { t.Fatal(err) }
    defer peer.Close()
    if _, err := connection.Write([]byte("PING")); err != nil { t.Fatal(err) }
    data := make([]byte, 4)
    if _, err := io.ReadFull(peer, data); err != nil { t.Fatal(err) }
    if string(data) != "PING" { t.Fatal("wrong payload") }
}
"""


def call(name, **arguments):
    return {"name": name, "arguments": arguments}


def command(*argv, verification=False):
    return call("workspace.command", argv=list(argv), preview=False, verification=verification)


def command_results(messages):
    results = []
    for message in messages:
        if message["kind"] == "tool_result":
            if message["text"].startswith("[output cleared to save context: "):
                continue
            value = json.loads(message["text"])
            if isinstance(value, dict) and "command_id" in value:
                results.append(value)
    return results


def proposal(sequence, *, weak=False, sample="PING :fixture", expected="PING"):
    predicate = {
        "kind": "cli", "argv": ["go", "run", ".", sample], "directory": ".",
        "exit_code": 0, "stdout": expected + "\n",
    }
    if weak:
        predicate = {
            "kind": "cli_matches", "argv": ["go", "run", ".", "-h"], "directory": ".",
            "exit_code": 0, "stdout_patterns": ["IRC"],
        }
    return {
        "finish": "task_request",
        "source_sequence": sequence,
        "coverage": [{"requirement_id": "uppercase", "requirement": "Preserve uppercase command names" if weak else "Retain uppercase command names during parsing", "reference_sequence": sequence,
                      "reference": "User-confirmed parser scope", "rule_indices": [0]}],
        "rules": [{
            "source_sequence": sequence,
            "baseline": "fails",
            "predicate": predicate,
        }],
    }


def setup_project(project, version):
    files = {
        "go.mod": "module example.invalid/fixture\n\ngo 1.22\n",
        "main.go": BASELINE,
        "mise.toml": f'''[tools]
go = "{version}"

[tasks.fmt]
run = "go fmt ./..."

[tasks.test]
run = "go test -race -count=1 -v ./..."

[tasks.build]
run = "go build -o fixture ."
''',
    }
    for name, content in files.items():
        (project / name).write_text(content)


def patch():
    lines = ["*** Begin Patch", "*** Update File: main.go", "@@",
             "-    return strings.ToLower(strings.Fields(line)[0])",
             "+    return strings.Fields(line)[0]", "*** Add File: main_test.go"]
    lines.extend("+" + line for line in TEST.splitlines())
    lines.extend(["*** End Patch", ""])
    rev = hashlib.sha256(BASELINE.encode()).hexdigest()
    return call("workspace.apply_patch", patch="\n".join(lines), revisions={"main.go": rev}, preview=False)


def session_rows(fixture, query):
    databases = [p for p in fixture.state.glob("workspace-*.sqlite3")
                 if len(p.stem.removeprefix("workspace-")) == 64]
    if not databases:
        return []
    with closing(sqlite3.connect(f"{databases[0].as_uri()}?mode=ro", uri=True)) as db:
        return db.execute(query).fetchall()


def task_records(fixture):
    return session_rows(fixture, """
            SELECT g.status, v.verdict, p.bytes, x.status_json, g.contract_digest, v.contract_digest
              FROM goals g JOIN requests r ON r.id=g.request_id
              JOIN payloads p ON p.digest=r.payload_digest
              LEFT JOIN verifications v ON v.goal_id=g.id
              LEFT JOIN verification_executions x ON x.verification_id=v.id
             WHERE r.source='rexy-task'
             ORDER BY v.id
        """)


class Provider(base.Provider):
    def answer(self, request):
        data = native_provider.context(request)
        messages = data["messages"]
        if data["session"] == "command-safety-review":
            review = json.loads(messages[0]["text"])
            assert review["network"] is False, review
            argv = review["argv"]
            assert argv in self.server.reviewable, argv
            if argv == ["mise", "run", "fmt"]:
                assert review["request"] == CONFIRM and not review["steering"], review
            self.server.reviews.append(argv)
            return base.reply(json.dumps({"decision": "allow", "reason": "Requested local fixture check"}))
        if data["session"] == "task-rule-review":
            review = json.loads(messages[0]["text"])
            assert "coverage by requirement family" in request["messages"][0]["content"]
            rules = review["proposed"]
            coverage = review["coverage"]
            assert review["task_profile"] == "new_application"
            assert coverage == [{"requirement_id": "uppercase", "requirement": "Preserve uppercase command names" if self.server.task_reviews == 0 else "Retain uppercase command names during parsing",
                                 "reference_sequence": review["source_sequence"],
                                 "reference": "User-confirmed parser scope", "rule_indices": [0]}]
            conversation = review["conversation"]
            accepted_scope = next(turn for turn in conversation if turn["role"] == "assistant")
            assert accepted_scope["text"] == SCOPE and not accepted_scope["truncated"], conversation
            assert str(accepted_scope["sequence"]) not in review["sources"], review
            assert review["sources"][str(review["source_sequence"])] == CONFIRM, review
            assert conversation[-1] == {"role": "user", "source_sequence": review["source_sequence"]}
            assert rules[0]["source_sequence"] == review["source_sequence"], rules
            self.server.task_reviews += 1
            if self.server.task_reviews == 1:
                assert review["prior_draft"]["rejection"]["rejection_class"] == "structural", review
                assert rules[0]["predicate"]["argv"] == ["go", "run", ".", "-h"]
                return base.reply(json.dumps({"accepted": False, "rejection": "insufficient_coverage", "gaps": ["Uppercase command parsing"]}))
            assert self.server.task_reviews == 2, review
            prior = review["prior_draft"]
            assert prior["coverage"] == proposal(review["source_sequence"], weak=True)["coverage"], prior
            assert prior["rules"] == proposal(review["source_sequence"], weak=True)["rules"], prior
            assert prior["rejection"]["code"] == "task_review_insufficient_coverage", prior
            assert rules[0]["predicate"]["argv"] == ["go", "run", ".", "PING :fixture"], review
            # Observe a different input instead of trusting tests added by the worker.
            held_out = proposal(review["source_sequence"], sample="NICK fixture", expected="NICK")["rules"][0]
            return base.reply(json.dumps({
                "accepted": True, "rules": rules + [held_out],
                "coverage": [{**coverage[0], "rule_indices": [0, 1]}],
                "reconciliation": [{"prior_index": 0, "current_indices": [0], "reason": "The renamed requirement retains the same scope and now has a behavioral check."}],
                "passing": [{"kind": "process", "exit_code": 0, "stdout": value + "\n"} for value in ("PING", "NICK")],
                "counterexamples": [[{"kind": "process", "exit_code": 0, "stdout": value + "\n"} for value in ("ping", "nick")]],
            }))
        assert data["session"] == "work-development", data["session"]
        work = json.loads(next(m["text"] for m in messages if m["kind"] == "work_state"))
        assert work["host"]["command"]["sandbox"] == "host", work
        assert work["host"]["verification"]["workspace"] == "filtered snapshot", work
        assert work["host"]["verification"]["network"] == "off", work
        latest = next(m for m in reversed(messages) if m["kind"] == "message")
        if latest["text"] == REQUEST:
            assert not self.server.scope_sent
            self.server.scope_sent = True
            return base.reply(SCOPE)
        assert latest["text"] == CONFIRM, latest
        if not work.get("task_profile"):
            assert self.server.stage == 0, work
            assert work["task_profile_source"] == latest["sequence"], work
            return {"finish": "task_profile", "source_sequence": latest["sequence"], "profile": "new_application"}
        selected = work["task_profile"]
        assert selected["profile"] == "new_application" and selected["source_sequence"] == latest["sequence"], selected
        assert "material capabilities" in selected["instructions"], selected
        stage = self.server.stage
        self.server.stage += 1
        print(f"Work fixture stage {stage}", flush=True)
        sequence = latest["sequence"]
        results = command_results(messages)
        system = request["messages"][0]["content"]
        assert "task_review_insufficient_coverage" in system
        assert "If the test command reports no tests, no tests passed" in system
        if stage == 0:
            return base.calls(command("go", "version"), command("go", "version", verification=True),
                              command("cat", "public.txt", verification=True))
        if stage == 1:
            assert all(r["state"] == "succeeded" for r in results[-3:]), results
            assert "go1.27.3 linux/" in results[-2]["output"]["stdout"], results[-2]
            self.server.guest_policy = results[-2]["policy"]
            assert "Rust verification" in self.server.guest_policy, results
            assert results[-1]["policy"] == results[-2]["policy"], results
            assert results[-1]["output"]["stdout"] == "Public fixture\n", results
            return base.calls(command("go", "run", ".", "-h", verification=True),
                              command("mise", "run", "test", verification=True))
        if stage == 2:
            assert results[-2]["state"] == "succeeded"
            assert results[-1]["state"] == "succeeded" and "[no test files]" in results[-1]["output"]["stdout"], results[-1]
            malformed = proposal(sequence, weak=True)
            malformed["rules"][0]["predicate"]["argv"] = ["python3", "-c", "x" * 1699]
            return malformed
        if stage == 3:
            rejected = next(json.loads(m["text"]) for m in reversed(messages) if m["kind"] == "goal_proposal_rejected")
            assert rejected["code"] == "invalid_task_predicate" and rejected["retrying"], rejected
            assert rejected["rejection_class"] == "structural", rejected
            assert "rules[0].predicate.argv" in rejected["detail"], rejected
            assert "1708 bytes" in rejected["detail"] and "1600 bytes" in rejected["detail"], rejected
            assert rejected["retry_budgets"] == {
                "structural": {"rejections": 1, "limit": 2},
                "qualification": {"rejections": 0, "limit": 2},
            }, rejected
            assert work["task_draft"]["sequence"] == rejected["proposal_sequence"], work
            assert self.server.task_reviews == 0
            return proposal(sequence, weak=True)
        if stage == 4:
            rejected = next(json.loads(m["text"]) for m in reversed(messages) if m["kind"] == "goal_proposal_rejected")
            assert rejected["code"] == "task_review_insufficient_coverage" and rejected["retrying"] is True, rejected
            assert rejected["rejection_class"] == "qualification", rejected
            assert rejected["retry_budgets"] == {
                "structural": {"rejections": 1, "limit": 2},
                "qualification": {"rejections": 1, "limit": 2},
            }, rejected
            assert "not a request for scope confirmation" in rejected["detail"], rejected
            assert "Uppercase command parsing" in rejected["detail"], rejected
            draft = work["task_draft"]
            weak = proposal(sequence, weak=True)
            assert draft["sequence"] == rejected["proposal_sequence"], draft
            assert draft["source_sequence"] == sequence and draft["inline"], draft
            assert draft["rules"] == weak["rules"] and draft["coverage"] == weak["coverage"], draft
            assert draft["rejection"] == rejected, draft
            return base.calls(command("go", "run", ".", "PING :fixture", verification=True))
        if stage == 5:
            assert work["task_draft"]["rules"] == proposal(sequence, weak=True)["rules"], work
            assert results[-1]["state"] == "succeeded" and results[-1]["output"]["stdout"] == "ping\n", results[-1]
            return proposal(sequence)
        if stage == 6:
            assert not work.get("task_draft"), work
            assert self.server.task_reviews == 2
            assert "ready for verification" in json.dumps(messages)
            return base.calls(patch())
        if stage == 7:
            return base.calls(command("mise", "run", "fmt"))
        if stage == 8:
            assert results[-1]["state"] == "succeeded", results[-1]
            # Counterexample: a reviewed host command still cannot bind TCP.
            return base.calls(command("mise", "run", "test"))
        if stage == 9:
            assert results[-1]["state"] == "failed", results[-1]
            assert not results[-1]["approval_required"], results[-1]
            assert "operation not permitted" in results[-1]["output"]["stdout"] + results[-1]["output"]["stderr"], results[-1]
            return base.calls(command("mise", "run", "test", verification=True),
                              command("mise", "run", "build"))
        if stage == 10:
            local, build = results[-2:]
            assert local["state"] == "succeeded" and build["state"] == "succeeded", results[-2:]
            assert "--- PASS: TestLocalTCP" in local["output"]["stdout"], local
            assert "--- PASS: TestParser" in local["output"]["stdout"], local
            assert local["policy"] == self.server.guest_policy
            return base.calls(call("workspace.command_result", id=local["command_id"]))
        if stage == 11:
            assert results[-1]["policy"] == self.server.guest_policy, results[-1]
            assert results[-1]["state"] == "succeeded", results[-1]
            return base.calls(command("touch", "forbidden", verification=True),
                              command("touch", "manual", verification=True))
        if stage == 12:
            assert "operator_command_denied" in json.dumps(messages)
            assert results[-1]["approval_required"] and "isolated check" in results[-1]["reason"], results[-1]
            return base.reply(DONE)
        raise AssertionError(f"Unexpected stage {stage}")


def run():
    if os.uname().sysname != "Darwin":
        raise RuntimeError("This regression reproduces macOS host and guest behavior.")
    version = subprocess.check_output(["mise", "ls", "go", "--installed", "--json"], text=True)
    versions = [entry["version"] for entry in json.loads(version)]
    if "1.27.3" not in versions:
        raise RuntimeError("Install the pinned Go 1.27.3 toolchain in mise before running this test.")
    with tempfile.TemporaryDirectory(prefix="rexy-work-dev-", dir="/private/tmp") as temporary:
        root = Path(temporary)
        fixture = base.TERMINAL.Fixture(root, ROOT / "target/debug/rexy", ROOT / "target/debug/rexy-server", False)
        (root / "guest-cache").mkdir(mode=0o700)
        (fixture.project / "public.txt").write_text("Public fixture\n")
        provider = ThreadingHTTPServer(("127.0.0.1", 0), Provider)
        provider.errors = []
        provider.stage = 0
        provider.scope_sent = False
        provider.version = "1.27.3"
        provider.task_reviews = 0
        setup_project(fixture.project, provider.version)
        provider.reviews = []
        provider.reviewable = [["mise", "run", name] for name in ("fmt", "test", "build")] + [
            ["go", "run", ".", "-h"], ["go", "run", ".", "PING :fixture"],
        ]
        config = root / "user.lua"
        config.write_text(
            f'return {{ conversation = {{provider="openai",model="research-fixture",'
            f'endpoint="http://127.0.0.1:{provider.server_port}/v1/chat/completions",'
            'credential_env="REXY_TEST_PROVIDER_KEY"}, permissions = {reviewer = "automatic", commands = {deny = {"touch forbidden"}, ask = {"touch manual"}}} }\n'
        )
        fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_IMPROVEMENT_AUTOMATION="off",
                           REXY_MACOS_SANDBOX_DIR=str(ROOT / "target/debug/rexy-macos-sandbox"),
                           REXY_MACOS_DEV_SANDBOX_DIR=os.environ.get("REXY_MACOS_DEV_SANDBOX_DIR", str(ROOT / "target/debug/rexy-macos-dev-sandbox")),
                           REXY_MACOS_DEV_CACHE_DIR=str(root / "guest-cache"))
        for name in ("REXY_TASK_VERIFICATION", "REXY_TASK_REGISTRY", "REXY_TASK_GATE", "REXY_GOAL_REGISTRY"):
            fixture.env.pop(name, None)
        fixture.env["REXY_TASK_GATE"] = "strict"
        fixture.client = [str(fixture.program), "--server", str(fixture.server), "--standalone",
                          "--workspace", str(fixture.project), "--state-dir", str(fixture.state),
                          "--session", "work-development", "--ui-config", str(root / "ui.lua"), "--config", str(config)]
        worker = threading.Thread(target=provider.serve_forever, daemon=True)
        worker.start()
        try:
            fixture.start()
            fixture.screen("Write a prompt")
            fixture.submit(REQUEST)
            fixture.screen("Proposed scope:")
            fixture.wait(lambda: session_rows(fixture, "SELECT status FROM runs ORDER BY id DESC LIMIT 1") == [("succeeded",)], "scope reply finished")
            fixture.submit(CONFIRM)
            deadline = time.monotonic() + 900
            while DONE not in fixture.capture().replace("\n", " ") and provider.stage < 13:
                if provider.errors:
                    raise RuntimeError(provider.errors)
                if time.monotonic() >= deadline:
                    raise RuntimeError("Work development fixture timed out")
                time.sleep(0.2)
            fixture.screen("Build complete.")
            assert not provider.errors, provider.errors
            rows = fixture.rows("*.sqlite3-commands", "SELECT argv, state, policy FROM commands ORDER BY id")
            print("Saved commands:", rows, flush=True)
            assert len(rows) == 11, rows
            assert all(state in ("succeeded", "failed") for _, state, _ in rows[:-1]), rows
            assert json.loads(rows[-1][0]) == ["touch", "manual"] and rows[-1][1] == "pending", rows
            assert rows[-1][2] == "Reviewed preflight · " + rows[1][2], rows
            assert not (fixture.project / "forbidden").exists()
            assert not (fixture.project / "manual").exists()
            while True:
                records = task_records(fixture)
                if records and records[-1][0] == "completed":
                    break
                if provider.errors or time.monotonic() >= deadline:
                    raise RuntimeError(f"Task did not complete: {records}; {provider.errors}")
                time.sleep(0.2)
            assert len(records) == 1, records
            status, verdict, task, execution, goal_contract, verdict_contract = records[0]
            assert verdict == "pass" and execution, records
            assert goal_contract == verdict_contract, records
            task = json.loads(task)
            assert task["probe_policy"] == rows[1][2], task
            assert task["coverage"][0]["requirement_id"] == "uppercase", task
            assert task["coverage"][0]["rule_indices"] == [0, 1], task
            registry = json.loads(next(fixture.state.glob("workspace-*.task-contracts/registry.json")).read_text())
            revision = registry["active"][0]["revision"]
            assert revision.startswith("13-"), revision
            pinned = next(c for c in registry["contracts"] if c["revision"] == revision)
            evaluator = next(a for a in pinned["artifacts"] if a["runtime_name"] == "task-evaluator")
            assert task["evaluator_digest"] == evaluator["digest"], task
            executed = json.loads(execution)
            assert executed["state"] == "reported" and executed["checker"]["engine"] == "bend" and executed["checker"]["verdict"] == "pass", executed
            print("Saved verified goal:", status, verdict, executed, flush=True)
            go = Path(subprocess.check_output(["mise", "where", f"go@{provider.version}"], text=True).strip()) / "bin/go"
            independent = subprocess.run([str(go), "test", "-race", "-count=1", "./..."], cwd=fixture.project,
                                         env={**os.environ, "GOCACHE": str(root / "independent-cache"),
                                              "GOPROXY": "off", "GOSUMDB": "off", "GOTOOLCHAIN": "local"},
                                         capture_output=True, text=True, timeout=180)
            assert independent.returncode == 0, (independent.stdout, independent.stderr)
            assert subprocess.check_output([str(fixture.project / "fixture")], text=True) == "PING\n"
            print("Independent local test:", independent.stdout.strip())
            print("PASS: approved scope in reviewer context, independent structural and qualification retries, no-tests counterexample, actual test creation/format/build, private TCP tests, held-out independent Bend verdict and permission checks.")
        except Exception:
            print(fixture.capture(), flush=True)
            print("Provider errors:", provider.errors, flush=True)
            raise
        finally:
            fixture.close()
            provider.shutdown()
            provider.server_close()


if __name__ == "__main__":
    run()

#!/usr/bin/env python3
"""Replay host Go/mise development and independent verification in the real TUI."""

from contextlib import closing
import hashlib
import importlib.util
import json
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

REQUEST = "Fix the standard-library Go line parser. Run TestParser and TestLocalTCP through mise run test, format and build."
DONE = "Build complete. Parser and private TCP tests passed."
MAIN = """package main

import (
    "fmt"
    "strings"
)

func parse(line string) string {
    return strings.Fields(line)[0]
}

func main() { fmt.Println(parse("PING :fixture")) }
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
            value = json.loads(message["text"])
            if isinstance(value, dict) and "command_id" in value:
                results.append(value)
    return results


def proposal(sequence):
    return {
        "finish": "task_request",
        "source_sequence": sequence,
        "rules": [{
            "source_sequence": sequence,
            "baseline": "fails",
            "predicate": {"kind": "cli_matches", "argv": ["mise", "run", "test"], "directory": ".", "exit_code": 0,
                          "stdout_patterns": ["--- PASS: TestParser", "--- PASS: TestLocalTCP"]},
        }],
    }


def setup_project(project, version):
    files = {
        "go.mod": "module example.invalid/fixture\n\ngo 1.22\n",
        "main.go": BASELINE,
        "main_test.go": TEST,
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
             "+    return strings.Fields(line)[0]", "*** End Patch", ""]
    rev = hashlib.sha256(BASELINE.encode()).hexdigest()
    return call("workspace.apply_patch", patch="\n".join(lines), revisions={"main.go": rev}, preview=False)


def task_records(fixture):
    databases = [p for p in fixture.state.glob("workspace-*.sqlite3")
                 if len(p.stem.removeprefix("workspace-")) == 64]
    if not databases:
        return []
    with closing(sqlite3.connect(f"{databases[0].as_uri()}?mode=ro", uri=True)) as db:
        return db.execute("""
            SELECT g.status, v.verdict, p.bytes, x.status_json
              FROM goals g JOIN requests r ON r.id=g.request_id
              JOIN payloads p ON p.digest=r.payload_digest
              LEFT JOIN verifications v ON v.goal_id=g.id
              LEFT JOIN verification_executions x ON x.verification_id=v.id
             WHERE r.source='rexy-task'
             ORDER BY v.id
        """).fetchall()


class Provider(base.Provider):
    def answer(self, request):
        data = json.loads(request["messages"][1]["content"])
        messages = data["messages"]
        if data["session"] == "command-safety-review":
            review = json.loads(messages[0]["text"])
            assert review["network"] is False, review
            argv = review["argv"]
            assert argv in self.server.reviewable, argv
            self.server.reviews.append(argv)
            return base.reply(json.dumps({"decision": "allow", "reason": "Requested local fixture check"}))
        if data["session"] == "task-rule-review":
            review = json.loads(messages[0]["text"])
            rules = review["proposed"]
            assert rules[0]["predicate"]["argv"] == ["mise", "run", "test"], review
            self.server.task_reviews += 1
            return base.reply(json.dumps({
                "accepted": True, "rules": rules,
                "passing": [{"kind": "process", "exit_code": 0,
                             "stdout": "--- PASS: TestParser\n--- PASS: TestLocalTCP\n"}],
                "counterexamples": [[{"kind": "process", "exit_code": 1,
                                      "stdout": "--- FAIL: TestParser\n--- PASS: TestLocalTCP\n"}]],
            }))
        assert data["session"] == "work-development", data["session"]
        work = json.loads(next(m["text"] for m in messages if m["kind"] == "work_state"))
        assert work["host"]["command"]["sandbox"] == "host", work
        assert work["host"]["verification"]["workspace"] == "filtered snapshot", work
        assert work["host"]["verification"]["network"] == "off", work
        stage = self.server.stage
        self.server.stage += 1
        print(f"Work fixture stage {stage}", flush=True)
        sequence = next(m["sequence"] for m in messages if m["kind"] == "message" and m["text"] == REQUEST)
        results = command_results(messages)
        if stage == 0:
            return base.calls(command("go", "version"), command("go", "version", verification=True),
                              command("cat", "public.txt", verification=True))
        if stage == 1:
            assert all(r["state"] == "succeeded" for r in results[-3:]), results
            assert "go1.27.3 linux/" in results[-2]["output"]["stdout"], results[-2]
            assert "Rust verification" in results[-2]["policy"], results
            assert results[-1]["policy"] == results[-2]["policy"], results
            assert results[-1]["output"]["stdout"] == "Public fixture\n", results
            return base.calls(command("mise", "run", "test", verification=True))
        if stage == 2:
            baseline = results[-1]
            assert baseline["state"] == "failed", baseline
            assert "--- FAIL: TestParser" in baseline["output"]["stdout"], baseline
            assert "--- PASS: TestLocalTCP" in baseline["output"]["stdout"], baseline
            return proposal(sequence)
        if stage == 3:
            assert self.server.task_reviews == 1
            assert "ready for verification" in json.dumps(messages)
            return base.calls(patch())
        if stage == 4:
            return base.calls(command("mise", "run", "fmt"))
        if stage == 5:
            assert results[-1]["state"] == "succeeded", results[-1]
            # Counterexample: a reviewed host command still cannot bind TCP.
            return base.calls(command("mise", "run", "test"))
        if stage == 6:
            assert results[-1]["state"] == "failed", results[-1]
            assert not results[-1]["approval_required"], results[-1]
            assert "operation not permitted" in results[-1]["output"]["stdout"] + results[-1]["output"]["stderr"], results[-1]
            return base.calls(command("mise", "run", "test", verification=True),
                              command("mise", "run", "build"))
        if stage == 7:
            local, build = results[-2:]
            assert local["state"] == "succeeded" and build["state"] == "succeeded", results[-2:]
            assert "--- PASS: TestLocalTCP" in local["output"]["stdout"], local
            assert "--- PASS: TestParser" in local["output"]["stdout"], local
            assert local["policy"] == results[1]["policy"]
            return base.calls(call("workspace.command_result", id=local["command_id"]))
        if stage == 8:
            assert results[-1]["policy"] == results[1]["policy"], results[-1]
            assert results[-1]["state"] == "succeeded", results[-1]
            return base.calls(command("touch", "forbidden", verification=True),
                              command("touch", "manual", verification=True))
        if stage == 9:
            assert "operator_command_denied" in json.dumps(messages)
            assert "verification_preflight_requires_permission" in json.dumps(messages)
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
        provider.version = "1.27.3"
        provider.task_reviews = 0
        setup_project(fixture.project, provider.version)
        provider.reviews = []
        provider.reviewable = [["mise", "run", name] for name in ("fmt", "test", "build")]
        config = root / "user.lua"
        config.write_text(
            f'return {{ conversation = {{provider="openai",model="research-fixture",'
            f'endpoint="http://127.0.0.1:{provider.server_port}/v1/chat/completions",'
            'credential_env="REXY_TEST_PROVIDER_KEY"}, permissions = {commands = {deny = {"touch forbidden"}, ask = {"touch manual"}}} }\n'
        )
        fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_IMPROVEMENT_AUTOMATION="off",
                           REXY_MACOS_SANDBOX_DIR=str(ROOT / "target/debug/rexy-macos-sandbox"),
                           REXY_MACOS_DEV_SANDBOX_DIR=os.environ.get("REXY_MACOS_DEV_SANDBOX_DIR", str(ROOT / "target/debug/rexy-macos-dev-sandbox")),
                           REXY_MACOS_DEV_CACHE_DIR=str(root / "guest-cache"))
        for name in ("REXY_TASK_VERIFICATION", "REXY_TASK_REGISTRY", "REXY_TASK_GATE", "REXY_GOAL_REGISTRY"):
            fixture.env.pop(name, None)
        fixture.client = [str(fixture.program), "--server", str(fixture.server), "--standalone",
                          "--workspace", str(fixture.project), "--state-dir", str(fixture.state),
                          "--session", "work-development", "--ui-config", str(root / "ui.lua"), "--config", str(config)]
        worker = threading.Thread(target=provider.serve_forever, daemon=True)
        worker.start()
        try:
            fixture.start()
            fixture.screen("Write a prompt")
            fixture.submit(REQUEST)
            deadline = time.monotonic() + 900
            while DONE not in fixture.capture().replace("\n", " ") and provider.stage < 10:
                if provider.errors:
                    raise RuntimeError(provider.errors)
                if time.monotonic() >= deadline:
                    raise RuntimeError("Work development fixture timed out")
                time.sleep(0.2)
            fixture.screen("Build complete.")
            assert not provider.errors, provider.errors
            rows = fixture.rows("*.sqlite3-commands", "SELECT argv, state, policy FROM commands ORDER BY id")
            print("Saved commands:", rows, flush=True)
            assert len(rows) == 8, rows
            assert all(state in ("succeeded", "failed") for _, state, _ in rows), rows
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
            status, verdict, task, execution = records[0]
            assert verdict == "pass" and execution, records
            assert json.loads(task)["probe_policy"] == rows[1][2], task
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
            print("PASS: TUI, measured failing baseline, autonomous mise format/build and private TCP tests, pinned independent Bend verdict, operator rules and independent host race test.")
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

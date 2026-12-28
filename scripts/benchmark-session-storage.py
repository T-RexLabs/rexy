#!/usr/bin/env python3
"""Measure a disposable, offline Rexy workspace and verify its archive round trip."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import sqlite3
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns, sleep

from session_storage import archive, restore, require


@contextlib.contextmanager
def server(binary, root, state):
    env = dict(os.environ, TMPDIR=str(root), REXY_TASK_VERIFICATION="off",
               REXY_IMPROVEMENT_AUTOMATION="off")
    with subprocess.Popen([binary, "--workspace", root / "project", "--state-dir", state,
                           "--offline", "--offline-delay-ms", "0"],
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env) as process:
        def call(method, **params):
            request = dict(jsonrpc="2.0", id=1, method=method, params=params or None)
            process.stdin.write(json.dumps(request) + "\n")
            process.stdin.flush()
            reply = json.loads(process.stdout.readline())
            require("result" in reply, str(reply.get("error")))
            return reply["result"]
        try:
            call("initialize", version=7)
            yield call
        finally:
            process.stdin.close()
            try:
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.terminate()


def seed(binary, root, state, sessions, events):
    with server(binary, root, state) as call:
        call("session.open", session="main")
        main = next(state.glob("offline-*.sqlite3-broker-lock")).with_suffix(".sqlite3")
        try:
            archive(main, root / "busy")
        except BlockingIOError:
            pass
        else:
            raise RuntimeError("archive accepted a live server")
        call("session.send", session="main", message_id="seed", text=":read sample.txt")
        for _ in range(200):
            page = call("session.events", session="main", after=0)
            if "sample value" in json.dumps(page):
                break
            sleep(.05)
        else:
            raise RuntimeError("offline worker did not read the fixture")
    # Use one real saved payload for every synthetic message. This exercises
    # row count and lookup latency without simulating model output volume.
    with contextlib.closing(sqlite3.connect(main)) as db, db:
        db.execute("PRAGMA foreign_keys=ON")
        owner, digest = db.execute("SELECT actor,payload_digest FROM events WHERE kind='message' LIMIT 1").fetchone()
        for index in range(1, sessions):
            name = f"synthetic-{index}"
            db.execute("INSERT INTO sessions(id,owner) VALUES(?,?)", (name, owner))
            run = db.execute("""INSERT INTO runs(session_id,token,started_at_ms,expires_at_ms,ended_at_ms,status)
                VALUES(?,?,1,2,2,'succeeded')""", (name, name)).lastrowid
            db.execute("""WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<?)
                INSERT INTO events(session_id,sequence,schema_version,run_id,kind,actor,at_ms,payload_digest)
                SELECT ?,i,1,?,'message',?,i,? FROM n""", (events, name, run, owner, digest))
    return main


def measure(action, samples=1):
    timings = []
    for _ in range(samples):
        start = perf_counter_ns()
        result = action()
        timings.append((perf_counter_ns()-start)/1e6)
    return round(median(timings), 2), result


def measure_history(call, session):
    def search(**filters):
        return call("workspace.history.search", session=session, query=dict(query="sample", **filters))

    scoped_ms, scoped = measure(lambda: search(session=session), 7)
    findings = scoped["findings"]
    require(findings and all(item["source"]["session"] == session for item in findings),
            "missing or unrelated session history")
    source = findings[0]["source"]
    read_ms, saved = measure(lambda: call("workspace.history.read", session=session, source=source), 7)
    require(saved["source"] == source and "sample.txt" in saved["excerpt"], "wrong saved event")

    commands_ms, commands = measure(lambda: search(kind="command"), 7)
    require(not commands["findings"] and not commands["partial"], "unexpected command history")
    search_ms, results = measure(search, 7)
    require(results["findings"], "missing workspace history")
    return dict(session_search_ms=scoped_ms, event_read_ms=read_ms,
                command_search_ms=commands_ms, workspace_search_ms=search_ms)


def benchmark(binary, sessions, events):
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp).resolve()
        state = root / "state"
        project = root / "project"
        project.mkdir()
        (project / "sample.txt").write_text("sample value\n", encoding="utf-8")
        main = seed(binary, root, state, sessions, events)
        saved = root / "archive"
        restored = root / "restored"
        backup_ms, manifest = measure(lambda: archive(main, saved))
        restore_ms, _ = measure(lambda: restore(saved, restored))
        with server(binary, root, restored) as call:
            catalog_ms, catalog = measure(lambda: call("session.catalog"), 7)
            require(len(catalog) == sessions, "catalog mismatch")
            name = "synthetic-1"
            open_ms, _ = measure(lambda: call("session.open", session=name, recent=True), 7)
            history_ms, page = measure(lambda: call("session.events", session=name, after=max(0, events-20)), 7)
            require(page["events"], "missing synthetic history")
            timings = measure_history(call, name)
            call("session.open", session="main")
            require("sample value" in json.dumps(call("session.events", session="main", after=0)),
                    "lost original tool result")
        return dict(sessions=sessions, events=sum(s["events"] for s in manifest["sessions"]),
                    archive_bytes=sum((saved / path).stat().st_size for path in manifest["files"]),
                    archive_ms=backup_ms, restore_ms=restore_ms, catalog_ms=catalog_ms,
                    open_recent_ms=open_ms, history_ms=history_ms, **timings)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, default=Path("target/debug/rexy-server"))
    parser.add_argument("--sessions", type=int, default=100)
    parser.add_argument("--events", type=int, default=1000, help="per synthetic session")
    args = parser.parse_args()
    require(args.sessions >= 2 and args.events > 0, "use at least two sessions and one event")
    print(json.dumps(benchmark(args.server.resolve(), args.sessions, args.events), indent=2))

#!/usr/bin/env python3
"""Scroll a long reply while a loopback provider is still streaming it."""

import argparse
import base64
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import importlib.util
import json
import shlex
from pathlib import Path
import tempfile
import threading
import time

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)


def lines(first, last):
    return "".join(f"Streaming row {number:02}\n\n" for number in range(first, last + 1))


# Keep the viewport assertions on short rows, beyond the old 24 KiB cutoff.
PREFIX = "".join(f"Section {i} — A long reply with Unicode and Markdown. **Read this row.**\n\n"
                 for i in range(900))
FINAL = "Final streamed reply."


class Provider(BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def chunk(self, choices, usage=None):
        data = {"id": "scroll-fixture", "model": "scroll-fixture", "choices": choices, "usage": usage}
        self.wfile.write(("data: " + json.dumps(data) + "\n\n").encode())
        self.wfile.flush()

    def do_POST(self):
        try:
            request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            assert request["stream"]
            self.send_response(200)
            self.send_header("Content-Type", "text/event-stream")
            self.end_headers()
            first = PREFIX + lines(1, 40)
            self.chunk([{"index": 0, "delta": {"content": first}}])
            assert self.server.release_more.wait(30), "The next chunk was not requested"
            self.chunk([{"index": 0, "delta": {"content": lines(41, 55)}}])
            self.server.more_sent.set()
            assert self.server.release_final.wait(30), "The final chunk was not requested"
            self.chunk([{"index": 0, "delta": {"content": FINAL}, "finish_reason": "stop"}])
            self.chunk([], {"prompt_tokens": 10, "completion_tokens": 160})
            self.wfile.write(b"data: [DONE]\n\n")
            self.wfile.flush()
        except Exception as error:
            self.server.errors.append(repr(error))


def streamed_rows(screen):
    return [line.strip() for line in screen.splitlines() if line.strip().startswith("Streaming row")]


def wheel(fixture, down):
    # SGR mouse wheel input enters the real crossterm mouse-event path.
    button = 65 if down else 64
    fixture.tm("send-keys", "-l", "--", f"\x1b[<{button};12;10M")


def wait_screen(fixture, predicate, label):
    def visible():
        screen = fixture.capture()
        return screen if predicate(screen) else None

    return fixture.wait(visible, label)


def check(fixture, provider):
    fixture.screen("Write a prompt")
    fixture.submit("Generate a long reply")
    initial = fixture.screen("Streaming row 40")
    assert "Final streamed reply." not in initial
    wheel(fixture, False)
    scrolled = wait_screen(fixture, lambda screen: "Streaming row 35" in screen and "Streaming row 40" not in screen,
                           "earlier live draft rows")
    assert "Reply streaming" in scrolled
    fixture.key("PageUp")
    older = wait_screen(fixture, lambda screen: streamed_rows(screen) and streamed_rows(screen) != streamed_rows(scrolled),
                        "page up in the live draft")
    assert "Streaming row 35" not in older
    provider.release_more.set()
    assert provider.more_sent.wait(10)
    # The client polls the server for drafts every 200 ms. Check the viewport
    # through several refreshes before permitting the final chunk.
    for _ in range(5):
        time.sleep(0.2)
        assert streamed_rows(fixture.capture()) == streamed_rows(older)
    fixture.key("PageDown")
    fixture.screen("Streaming row 35")
    wheel(fixture, True)
    updated = fixture.screen("Streaming row 55")
    assert "Final streamed reply." not in updated
    wheel(fixture, False)
    before_final = wait_screen(fixture, lambda screen: "Streaming row 55" not in screen and "Streaming row 50" in screen,
                               "scroll back from the extended draft")
    provider.release_final.set()
    finished = fixture.screen("New reply · Ctrl+End Latest")
    # The work status row can disappear when the run ends, making room for
    # more rows below the viewport. The previously visible rows must not move.
    previous_rows = streamed_rows(before_final)
    assert streamed_rows(finished)[:len(previous_rows)] == previous_rows, (before_final, finished)
    assert "Final streamed reply." not in finished
    fixture.key("C-End")
    latest = fixture.screen("Final streamed reply.")
    fixture.key("C-q")
    fixture.wait(lambda: fixture.tm("display-message", "-p", "#{pane_dead}").strip() == "1",
                 "standalone client shutdown")
    fixture.tm("respawn-pane")
    reopened = fixture.screen(FINAL)
    assert "[Display limit reached]" not in reopened

    # Capture the actual OSC 52 write in this isolated, detached tmux session.
    capture = fixture.project.parent / "terminal-output"
    fixture.tm("pipe-pane", "cat > " + shlex.quote(str(capture)))
    fixture.submit("/copy-reply")
    expected = (PREFIX + lines(1, 55) + FINAL).encode()
    clipboard = b"\x1b]52;c;" + base64.b64encode(expected) + b"\x07"
    fixture.wait(lambda: capture.exists() and clipboard in capture.read_bytes(),
                 "the complete saved reply in the terminal clipboard sequence")
    assert not provider.errors, provider.errors
    return {"first-draft": initial, "scrolled": scrolled, "page-up": older,
            "stream-followed": updated, "completed-while-scrolled": finished, "latest": latest, "reopened": reopened}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="rexy-scroll-") as directory, ThreadingHTTPServer(("127.0.0.1", 0), Provider) as provider:
        root = Path(directory)
        provider.release_more = threading.Event()
        provider.more_sent = threading.Event()
        provider.release_final = threading.Event()
        provider.errors = []
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        fixture = TERMINAL.Fixture(root, args.client.resolve(), args.server.resolve(), attached=False)
        # Exercise OSC 52 without changing the operator's Mac clipboard.
        fixture.env["SSH_TTY"] = "/dev/fixture"
        fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_TASK_VERIFICATION="off",
                           REXY_IMPROVEMENT_AUTOMATION="off", REXY_MACOS_SANDBOX_DIR=str(root / "absent"),
                           REXY_WINDOWS_SANDBOX_DIR=str(root / "absent"))
        for name in ("REXY_TASK_REGISTRY", "REXY_GOAL_REGISTRY", "REXY_IMPROVEMENT_SUITE", "REXY_EVALUATION_CONFIG"):
            fixture.env.pop(name, None)
        config = root / "user.lua"
        config.write_text('return { conversation = { provider = "openai", model = "scroll-fixture", endpoint = '
                          f'"http://127.0.0.1:{provider.server_port}/v1/chat/completions", credential_env = "REXY_TEST_PROVIDER_KEY" }} }}\n')
        fixture.client = [str(args.client.resolve()), "--server", str(args.server.resolve()), "--standalone",
                          "--workspace", str(fixture.project), "--state-dir", str(fixture.state),
                          "--session", "scrolling", "--ui-config", str(root / "ui.lua"), "--config", str(config)]
        try:
            fixture.start()
            screens = check(fixture, provider)
            if args.evidence:
                args.evidence.mkdir(parents=True, exist_ok=True)
                for name, screen in screens.items():
                    (args.evidence / f"{name}.txt").write_text(screen)
            print("Scrolled a long draft, followed completion, reopened the session and copied the full reply.")
        finally:
            provider.release_more.set()
            provider.release_final.set()
            fixture.close()
            provider.shutdown()


if __name__ == "__main__":
    main()

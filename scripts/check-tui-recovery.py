#!/usr/bin/env python3
"""Exercise Rexy recovery through an isolated tmux terminal and a native command."""

import argparse
from contextlib import closing
import os
from pathlib import Path
import shlex
import signal
import sqlite3
import subprocess
import sys
import tempfile
import time


def supervisor_directory(prefix):
    # TMPDIR includes the fixture root. Leave room for the supervisor socket on macOS.
    parent = "/private/tmp" if sys.platform == "darwin" else None
    return tempfile.TemporaryDirectory(prefix=prefix, dir=parent)


class Fixture:
    def __init__(self, root, client, server, attached):
        self.tmux = ["tmux", "-S", str(root / "tmux.sock"), "-f", "/dev/null"]
        self.program = client
        self.project = root / "project"
        self.project.mkdir()
        self.state = root / "state"
        self.endpoint = root / "broker.sock"
        self.broker = None
        self.attached = attached
        self.server = server
        # Recovery is checked with the native sandbox, so host commands stay off.
        config = root / "sandboxed.lua"
        config.write_text("return { permissions = { host = false } }\n")
        self.options = [
            "--offline", "--offline-delay-ms", "8500", "--config", str(config),
            "--workspace", str(self.project), "--state-dir", str(self.state),
        ]
        ui = root / "ui.lua"
        ui.write_text("return {}\n")
        self.client = [str(client), "--session", "recovery", "--ui-config", str(ui)]
        if attached:
            self.client += ["--attach", str(self.endpoint)]
        else:
            self.client += ["--server", str(server), *self.options]
        self.env = {**os.environ, "XDG_STATE_HOME": str(root / "client"), "TMPDIR": str(root)}
        self.env.pop("REXY_MACOS_DEV_SANDBOX_DIR", None)
        self.env.pop("REXY_MACOS_DEV_CACHE_DIR", None)

    def tm(self, *args):
        return subprocess.check_output(self.tmux + list(args), text=True, env=self.env)

    def start(self):
        if self.attached:
            self.start_broker()
        self.tm("new-session", "-d", "-x", "110", "-y", "35", "exec " + shlex.join(self.client))
        self.tm("set-option", "-w", "remain-on-exit", "on")

    def start_broker(self):
        self.broker = subprocess.Popen(
            [str(self.server), *self.options, "--listen", str(self.endpoint)], env=self.env
        )
        self.wait(self.endpoint.is_socket, "fixture socket")

    def stop_broker(self):
        if self.broker is not None:
            self.broker.kill()
            self.broker.wait(timeout=10)
            self.endpoint.unlink()
            return

        parent = self.tm("display-message", "-p", "#{pane_pid}").strip()
        processes = subprocess.check_output(["ps", "-ax", "-o", "pid=,ppid=,command="], text=True)
        children = [
            int(pid)
            for pid, ppid, command in (line.split(maxsplit=2) for line in processes.splitlines())
            if ppid == parent
            and command.startswith(str(self.server) + " ")
            and f"--workspace {self.project} --state-dir {self.state}" in command
        ]
        if len(children) != 1:
            raise RuntimeError(f"Expected one fixture broker child, found {children}")
        os.kill(children[0], signal.SIGKILL)

    def close(self):
        subprocess.run(
            [*self.tmux, "kill-server"], env=self.env, check=False, stderr=subprocess.DEVNULL
        )
        if self.broker is not None and self.broker.poll() is None:
            self.broker.kill()
            self.broker.wait(timeout=10)
        if not self.attached:
            # A client may have started the shared supervisor for this state directory.
            subprocess.run(
                [str(self.program), "server", "stop", "--all", "--state-dir", str(self.state)],
                env=self.env, check=False, stdout=subprocess.DEVNULL,
            )

    def wait(self, predicate, label):
        deadline = time.monotonic() + 45
        while time.monotonic() < deadline:
            if result := predicate():
                return result
            time.sleep(0.1)
        raise RuntimeError(f"Timed out waiting for {label}")

    def capture(self):
        return self.tm("capture-pane", "-p")

    def screen(self, text):
        def shown():
            contents = self.capture()
            return contents if text in contents else None

        return self.wait(shown, text)

    def key(self, key):
        self.tm("send-keys", key)

    def wait_closed(self, text):
        self.wait(lambda: text not in self.capture(), f"{text} to close")

    def paste(self, text):
        self.tm("set-buffer", "-b", "fixture", "--", text)
        self.tm("paste-buffer", "-b", "fixture", "-p")

    def submit(self, text):
        self.paste(text)
        self.key("Enter")

    def rows(self, pattern, query, values=()):
        paths = list(self.state.glob(pattern))
        if not paths:
            return []
        with closing(sqlite3.connect(f"{paths[0].as_uri()}?mode=ro", uri=True)) as db:
            return db.execute(query, values).fetchall()

    def commands(self):
        return self.rows("*.sqlite3-commands", "SELECT id, state FROM commands")

    def user_count(self, prompt):
        rows = self.rows(
            "offline-*.sqlite3",
            "SELECT COUNT(*) FROM events JOIN payloads ON digest=payload_digest "
            "WHERE kind='message' AND CAST(bytes AS TEXT)=?",
            (prompt,),
        )
        return rows[0][0]

    def command_output(self):
        self.key("F2")
        self.screen("Commands ─")
        self.key("Enter")
        self.screen("rexy-recovery-result")
        self.key("F2")
        self.wait_closed("Commands ─")


def check_recovery(fixture):
    fixture.screen("Write a prompt")
    fixture.submit(':exec {"argv":["/bin/sh","-c","sleep 3; printf %s rexy-recovery-$(printf result)"]}')
    fixture.wait(lambda: fixture.commands() == [(1, "running")], "running command")
    first_follow_up = "While the command runs"
    fixture.submit(first_follow_up)
    fixture.wait(lambda: fixture.commands() == [(1, "succeeded")], "saved command result")
    fixture.command_output()
    fixture.screen(f"Received: {first_follow_up}")

    fixture.submit("Hold the session")
    fixture.screen("Waiting for")
    fixture.key("C-c")
    fixture.screen("Paused after")
    fixture.submit("Durable queued prompt")
    fixture.screen("1 queued")
    draft = "Keep this composer draft"
    fixture.paste(draft)
    fixture.key("Left")
    fixture.screen(draft)
    fixture.key("C-g")
    fixture.screen("1 waiting")
    fixture.key("Enter")
    fixture.screen("Edit queued prompt")
    fixture.paste(" with unsent edits")
    queued_edit = "Durable queued prompt with unsent edits"
    fixture.screen(queued_edit)

    fixture.stop_broker()
    fixture.screen("Disconnected")
    if fixture.attached:
        fixture.start_broker()
    fixture.key("C-r")
    fixture.screen(queued_edit)
    fixture.screen("Paused after")
    fixture.wait_closed("Updating queue…")
    fixture.tm("resize-window", "-x", "78", "-y", "27")
    fixture.screen(queued_edit)
    fixture.tm("resize-window", "-x", "110", "-y", "35")
    fixture.key("Enter")
    fixture.screen("Prompt updated")
    fixture.screen("1 waiting")
    fixture.key("Escape")
    fixture.wait_closed("Queued prompts")
    fixture.screen(draft)
    fixture.key("X")
    fixture.screen("Keep this composer drafXt")
    fixture.key("BSpace")
    fixture.screen(draft)
    fixture.command_output()

    fixture.key("C-r")
    fixture.screen(f"Received: {queued_edit}")
    expected = ([(1, "succeeded")], 1, 1, 0)
    observed = (
        fixture.commands(),
        fixture.user_count(first_follow_up),
        fixture.user_count(queued_edit),
        fixture.user_count(draft),
    )
    if observed != expected:
        raise RuntimeError(f"Unexpected recovery counts: {observed}")
    print("Recovered the queue edit, composer text and cursor, and one saved command result.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    parser.add_argument("--attached", action="store_true")
    args = parser.parse_args()
    with supervisor_directory("rexy-recovery-") as directory:
        fixture = Fixture(Path(directory).resolve(), args.client.resolve(), args.server.resolve(), args.attached)
        try:
            fixture.start()
            check_recovery(fixture)
        except RuntimeError as error:
            print(fixture.capture())
            raise SystemExit(str(error)) from error
        finally:
            fixture.close()


if __name__ == "__main__":
    main()

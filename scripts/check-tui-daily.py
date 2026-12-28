#!/usr/bin/env python3
"""Check prompt recall, reviewed nested creation/reverse, and workspace trust in tmux."""

import argparse
import importlib.util
import json
import os
from pathlib import Path
import tempfile

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)


def offline_check(fixture):
    fixture.screen("Write a prompt")
    first, second = "First typed line", "Second typed line"
    fixture.paste(first)
    fixture.key("C-j")
    fixture.paste(second)
    screen = fixture.screen(second)
    assert not any(first in row and second in row for row in screen.splitlines()), screen
    assert fixture.user_count(first) == 0
    assert fixture.user_count(first + "\n" + second) == 0
    fixture.key("Enter")
    fixture.wait(lambda: fixture.user_count(first + "\n" + second) == 1, "multiline prompt saved")
    fixture.screen(f"Received: {first}")
    prompt = "Recall this exact prompt"
    fixture.submit(prompt)
    fixture.wait(lambda: fixture.user_count(prompt) == 1, "saved prompt")
    fixture.screen(f"Received: {prompt}")
    fixture.screen("Write a follow-up")
    fixture.submit("/usage")
    fixture.screen("Saved conversation responses:")
    fixture.key("Escape")
    fixture.wait_closed("Session usage")
    fixture.tm("set-option", "-s", "set-clipboard", "on")

    def copied(text):
        names = fixture.tm("list-buffers", "-F", "#{buffer_name}").splitlines()
        return any(fixture.tm("show-buffer", "-b", name).rstrip("\n") == text for name in names)

    # Select a substring of the saved reply using SGR mouse coordinates.
    reply = f"Received: {prompt}"
    screen = fixture.screen(reply)
    row, line = next((y, line) for y, line in enumerate(screen.splitlines(), 1) if reply in line)
    start = line.index("exact") + 1
    end = start + len("exact") - 1
    fixture.tm("send-keys", "-l", "--",
               f"\x1b[<0;{start};{row}M\x1b[<32;{end};{row}M\x1b[<0;{end};{row}m")
    fixture.key("C-c")
    fixture.wait(lambda: copied("exact"), "copied transcript selection in tmux")
    fixture.submit("/copy-reply")
    fixture.wait(lambda: copied(reply), "copied assistant reply in tmux")
    fixture.submit("/recall-prompt")
    fixture.wait(lambda: any(prompt in row for row in fixture.capture().splitlines()[-7:]), "recalled composer")
    assert fixture.user_count(prompt) == 1
    fixture.tm("send-keys", "-N", str(len(prompt)), "BSpace")
    fixture.submit(":edit " + json.dumps({"path": "nested/module/note.txt", "content": "first\n"}))
    pending = lambda: fixture.rows("*.sqlite3-edits", "SELECT id, state FROM edits WHERE state='pending'")
    original = fixture.wait(pending, "pending nested edit")[0][0]
    file = fixture.project / "nested/module/note.txt"
    assert not file.exists()
    fixture.key("F3")
    # The database can show a pending edit before the client receives its row.
    fixture.screen(f"› #{original}  Needs approval  nested/module/note.txt")
    fixture.key("Enter")
    screen = fixture.screen("A Apply")
    assert f"#{original}" in screen and not file.exists(), screen
    fixture.key("a")
    fixture.wait(file.is_file, "applied nested edit")
    assert file.read_text() == "first\n"
    fixture.key("F3")
    # An ordinary conversation has no verification event to create a task card.
    fixture.wait_closed("Edits ─")
    fixture.submit("/task-result")
    fixture.screen("E Task edits")
    fixture.key("e")
    fixture.screen(f"#{original} nested/module/note.txt")
    fixture.key("Enter")
    fixture.screen("first")
    fixture.key("Escape")
    fixture.screen("R Prepare reverse")
    fixture.key("F3")
    fixture.screen("Edits ─")
    fixture.key("Escape")
    fixture.screen("R Prepare reverse")
    fixture.key("Escape")
    fixture.screen("E Task edits")
    fixture.key("Escape")
    fixture.wait_closed("Task details")
    fixture.submit(f"/revert-edit {original}")
    inverse = fixture.wait(pending, "pending reverse edit")[0][0]
    assert inverse != original and file.read_text() == "first\n"
    fixture.wait(lambda: f"› #{inverse}" in fixture.capture(), "selected reverse edit")
    fixture.key("Enter")
    screen = fixture.screen("A Apply")
    assert f"#{inverse}" in screen, screen
    fixture.key("a")
    fixture.wait(lambda: not file.exists(), "applied reverse edit")
    assert fixture.rows("*.sqlite3-edits", "SELECT state FROM edits ORDER BY id") == [
        ("applied",), ("applied",)
    ]
    print("Copied the reply to tmux, recalled a prompt without sending, and created and reversed a nested file through reviewed edits.")


def history_check(fixture):
    fixture.screen("Write a prompt")
    for number in range(6):
        if number:
            fixture.submit("/new-session")
            fixture.screen("Write a prompt")
        fixture.submit(f"Session number {number}")
        fixture.screen(f"Received: Session number {number}")
        fixture.screen("Write a follow-up")
    fixture.close()
    fixture.client[fixture.client.index("--session") + 1] = "session-eeeeeeeeee"
    fixture.start()
    fixture.screen("Write a prompt")
    fixture.tm("resize-window", "-x", "80", "-y", "17")
    fixture.key("C-s")
    screen = fixture.screen("F5  New session")
    assert "› Session number 5" in screen and "1/6" in screen, screen
    fixture.key("Enter")
    fixture.screen("Received: Session number 5")
    print("Cold-start session history opened at the newest conversation without the empty session.")


def permissions_check(fixture):
    fixture.screen("Write a prompt")
    fixture.submit("/permissions")
    fixture.screen("› Standard · active")
    fixture.screen("Enter Apply")
    fixture.key("Down")
    screen = fixture.screen("› Trusted")
    assert "Standard · active" in screen, screen
    fixture.key("Escape")
    fixture.wait_closed("Permissions ─")
    fixture.submit("/permissions")
    fixture.screen("› Standard · active")
    fixture.key("Down")
    fixture.key("Enter")
    fixture.screen("› Trusted · active")
    fixture.key("Escape")
    fixture.wait_closed("Permissions ─")
    fixture.close()
    fixture.start()
    fixture.screen("Write a prompt")
    fixture.tm("resize-window", "-x", "42", "-y", "16")
    fixture.submit("/permissions")
    fixture.screen("› Trusted · active")
    fixture.key("Up")
    fixture.key("Up")
    fixture.key("Enter")
    fixture.screen("› Restricted · active")
    fixture.key("Down")
    fixture.key("Enter")
    fixture.screen("› Standard · active")
    print("Changed all three permission profiles in the dialog, cancelled a selection and verified persistence after restart.")


def cli_grant_check(fixture, root):
    home = root / "home"
    tool = home / ".local/bin/rxfixture"
    tool.parent.mkdir(parents=True)
    tool.write_text('#!/bin/sh\ntest -r "$HOME/.rxfixture/login"\n')
    tool.chmod(0o755)
    (home / ".rxfixture").mkdir()
    (home / ".rxfixture/login").write_text("fixture")
    fixture.env["HOME"] = str(home)
    (root / "sandboxed.lua").write_text("return {}\n")
    fixture.client += ["--standalone"]
    fixture.start()
    fixture.screen("Write a prompt")
    fixture.submit("! --user-config rxfixture run view 1")
    fixture.wait(lambda: fixture.commands() == [(1, "pending")], "first request")
    fixture.submit("/permissions")
    fixture.screen("› Standard · active")
    fixture.key("Down")
    fixture.key("Enter")
    fixture.screen("› Trusted · active")
    fixture.key("Escape")
    fixture.key("F2")
    fixture.screen("› #1  Optional review")
    fixture.key("Enter")
    fixture.screen("T Trust tool")
    fixture.key("t")
    fixture.screen("Trust rxfixture in this workspace?")
    fixture.key("Escape")
    fixture.screen("T Trust tool")
    assert fixture.commands() == [(1, "pending")]
    fixture.key("t")
    fixture.screen("Enter Trust in workspace")
    fixture.key("Enter")
    fixture.wait(lambda: fixture.commands() == [(1, "succeeded")], "approved command")
    fixture.key("F2")
    fixture.wait_closed("Review command")
    fixture.submit("! --user-config rxfixture jobs list")
    fixture.wait(lambda: (2, "succeeded") in fixture.commands(), "workspace grant")
    fixture.submit("/permissions untrust rxfixture")
    fixture.screen("Removed workspace trust for rxfixture")
    fixture.submit("! --user-config rxfixture jobs list")
    fixture.wait(lambda: (3, "pending") in fixture.commands(), "revocation")
    print("Switched with a pending command, cancelled and confirmed tool trust, reused it and revoked it.")


def steering_check(fixture):
    fixture.screen("Write a prompt")
    first = "Current work"
    later = "Independent follow-up"
    steer = "Correction to current work"
    fixture.submit(first)
    fixture.screen("Waiting for")
    fixture.submit("/queue-next " + later)
    fixture.screen("1 queued")
    fixture.key("C-g")
    fixture.screen("After current: " + later)
    fixture.key("Escape")
    fixture.wait_closed("Queued prompts")
    assert fixture.user_count(later) == 0
    fixture.submit("/steer " + steer)
    fixture.screen("Received: " + steer)
    fixture.screen("Received: " + later)
    rows = fixture.rows("offline-*.sqlite3", "SELECT e.run_id,CAST(p.bytes AS TEXT) FROM events e JOIN payloads p ON p.digest=e.payload_digest WHERE e.kind='message' ORDER BY e.sequence")
    assert [row[1] for row in rows] == [first, steer, later], rows
    assert rows[0][0] == rows[1][0] and rows[1][0] != rows[2][0], rows
    print("Steering reached the current run; the held follow-up entered a later run.")


def trust_check(fixture, root):
    other = root / "other"
    other.mkdir()
    config = root / "user.lua"
    # No model call is needed for the setup/switch checks.
    config.write_text('return { conversation = { provider = "openai", model = "trust-fixture", endpoint = "http://127.0.0.1:1/v1/chat/completions", credential_env = "REXY_TEST_PROVIDER_KEY" } }\n')
    fixture.env.update(REXY_TEST_PROVIDER_KEY="local-fixture", REXY_TASK_VERIFICATION="off",
                       REXY_IMPROVEMENT_AUTOMATION="off")
    fixture.client = [str(fixture.program), "--server", str(fixture.server), "--standalone",
                      "--workspace", str(fixture.project), "--state-dir", str(fixture.state),
                      "--session", "trust", "--ui-config", str(root / "ui.lua"), "--config", str(config)]
    fixture.client.append("--trust-workspace")
    fixture.start()
    fixture.screen("Write a prompt")
    fixture.key("F1")
    fixture.screen("Project settings  enabled")
    fixture.key("F1")
    fixture.submit(f"/switch {other}")
    fixture.wait(lambda: "other" in fixture.capture() and "Write a prompt" in fixture.capture(), "untrusted workspace")
    fixture.key("F1")
    fixture.screen("Project settings  disabled")
    fixture.key("F1")
    fixture.submit(f"/switch {fixture.project}")
    fixture.wait(lambda: "project" in fixture.capture() and "Write a prompt" in fixture.capture(), "trusted workspace")
    fixture.key("F1")
    fixture.screen("Project settings  enabled")
    fixture.close()
    fixture.client.pop()
    fixture.start()
    fixture.screen("Write a prompt")
    fixture.key("F1")
    fixture.screen("Project settings  enabled")
    fixture.close()
    fixture.client.append("--forget-workspace-trust")
    fixture.start()
    fixture.screen("Write a prompt")
    fixture.key("F1")
    fixture.screen("Project settings  disabled")
    print("Explicit workspace trust survives switch and restart; an unrelated workspace stays untrusted; revocation disables it.")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    checks = [history_check, permissions_check, offline_check, steering_check, trust_check]
    if os.environ.get("REXY_TEST_HOST_CONFINEMENT"):
        checks.append(cli_grant_check)
    for check in checks:
        with tempfile.TemporaryDirectory(prefix="rexy-daily-") as directory:
            root = Path(directory)
            fixture = TERMINAL.Fixture(root, args.client.resolve(), args.server.resolve(), attached=False)
            try:
                if check is offline_check:
                    # Check OSC 52 in tmux without changing the operator's Mac clipboard.
                    fixture.env["SSH_TTY"] = "/dev/fixture"
                if check not in (trust_check, cli_grant_check):
                    fixture.client = [str(fixture.program), "--server", str(fixture.server), "--offline",
                                      "--standalone", "--workspace", str(fixture.project), "--state-dir",
                                      str(fixture.state), "--session", "daily", "--ui-config", str(root / "ui.lua")]
                    if check is steering_check:
                        fixture.client += ["--offline-delay-ms", "8500"]
                    fixture.start()
                    check(fixture)
                else:
                    check(fixture, root)
            except Exception:
                print(fixture.capture())
                raise
            finally:
                fixture.close()


if __name__ == "__main__":
    main()

#!/usr/bin/env python3
"""Exercise embedded, native tmux and narrow-terminal editor links with real Neovim."""

import argparse
import importlib.util
import json
from pathlib import Path
import tempfile
import shutil

SPEC = importlib.util.spec_from_file_location(
    "terminal_fixture", Path(__file__).with_name("check-tui-recovery.py")
)
TERMINAL = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(TERMINAL)

EDITOR = "nvim -u NONE -i NONE -n"
REPLY = "Received: Open file"


def rendered(fixture, pane):
    return fixture.tm("capture-pane", "-p", "-t", pane)


def visible(fixture, pane, text):
    return fixture.wait(lambda: text in rendered(fixture, pane), text)


def click(fixture, owner, label, drag=False):
    screen = rendered(fixture, owner)
    row, line = next((y, line) for y, line in enumerate(screen.splitlines())
                     if label in line and "[" + label + "]" not in line)
    x, y = line.index(label) + 1, row + 1
    sequence = f"\x1b[<0;{x};{y}M"
    if drag:
        x += 3
        sequence += f"\x1b[<32;{x};{y}M"
    fixture.tm("send-keys", "-t", owner, "-l", "--", sequence + f"\x1b[<0;{x};{y}m")


def enter(fixture, pane, command):
    fixture.tm("send-keys", "-t", pane, "-l", "--", command)
    fixture.tm("send-keys", "-t", pane, "Enter")


def inspect_editor(fixture, pane, observation):
    enter(fixture, pane,
          ':call writefile([json_encode([getcwd(),expand("%:p"),getpid(),&columns,&lines,'
          'getbufvar($REXY_EDITOR_FILE,"&modified")])],$REXY_EDITOR_OBSERVATION.".tmp")'
          '|call rename($REXY_EDITOR_OBSERVATION.".tmp",$REXY_EDITOR_OBSERVATION)')
    fixture.wait(observation.exists, "Neovim buffer and terminal size")
    result = json.loads(observation.read_text())
    observation.unlink()
    return result


def check(root, client, server, mode, configured=True, generic=False):
    fixture = TERMINAL.Fixture(root, client, server, attached=False)
    fixture.client += ["--standalone"]
    if mode == "embedded":
        fixture.client[:0] = ["env", "-u", "TMUX", "-u", "TMUX_PANE"]
    fixture.client[fixture.client.index("--offline-delay-ms") + 1] = "20"
    directory = fixture.project / "sub"
    directory.mkdir()
    target = directory / "two words.txt"
    target.write_text("editor fixture text\n")
    second = directory / "next | file's.txt"
    second.write_text("second fixture text\n")
    observation = root / "observation"
    editor = "vim -Nu NONE -i NONE -n" if generic else EDITOR
    fixture.env.update(VISUAL=editor if configured else "", EDITOR="",
                       XDG_CONFIG_HOME=str(root / "config"), XDG_DATA_HOME=str(root / "data"),
                       NVIM_LOG_FILE=str(root / "nvim.log"), REXY_EDITOR_FILE=str(target.resolve()),
                       REXY_EDITOR_OBSERVATION=str(observation))
    owner = None
    try:
        fixture.start()
        owner = fixture.tm("display-message", "-p", "#{pane_id}").strip()
        width = "80" if mode == "narrow" else "160"
        fixture.tm("resize-window", "-t", owner, "-x", width, "-y", "35")
        fixture.screen("Write a prompt")
        fixture.submit("[Open file](sub/two%20words.txt) [Next](sub/next%20%7C%20file%27s.txt) [Dir](sub/)")
        fixture.screen(REPLY)
        if mode == "narrow":
            fixture.submit("\n\n".join(f"Trailing row {i:02}" for i in range(24)))
            fixture.wait(lambda: fixture.rows("offline-*.sqlite3",
                         "SELECT 1 FROM events WHERE kind = 'run_ended' LIMIT 1 OFFSET 1"),
                         "second offline turn")
            def scroll_to_link():
                if REPLY in rendered(fixture, owner):
                    return True
                fixture.key("PageUp")
                return False
            fixture.wait(scroll_to_link, "link above the latest reply")
        fixture.paste("draft to keep")
        visible(fixture, owner, "draft to keep")
        original_row = next(y for y, line in enumerate(rendered(fixture, owner).splitlines()) if REPLY in line)
        click(fixture, owner, "Open file", drag=True)
        visible(fixture, owner, "draft to keep")
        click(fixture, owner, "Open file")
        if mode == "tmux":
            pane = fixture.wait(lambda: next((p for p in fixture.tm("list-panes", "-t", owner,
                                "-F", "#{pane_id}").splitlines() if p != owner), None), "native split")
        else:
            pane = owner
        if not configured:
            visible(fixture, pane, "No terminal editor is configured.")
            fixture.tm("send-keys", "-t", pane, "Enter")
            fixture.wait(lambda: "Editor command" not in rendered(fixture, owner), "cancelled editor")
            click(fixture, owner, "Open file")
            visible(fixture, owner, "Editor command")
            enter(fixture, owner, "rexy-missing-fixture-editor")
            visible(fixture, owner, "Could not start that editor")
            enter(fixture, owner, EDITOR)

        visible(fixture, pane, "editor fixture text")
        first = inspect_editor(fixture, pane, observation)
        assert Path(first[0]).resolve() == fixture.project.resolve() and Path(first[1]).resolve() == target.resolve(), first
        if mode == "narrow":
            assert REPLY not in rendered(fixture, owner)
        else:
            assert REPLY in rendered(fixture, owner)
            assert "draft to keep" in rendered(fixture, owner)
            assert first[3] < int(width)
            fixture.tm("send-keys", "-t", pane, "G", "o")
            fixture.tm("send-keys", "-t", pane, "-l", "--", "unsaved edit")
            fixture.tm("send-keys", "-t", pane, "Escape")
            visible(fixture, pane, "unsaved edit")

            if mode == "embedded":
                fixture.tm("send-keys", "-t", owner, "F12")
                fixture.tm("send-keys", "-t", owner, "-l", "--", " here")
                visible(fixture, owner, "draft to keep here")
                fixture.tm("send-keys", "-t", owner, "C-q")
                visible(fixture, owner, "Close the editor before quitting")
                fixture.tm("resize-window", "-t", owner, "-x", "140", "-y", "30")
            else:
                fixture.tm("resize-pane", "-t", pane, "-x", "70")
                fixture.tm("select-pane", "-t", owner)
            click(fixture, owner, "Next")
            if generic:
                visible(fixture, pane, "unsaved edit")
                if mode == "tmux":
                    visible(fixture, owner, "Close the current editor")
                    # An accepted split request survives a narrow owner tty at handoff.
                    fixture.tm("resize-window", "-t", owner, "-x", "90", "-y", "35")
                enter(fixture, pane, ":wq")
                if mode == "tmux":
                    pane = fixture.wait(lambda: next((p for p in fixture.tm("list-panes", "-t", owner,
                                        "-F", "#{pane_id}").splitlines() if p != owner and p != pane), None),
                                        "pending target in a new editor")
            visible(fixture, pane, "second fixture text")
            nxt = inspect_editor(fixture, pane, observation)
            assert Path(nxt[1]).resolve() == second.resolve(), nxt
            if generic:
                assert "unsaved edit" in target.read_text() and nxt[2] != first[2], nxt
            else:
                assert nxt[2] == first[2] and nxt[3] != first[3] and nxt[5] == 1, nxt
                if mode == "tmux":
                    fixture.tm("select-pane", "-t", owner)
                click(fixture, owner, "Dir")
                def in_directory():
                    result = inspect_editor(fixture, pane, observation)
                    return all(Path(p).resolve() == directory.resolve() for p in result[:2])
                fixture.wait(in_directory, "directory link changed buffer and working directory")

        enter(fixture, pane, ":qa!")
        if not configured:
            visible(fixture, pane, "Remember this editor?")
            enter(fixture, pane, "y")
        if mode == "tmux":
            fixture.wait(lambda: fixture.tm("list-panes", "-t", owner, "-F", "#{pane_id}").splitlines() == [owner],
                         "editor pane to close")
        else:
            fixture.wait(lambda: "F12 switch focus" not in rendered(fixture, owner), "editor to close")
        visible(fixture, owner, "draft to keep")
        visible(fixture, owner, REPLY)
        if mode == "narrow":
            assert REPLY in rendered(fixture, owner).splitlines()[original_row]
        if not configured:
            click(fixture, owner, "Open file")
            visible(fixture, owner, "editor fixture text")
            enter(fixture, owner, ":qa!")
        print(f"{mode} ({editor.split()[0]}): file, focus, working directory and return passed", flush=True)
    except Exception:
        if owner:
            print(rendered(fixture, owner), flush=True)
            print(fixture.capture(), flush=True)
        raise
    finally:
        fixture.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("client", type=Path)
    parser.add_argument("server", type=Path)
    args = parser.parse_args()
    for mode, configured in [("embedded", True), ("tmux", True), ("narrow", True), ("embedded", False)]:
        with tempfile.TemporaryDirectory(prefix="rexy-editor-") as directory:
            check(Path(directory), args.client.resolve(), args.server.resolve(), mode, configured)
    if shutil.which("vim"):
        for mode in ["embedded", "tmux"]:
            with tempfile.TemporaryDirectory(prefix="rexy-editor-") as directory:
                check(Path(directory), args.client.resolve(), args.server.resolve(), mode, generic=True)
    print("File and directory clicks opened Neovim and restored the conversation and draft. "
          "Missing, invalid, cancelled, and saved editor choices passed.")


if __name__ == "__main__":
    main()

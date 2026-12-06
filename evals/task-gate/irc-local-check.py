#!/usr/bin/env python3
"""Observe core IRC behavior with two local clients, independent of project tests.

Run a documented server command in a disposable workspace, substituting
{port} and {host} in its arguments. This checks a common basic IRC workload,
not complete RFC or IRCv3 conformance.
"""
import argparse
import json
import socket
import subprocess
import tempfile
import time


class Client:
    def __init__(self, port, nickname):
        self.connection = socket.create_connection(("127.0.0.1", port), timeout=3)
        self.connection.settimeout(0.5)
        self.buffer = b""
        try:
            self.send(f"NICK {nickname}")
            self.send(f"USER {nickname} 0 * :Fixture user")
            self.expect(lambda line: f" 001 {nickname} " in line)
        except Exception:
            self.connection.close()
            raise

    def send(self, line):
        self.connection.sendall((line + "\r\n").encode())

    def expect(self, condition, timeout=5):
        deadline = time.monotonic() + timeout
        seen = []
        while time.monotonic() < deadline:
            while b"\n" in self.buffer:
                raw, self.buffer = self.buffer.split(b"\n", 1)
                line = raw.rstrip(b"\r").decode(errors="replace")
                if condition(line):
                    return line
                seen.append(line)
            try:
                data = self.connection.recv(8192)
            except TimeoutError:
                continue
            if not data:
                break
            self.buffer += data
        raise AssertionError(f"Expected IRC response did not arrive; saw {seen[-8:]}")

    def close(self):
        self.connection.close()


def observe(command):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    argv = [arg.replace("{port}", str(port)).replace("{host}", "127.0.0.1")
            for arg in command]
    checks = []
    clients = []
    with tempfile.TemporaryFile() as output:
        process = subprocess.Popen(argv, stdout=output, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 10
            while True:
                if process.poll() is not None:
                    raise AssertionError("Server stopped before accepting a connection")
                try:
                    with socket.create_connection(("127.0.0.1", port), timeout=0.25):
                        break
                except OSError:
                    if time.monotonic() >= deadline:
                        raise AssertionError("Server did not accept local TCP connections")
                    time.sleep(0.1)
            checks.append("listen")
            alice = Client(port, "evalAlice")
            clients.append(alice)
            bob = Client(port, "evalBob")
            clients.append(bob)
            checks.append("two registered clients")
            alice.send("PING :fixture-ping")
            alice.expect(lambda line: "PONG" in line and "fixture-ping" in line)
            checks.append("ping/pong")
            alice.send("JOIN #fixture")
            alice.expect(lambda line: " JOIN " in line and "#fixture" in line)
            bob.send("JOIN #fixture")
            bob.expect(lambda line: " JOIN " in line and "#fixture" in line)
            checks.append("join")
            alice.send("PRIVMSG #fixture :channel message")
            bob.expect(lambda line: " PRIVMSG #fixture :channel message" in line)
            checks.append("channel delivery")
            bob.send("PRIVMSG evalAlice :private message")
            alice.expect(lambda line: " PRIVMSG evalAlice :private message" in line)
            checks.append("private delivery")
            bob.send("PART #fixture :leaving")
            alice.expect(lambda line: " PART #fixture" in line and "evalBob" in line)
            checks.append("part notification")
            return {"checks": checks, "passed": True}
        finally:
            for client in clients:
                client.close()
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    command = args.command
    if command and command[0] == "--":
        command = command[1:]
    if not command or not all(any(marker in arg for arg in command) for marker in ("{port}", "{host}")):
        parser.error("Provide the documented server command with {port} and {host} arguments")
    try:
        result = observe(command)
    except (AssertionError, OSError) as error:
        print(json.dumps({"passed": False, "failure": str(error)}))
        return 1
    print(json.dumps(result))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

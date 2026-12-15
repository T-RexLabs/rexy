"""Run a consumer outside the workspace against a committed SDK revision."""

from pathlib import Path
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, text=True)


def check_consumer():
    revision = git("rev-parse", "HEAD").strip()
    source = f'git = "{ROOT.as_uri()}", rev = "{revision}"'
    with tempfile.TemporaryDirectory(prefix="rexy-consumer-") as directory:
        host = Path(directory)
        (host / "tests").mkdir()
        fixture = git("show", f"{revision}:crates/harness-runtime/tests/host_workload.rs")
        (host / "tests/host_workload.rs").write_text(fixture)
        (host / "Cargo.lock").write_text(git("show", f"{revision}:Cargo.lock"))
        (host / "Cargo.toml").write_text(f"""[package]
name = "sdk-consumer"
version = "0.0.0"
edition = "2021"

[dependencies]
harness-store = {{ {source} }}
harness-runtime = {{ {source} }}
serde_json = "1.0.149"
sha2 = "0.10.9"
tempfile = "=3.22.0"

[profile.dev]
debug = 0
incremental = false
""")
        subprocess.run(["cargo", "fetch"], cwd=host, check=True)
        subprocess.run(["cargo", "test", "--frozen", "--test", "host_workload"], cwd=host, check=True)


if __name__ == "__main__":
    check_consumer()

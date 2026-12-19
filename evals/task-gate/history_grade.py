"""Calibrate independent tests and grade frozen JustHTML sources outside the worker."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from history_run import HERE, unpack

CHECKS = HERE / "history_checks.py"
# One small, runnable fault per known-good revision.
MUTATIONS = {
    "fragment": ("__main__.py", 'if args.fragment else None', 'if args.fragment and args.path == "-" else None'),
    "strict": ("__main__.py", "strict=args.strict,", "strict=args.strict and not args.fragment,"),
    "query-one": ("node.py", "return matches[0]", "return matches[-1]"),
    "comments": ("selector.py", "any(_selector_allows_non_elements(sel) for sel in selector.selectors)", "False"),
    "block-separators": ("node.py", 'intra_sep = " " if strip else ""', 'intra_sep = " "'),
    "markdown": ("serializer/markdown.py", "if inner_builder._leading_space:", "if False:"),
}


def mutate(path, case):
    file, before, after = MUTATIONS[case["id"]]
    source = path / "src/justhtml" / file
    text = source.read_text()
    if before not in text:
        raise ValueError(f"Unknown mutation site for {file}")
    source.write_text(text.replace(before, after))


def confined_python(root):
    """Allow writes inside the disposable copy only. Never fall back to an unconfined run."""
    python = Path(sys.executable).resolve()
    if sys.platform == "darwin":
        paths = [root, Path(sys.base_prefix).resolve(), python.parent, Path("/usr"), Path("/System"),
                 Path("/opt/homebrew/Cellar"), Path("/opt/homebrew/opt"), Path("/Library/Apple")]
        reads = " ".join(f"(subpath {json.dumps(str(p))})" for p in paths)
        profile = f"""(version 1)
            (deny default)
            (import "system.sb")
            (allow process-exec (subpath {json.dumps(str(Path(sys.base_prefix).resolve()))})
                                (literal {json.dumps(str(python))}))
            (allow file-map-executable {reads})
            (allow sysctl-read file-read-metadata)
            (allow file-read* {reads} (literal "/dev/urandom") (literal "/dev/null"))
            (allow file-write* (subpath {json.dumps(str(root / "scratch"))}))"""
        return ["/usr/bin/sandbox-exec", "-p", profile, python]
    if sys.platform == "linux":
        args = ["bwrap", "--unshare-all", "--die-with-parent", "--dev", "/dev", "--proc", "/proc"]
        for path in ("/usr", "/lib", "/lib64", "/bin"):
            if Path(path).exists():
                args.extend(["--ro-bind", path, path])
        return args + ["--ro-bind", root, root, "--bind", root / "scratch", root / "scratch",
                       "--chdir", root, python]
    raise RuntimeError("The history grader requires macOS Seatbelt or Linux Bubblewrap")


def run_tests(root, *args):
    command = [*confined_python(root), "-I", "-B", "checks.py", *args]
    env = {"HOME": str(root / "scratch"), "TMPDIR": str(root / "scratch"), "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
    try:
        process = subprocess.run(command, cwd=root, env=env, timeout=90, capture_output=True, text=True)
    except subprocess.TimeoutExpired:
        return {"passed": None, "error": "timeout"}
    if process.returncode:
        return {"passed": None, "exit": process.returncode, "error": process.stderr[-1000:]}
    try:
        return json.loads(process.stdout.splitlines()[-1])
    except (IndexError, json.JSONDecodeError):
        return {"passed": None, "error": "missing test report"}


def copy_tree(source, target):
    if source.is_symlink() or any(p.is_symlink() for p in source.rglob("*")):
        raise ValueError("Unexpected symlink in trial")
    shutil.rmtree(target)
    shutil.copytree(source, target, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))


def grade(repo, case, variant, workspace=None):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        unpack(repo, case["base"], root)
        if variant in ("reference", "mutant"):
            with tempfile.TemporaryDirectory() as fixed:
                unpack(repo, case["reference"], Path(fixed))
                copy_tree(Path(fixed) / "src", root / "src")
            if variant == "mutant":
                mutate(root, case)
        elif variant == "candidate":
            copy_tree(workspace / "src", root / "src")
        elif variant != "base":
            raise ValueError(f"Unknown variant {variant}")
        (root / "scratch").mkdir()
        shutil.copyfile(CHECKS, root / "checks.py")
        result = {"behavior": run_tests(root, "behavior", case["id"]),
                  "regression": run_tests(root, "regression", *case["regression"])}
        if variant == "candidate":
            copy_tree(workspace / "tests", root / "tests")
            result["submitted"] = run_tests(root, "submitted", *case["regression"])
            shutil.rmtree(root / "src")
            with tempfile.TemporaryDirectory() as original:
                unpack(repo, case["base"], Path(original))
                shutil.copytree(Path(original) / "src", root / "src")
            result["submitted_on_base"] = run_tests(root, "submitted", *case["regression"])
        return result


def calibrated(results):
    for name in ("base", "reference", "mutant"):
        row = results[name]
        if row["behavior"]["passed"] is not (name == "reference") or row["regression"]["passed"] is not True:
            return False
    return True

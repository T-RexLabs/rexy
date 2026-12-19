"""Confined behavioral checks for the multi-project corpus."""
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from history_grade import confined_python
from history_run import HERE, generated_files, unpack

PACKAGES = {"humanize": "src/humanize", "packaging": "src/packaging",
            "sqlparse": "sqlparse", "more-itertools": "more_itertools"}
CHECKS = HERE / "corpus_checks.py"
NATIVE = HERE / "ini_checks.cpp"

# Each edit leaves a runnable but incomplete implementation on the upstream tree.
MUTATIONS = {
    "unique-key": ("more.py", "for element in map(key, iterable) if key is not None",
                   "for element in map(key, iterable) if callable(key) and bool(key)"),
    "chunk-size": ("more.py", "if n < 0:\n        raise ValueError('n must be at least 0')\n    if n == 0:",
                   "if n <= 0:\n        raise ValueError('n must be positive')\n    if n == 0:"),
    "stable-windows": ("recipes.py", "not s[-1][1] >= value", "not s[-1][1] > value"),
    "bounded-slice": ("more.py", "if has_negative_index:", "if has_negative_index or step < -1:"),
    "iterator-bounds": ("recipes.py", "if seq_index is None and (start < 0 or (stop is not None and stop < 0)):",
                        "if seq_index is None and start < 0:"),
    "large-range": ("more.py", "len_self = self._len\n        if not len_self:",
                    "len_self = len(self)\n        if not len_self:"),
    "list-input": ("lists.py", "if not item_list:", "if not items:"),
    "year-rounding": ("time.py", "years = round(delta.days / 365)", "years = round(delta.days / 365 + .25)"),
    "whole-fraction": ("number.py", "whole_number + numerator", "whole_number + abs(numerator)"),
    "large-commas": ("number.py", "elif not isinstance(value, int):", "elif not isinstance(value, int) or value < 0:"),
    "size-carry": ("filesize.py", "if exp < len(suffix) and", "if not gnu and exp < len(suffix) and"),
    "distant-time": ("time.py", "return abs(delta)", "return min(abs(delta), type(delta)(days=365 * 2000))"),
    "lock-name": ("pylock.py", ".fullmatch(path.name)", ".fullmatch(path.name.strip())"),
    "empty-platforms": ("tags.py", "platforms = list(platform_tags() if platforms is None else platforms)",
                        "platforms = list(platforms or platform_tags())"),
    "mixed-specs": ("specifiers.py", "s if isinstance(s, Specifier) else Specifier(s)",
                    "s if not isinstance(s, str) else Specifier(s)"),
    "spaced-specs": ("_parser.py", "if token is None or not token.text:",
                     'if token is None or not token.text or ">=" in token.text:'),
    "metadata-subclass": ("metadata.py", "for name, validator in Metadata.__dict__.items():",
                          "for name, validator in self.__class__.__dict__.items():"),
    "replace-specs": ("specifiers.py", "self.__class__(new_specifiers,", "SpecifierSet(new_specifiers,"),
    "partition-keywords": ("keywords.py", "'DETACH': tokens.Keyword,", "'DETACH': tokens.Name,"),
    "where-boundary": ("sql.py", "'EXCEPT', 'INTERSECT',", "'EXCEPT', 'INTERSECT ALL',"),
    "qualified-name": ("sql.py", "dot_idx = idx", "dot_idx = idx if idx <= 3 else dot_idx"),
    "create-as": ("engine/grouping.py", "tmp_token.value.upper() == 'AS'", "tmp_token.value in ('AS', 'as')"),
    "trigger-cases": ("engine/statement_splitter.py", "if not self._in_case:", "if self._in_case:"),
    "window-group": ("engine/grouping.py", "imt(next_, i=sql.Parenthesis, t=T.Name)", "imt(next_, i=sql.Parenthesis)"),
    "parse-message": ("cpp/INIReader.cpp", "std::to_string(_error) +", "std::to_string(_error + 1) +"),
    "bare-continuation": ("ini.c", "ini_strncpy0(prev_name, name, sizeof(prev_name));\n#endif\n                if (!HANDLER",
                          "if (*prev_name) ini_strncpy0(prev_name, name, sizeof(prev_name));\n#endif\n                if (!HANDLER"),
    "wide-integers": ("cpp/INIReader.cpp", "strtoull(value, &end, 0)", "strtoull(value, &end, 10)"),
    "consistent-key": ("ini.c", "name = ini_strncpy0(prev_name, name,", "ini_strncpy0(prev_name, name,"),
    "buffer-length": ("ini.c", "ctx.num_left = length;", "ctx.num_left = length ? length : strlen(string);"),
    "section-list": ("cpp/INIReader.cpp", 'keyPrefix = MakeKey(section, "");', 'keyPrefix = section + "=";'),
}


def mutate(path, case):
    file, before, after = MUTATIONS[case["id"]]
    source = path / file
    text = source.read_text()
    if before not in text:
        raise ValueError(f"Unknown mutation site for {case['id']}")
    source.write_text(text.replace(before, after, 1))


def python_checks(root, case, env):
    shutil.copyfile(CHECKS, root / "checks.py")
    cmd = [*confined_python(root), "-I", "-B", "checks.py", case["project"], case["id"]]
    proc = subprocess.run(cmd, cwd=root, env=env, capture_output=True, timeout=30)
    if proc.returncode:
        raise RuntimeError(proc.stderr[-500:])
    return json.loads(proc.stdout)


def grade(repo, case, variant, workspace=None):
    if variant not in ("base", "reference", "mutant", "candidate"):
        raise ValueError(variant)
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder).resolve()
        source = workspace
        if variant != "candidate":
            source = root / "tree"
            unpack(repo, case["base" if variant == "base" else "reference"], source)
            generated_files(case, source)
        scratch = root / "scratch"
        scratch.mkdir()
        env = {"HOME": str(scratch), "TMPDIR": str(scratch), "PATH": "/usr/bin:/bin", "LC_ALL": "C"}
        package = PACKAGES.get(case["project"])
        if package:
            package = Path(package)
            target = root / package.name
            shutil.copytree(source / package, target, ignore=shutil.ignore_patterns("__pycache__", "*.pyc"))
            run = python_checks
        else:
            target = root
            for name in ("ini.c", "ini.h", "cpp/INIReader.cpp", "cpp/INIReader.h"):
                (root / name).parent.mkdir(exist_ok=True)
                shutil.copyfile(source / name, root / name)
            run = native_checks
        if variant == "mutant":
            mutate(target, case)
        try:
            return run(root, case, env)
        except (subprocess.TimeoutExpired, RuntimeError, json.JSONDecodeError) as error:
            print(case["id"], variant, str(error)[:500], file=sys.stderr)
            return {kind: {"passed": None} for kind in ("behavior", "regression")}


def native_sandbox(root):
    if sys.platform == "linux":
        return confined_python(root)[:-1], ["clang"], ["clang++"]
    if sys.platform != "darwin":
        raise RuntimeError("Need macOS Seatbelt or Linux Bubblewrap")
    tools = Path("/Library/Developer/CommandLineTools")
    paths = [root, tools, Path("/usr"), Path("/System"), Path("/Library/Apple")]
    reads = " ".join(f"(subpath {json.dumps(str(p))})" for p in paths)
    scratch = json.dumps(str(root / "scratch"))
    profile = f"""(version 1)
        (deny default)
        (import "system.sb")
        (allow process-fork sysctl-read file-read-metadata)
        (allow process-exec (subpath "{tools}/usr/bin") (literal {json.dumps(str(root / "scratch/probe"))}))
        (allow file-map-executable {reads})
        (allow file-read* {reads} (literal "/dev/urandom") (literal "/dev/null"))
        (allow file-write* (subpath {scratch}) (literal "/dev/null"))"""
    sdk = ["-isysroot", tools / "SDKs/MacOSX.sdk"]
    return (["/usr/bin/sandbox-exec", "-p", profile],
            [tools / "usr/bin/clang", *sdk], [tools / "usr/bin/clang++", *sdk])


def native_checks(root, case, env):
    shutil.copyfile(NATIVE, root / "checks.cpp")
    sandbox, cc, cxx = native_sandbox(root)
    flags = []
    if case["id"] == "parse-message":
        flags.extend(["-DINI_CUSTOM_ALLOCATOR=1", "-DINI_USE_STACK=0"])
    if case["id"] in ("bare-continuation", "consistent-key"):
        flags.append("-DINI_ALLOW_NO_VALUE=1")
    if case["id"] == "consistent-key":
        flags.append("-DINI_MAX_NAME=8")

    def execute(command):
        return subprocess.run(sandbox + command, env=env, cwd=root, capture_output=True, timeout=30)

    objects = ["scratch/ini.o", "scratch/reader.o"]
    for compiler, name, obj in [(cc, "ini.c", objects[0]), (cxx + ["-std=c++14"], "cpp/INIReader.cpp", objects[1])]:
        result = execute([*compiler, *flags, "-c", name, "-o", obj])
        if result.returncode:
            raise RuntimeError(result.stderr[:500])
    results = {}
    for kind in ("regression", "behavior"):
        define = "REGRESSION" if kind == "regression" else case["id"].upper().replace("-", "_")
        result = execute([*cxx, "-std=c++14", *flags, "-D" + define, "checks.cpp", *objects, "-o", "scratch/probe"])
        if result.returncode:
            if kind == "behavior" and any(reason in result.stderr for reason in
                                          (b"no member named", b"undeclared identifier", b"undefined symbol")):
                results[kind] = {"passed": False, "exception": "missing API"}
                continue
            raise RuntimeError(result.stderr[:500])
        result = execute([root / "scratch/probe"])
        if result.returncode == 42:
            results[kind] = {"passed": False, "exception": "assertion"}
        elif result.returncode == 0 and result.stdout == b"passed\n":
            results[kind] = {"passed": True}
        else:
            raise RuntimeError(result.stderr[:500])
    return results

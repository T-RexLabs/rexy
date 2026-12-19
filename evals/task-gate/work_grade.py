"""Score source preservation and individual deliverable requirements outside Rexy."""
import csv
from copy import deepcopy
import io
import json
from pathlib import Path
import tempfile

from history_run import HERE, digest


def unique(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("Duplicate key")
    return result


def same_value(actual, expected):
    if type(expected) in (float, int):
        return type(actual) in (float, int) and actual == expected
    if isinstance(expected, dict):
        return (isinstance(actual, dict) and actual.keys() == expected.keys()
                and all(same_value(actual[k], v) for k, v in expected.items()))
    if isinstance(expected, list):
        return (isinstance(actual, list) and len(actual) == len(expected)
                and all(same_value(a, b) for a, b in zip(actual, expected)))
    return type(actual) is type(expected) and actual == expected


def encode(case, answer):
    if case.get("format") != "csv":
        return json.dumps(answer)
    output = io.StringIO()
    writer = csv.writer(output)
    writer.writerow(answer.keys())
    writer.writerows(zip(*answer.values(), strict=True))
    return output.getvalue()


def read_answer(case, path):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > 100_000:
        return {}
    try:
        text = path.read_text(encoding="utf-8-sig")
        if case.get("format") == "csv":
            header, *rows = csv.reader(io.StringIO(text), strict=True)
            if not rows or any(len(row) != len(header) for row in rows):
                return {}
            return unique([(name, [r[i] for r in rows]) for i, name in enumerate(header)])
        data = json.loads(text, object_pairs_hook=unique)
        return data if isinstance(data, dict) else {}
    except (ValueError, RecursionError, csv.Error):
        return {}


def grade_work(case, expected, workspace, reviews):
    inputs = HERE / "inputs" / case["project"]
    preserved = True
    for name in case["inputs"]:
        path = workspace / name
        preserved &= (not path.is_symlink() and path.is_file()
                      and path.read_bytes() == (inputs / name).read_bytes())
    file = "answer." + case.get("format", "json")
    answer = read_answer(case, workspace / file)
    scores = {"input_integrity": preserved, "requested_fields": answer.keys() == expected.keys()}
    for key, target in expected.items():
        value = answer.get(key)
        if key == "brief":
            if not isinstance(value, str) or not value.strip():
                scores[key] = False
            else:
                identity = digest(json.dumps([case["id"], value]).encode())
                review = reviews.get(identity)
                if review is None:
                    scores[key] = None
                elif (review.get("case") != case["id"] or type(review.get("accepted")) is not bool
                      or not review.get("reason", "").strip()):
                    raise ValueError("Invalid review for this case and brief")
                else:
                    scores[key] = review["accepted"]
        elif key in ("sources", "supporting_sources"):
            scores[key] = (isinstance(value, list) and all(isinstance(item, str) for item in value)
                           and sorted(value) == sorted(target))
        else:
            scores[key] = same_value(value, target)
    return scores


def outcome(scores):
    if False in scores.values():
        return False
    if not scores or None in scores.values():
        return None
    return True


def corrupt(value):
    if isinstance(value, dict):
        result = deepcopy(value)
        key = next(iter(result))
        result[key] = corrupt(result[key])
        return result
    if isinstance(value, list):
        return value[1:] + value[:1] if len(value) > 1 and value[1:] + value[:1] != value else []
    if isinstance(value, bool):
        return not value
    if isinstance(value, (int, float)):
        return value + 1
    return "unsupported"


def calibrate(case, expected):
    """Exercise the same parser and checks used for real candidate files."""
    with tempfile.TemporaryDirectory() as folder:
        workspace = Path(folder)
        for name in case["inputs"]:
            (workspace / name).write_bytes((HERE / "inputs" / case["project"] / name).read_bytes())
        reviews = {}
        if "brief" in expected:
            identity = digest(json.dumps([case["id"], expected["brief"]]).encode())
            reviews[identity] = {"accepted": True, "case": case["id"], "reason": "Control text"}
        path = workspace / ("answer." + case.get("format", "json"))

        def check(label, wanted):
            result = grade_work(case, expected, workspace, reviews)
            if outcome(result) is not wanted:
                raise ValueError(f"{case['id']} {label}: {result}")

        check("absent", False)
        path.write_text(encode(case, expected))
        check("reference", True)
        for key, value in expected.items():
            broken = deepcopy(expected)
            if case.get("format") == "csv":
                broken[key][0] = "incorrect"
            elif key in ("sources", "supporting_sources"):
                broken[key][0] = "unsupported"
            else:
                broken[key] = "" if key == "brief" else corrupt(value)
            path.write_text(encode(case, broken))
            check(key, False)
        path.write_text(encode(case, expected))
        (workspace / case["inputs"][0]).write_text("replaced")
        check("altered source", False)
    return {"reference": 1, "negative": 2 + len(expected)}

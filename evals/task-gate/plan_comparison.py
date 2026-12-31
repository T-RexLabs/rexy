"""Select with calibration verdicts only. Compare the locked choices on separate controls."""
from plan_controls import expectations


def select(key, calibration):
    """Rotate the first draft to measure sensitivity to proposal order at a fixed budget."""
    required, _ = expectations(key)
    if not calibration:
        raise ValueError("Missing drafts")
    for result in calibration:
        if result is not None and result.keys() != required.keys():
            raise ValueError("Incomplete calibration")
    choices = []
    for start in range(len(calibration)):
        order = list(range(start, len(calibration))) + list(range(start))
        first = next((i for i in order if calibration[i] is not None), None)
        chosen = next((i for i in order if calibration[i] == required), None)
        choices.append({"start": start, "baseline": first, "qualified": chosen})
    return choices


def assess(expected, decisions):
    """An abstention cannot earn credit for blocking a defect."""
    if decisions is None:
        decisions = dict.fromkeys(expected)
    if decisions.keys() != expected.keys():
        raise ValueError("Missing or unexpected scoring control")
    if any(v not in ("pass", "fail", None) for v in decisions.values()):
        raise ValueError("Unexpected verdict")
    return {
        "success": decisions == expected,
        "decided": None not in decisions.values(),
        "false_pass": [k for k, v in decisions.items() if v == "pass" and expected[k] == "fail"],
        "false_rejection": [k for k, v in decisions.items() if v == "fail" and expected[k] == "pass"],
        "unresolved": [k for k, v in decisions.items() if v is None],
    }


def compare(key, choices, held, candidate=None):
    """Preserve each change of verdict, including losses hidden by a net gain."""
    _, expected = expectations(key)
    if candidate is None:
        candidate = held
    rows = []
    for pair in choices:
        before = assess(expected, held[pair["baseline"]])
        after = assess(expected, candidate[pair["qualified"]])
        regressions = {}
        for name in ("false_pass", "false_rejection", "unresolved"):
            added = sorted(set(after[name]) - set(before[name]))
            if added:
                regressions[name] = added
        rows.append({
            "case": key, "choice": pair, "baseline": before, "qualified": after,
            "gain": after["success"] and not before["success"],
            "loss": before["success"] and not after["success"],
            "regressions": regressions,
        })
    return rows


def summary(rows):
    if not rows:
        raise ValueError("No paired results")
    gains = sum(row["gain"] for row in rows)
    losses = sum(row["loss"] for row in rows)
    regressions = sum(bool(row["regressions"]) for row in rows)
    result = {"tasks": len({row["case"] for row in rows}), "rotations": len(rows),
              "gains": gains, "losses": losses, "regressions": regressions,
              "improved": gains > 0 and not losses and not regressions}
    for arm in ("baseline", "qualified"):
        counts = {name: sum(row[arm][name] for row in rows) for name in ("success", "decided")}
        for name in ("false_pass", "false_rejection", "unresolved"):
            counts[name] = sum(len(row[arm][name]) for row in rows)
        result[arm] = counts
    result["passed"] = result["improved"] and result["qualified"]["success"] == len(rows)
    return result

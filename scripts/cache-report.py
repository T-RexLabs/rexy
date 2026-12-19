#!/usr/bin/env python3
"""Read only cache usage and wire-prefix diagnostics, without printing prompts."""

import argparse
import json
from pathlib import Path
import sqlite3


def report(database, session):
    connection = sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True)
    try:
        rows = connection.execute(
            """SELECT e.sequence, p.bytes FROM events e JOIN payloads p
               ON e.payload_digest=p.digest WHERE e.session_id=? AND e.kind='model_output'
               ORDER BY e.sequence""", (session,)
        )
        turns = []
        for sequence, payload in rows:
            response = json.loads(payload)
            usage = response.get("usage", {})
            trace = response.get("cache_trace") or {}
            turns.append({
                "sequence": sequence,
                "prompt_revision": response.get("prompt_revision"),
                "input": usage.get("input_tokens", 0),
                "cached": usage.get("cached_input_tokens", 0),
                "wire_bytes": trace.get("wire_bytes"),
                "transport": trace.get("transport"),
                "first_event_ms": trace.get("first_event_ms"),
                "stream_events": trace.get("stream_events"),
                "incremental": trace.get("incremental"),
                "previous_items": trace.get("previous_items"),
                "matching_items": trace.get("matching_items"),
                "same_configuration": trace.get("same_configuration"),
            })
    finally:
        connection.close()
    total = sum(turn["input"] for turn in turns)
    cached = sum(turn["cached"] for turn in turns)
    comparable = [turn for turn in turns if turn["previous_items"]]
    exact = [turn for turn in comparable
             if turn["matching_items"] == turn["previous_items"] and turn["same_configuration"]]
    return {
        "session": session,
        "requests": len(turns),
        "input_tokens": total,
        "cached_input_tokens": cached,
        "cached_fraction": cached / total if total else None,
        "comparable_transitions": len(comparable),
        "exact_transitions": len(exact),
        "turns": turns,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("database", type=Path)
    parser.add_argument("session")
    args = parser.parse_args()
    print(json.dumps(report(args.database, args.session), indent=2))

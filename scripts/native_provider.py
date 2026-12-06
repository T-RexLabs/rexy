"""Helpers for scripted OpenAI-compatible providers that speak native tool calling.

A script describes each model turn with the harness's own finish (`reply`,
`turn_tools`, `work`, `waiting`, `task_request`, `task_profile`, `goal_request`).
`message` and `stream_parts` turn that into the native `tool_calls` or text a chat
completions endpoint returns, and `context` rebuilds the saved-context shape
(`session`, `messages` with `kind`, `sequence` and `text`) from the native request.
"""

import hashlib
import json
import re


def native_name(name):
    return re.sub(r"[^A-Za-z0-9_-]", "_", name)


def harness_name(native):
    """Restores the namespace dot of a native tool name."""
    if native.startswith("mcp_"):
        parts = native[4:].split("_")
        if len(parts) >= 3:
            return f"mcp.{parts[0]}.{'_'.join(parts[1:-1])}.{parts[-1]}"
    return native.replace("_", ".", 1)


CONTROLS = {"update_plan", "request_user_input", "propose_goal", "select_task_profile",
            "propose_task"}


def turn(answer):
    """Returns (text, [(native name, arguments)]) for a scripted finish."""
    finish = answer.get("finish")
    calls = [(native_name(call["name"]), call["arguments"]) for call in answer.get("calls", [])]
    controls = {
        "waiting": ("request_user_input", ("text", "prerequisite", "missing_tool")),
        "goal_request": ("propose_goal", ("source_sequence",)),
        "task_profile": ("select_task_profile", ("source_sequence", "profile")),
        "task_request": ("propose_task", ("source_sequence", "rules", "coverage")),
    }
    if finish == "reply":
        return answer["text"], []
    if finish == "work":
        return None, [("update_plan", answer["progress"])] + calls
    if finish in controls:
        name, keys = controls[finish]
        return None, [(name, {key: answer[key] for key in keys if key in answer})]
    if finish in ("turn_tools", "tools"):
        return None, calls
    return json.dumps(answer), []


def message(answer):
    text, calls = turn(answer)
    if not calls:
        return {"content": text}, "stop"
    return {"content": None, "tool_calls": [
        {"id": f"call_{index}", "type": "function",
         "function": {"name": name, "arguments": json.dumps(arguments)}}
        for index, (name, arguments) in enumerate(calls)]}, "tool_calls"


def stream_parts(answer, usage):
    """Chat-completions stream chunks (without id and model) for a scripted finish."""
    text, calls = turn(answer)
    deltas = [{"content": text}] if text else []
    for index, (name, arguments) in enumerate(calls):
        encoded = json.dumps(arguments)
        half = len(encoded) // 2
        deltas.append({"tool_calls": [{"index": index, "id": f"call_{index}", "type": "function",
                                       "function": {"name": name, "arguments": encoded[:half]}}]})
        deltas.append({"tool_calls": [{"index": index,
                                       "function": {"arguments": encoded[half:]}}]})
    reason = "tool_calls" if calls else "stop"
    return ([{"choices": [{"index": 0, "delta": delta}]} for delta in deltas]
            + [{"choices": [{"index": 0, "delta": {}, "finish_reason": reason}]},
               {"choices": [], "usage": usage}])


def cache_key(session):
    return "rexy-" + hashlib.sha256(session.encode()).hexdigest()[:32]


def _record(sequence, kind, text, action=None):
    return {"sequence": sequence, "kind": kind, "text": text, "action_id": action}


def _header(text):
    match = re.match(r"\[#(\d+) ([a-z_]+)\]\n", text)
    return (int(match.group(1)), match.group(2), text[match.end():]) if match else None


def _user_records(text):
    header = _header(text)
    if header:
        return [_record(*header)]
    records = []
    for match in re.finditer(r"<rexy:([a-z_]+)([^>]*)>\n(.*?)\n</rexy:\1>", text, re.S):
        sequence = re.search(r'sequence="(\d+)"', match.group(2))
        records.append(_record(int(sequence.group(1)) if sequence else 0, match.group(1),
                               match.group(3)))
    return records


KNOWN_SESSIONS = ("baseline", "training-cases", "guidance-draft", "trial", "bootstrap",
                  "command-safety-review", "task-rule-review", "work-development",
                  "async-qualification", "simple", "moderate", "complex",
                  *(f"trained-{number}" for number in range(64)))


def respond(request, answer, common, usage):
    """Returns (body, content type) of a chat completion that carries a scripted finish."""
    if request.get("stream"):
        parts = stream_parts(answer, usage)
        body = "".join("data: " + json.dumps({**common, **part}) + "\n\n" for part in parts)
        return (body + "data: [DONE]\n\n").encode(), "text/event-stream"
    reply, reason = message(answer)
    return json.dumps({**common, "usage": usage, "choices": [
        {"finish_reason": reason, "message": reply}]}).encode(), "application/json"


def context(request, sessions=KNOWN_SESSIONS):
    """Rebuilds the saved-context shape from a native chat request body.

    The adapter sends only a hash of the session as its cache key, so the session id is
    recovered by hashing the known ids."""
    messages = []
    for item in request["messages"]:
        role = item["role"]
        if role == "user":
            messages += _user_records(item["content"])
        elif role == "assistant":
            if item.get("content"):
                messages.append(_record(0, "model_output", json.dumps(
                    {"content": {"finish": "reply", "text": item["content"]}})))
            for call in item.get("tool_calls") or []:
                messages.append(_record(0, "tool_intent", json.dumps(
                    {"name": harness_name(call["function"]["name"]),
                     "arguments": call["function"]["arguments"]}), call["id"]))
        elif role == "tool":
            header = _header(item["content"])
            sequence, _, text = header if header else (0, "tool_result", item["content"])
            messages.append(_record(sequence, "tool_result", text, item["tool_call_id"]))
    key = request.get("prompt_cache_key")
    session = next((name for name in sessions if cache_key(name) == key), key)
    tools = [{"name": harness_name(tool["function"]["name"]),
              "arguments": tool["function"]["parameters"]}
             for tool in request.get("tools", []) if tool["function"]["name"] not in CONTROLS]
    return {"session": session, "messages": messages, "turn_tools": tools,
            "system": request["messages"][0]["content"]}

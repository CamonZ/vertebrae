"""ACP agent whose sessions persist under acp-sessions/. Fail on calls the advertised capabilities forbid."""
import json
import os
import sys
import time
import uuid

capabilities = set(filter(None, sys.argv[1].split(",")))
store = os.path.join(os.getcwd(), "acp-sessions")
os.makedirs(store, exist_ok=True)
sessions = {}


def session(session_id):
    path = os.path.join(store, f"{session_id}.json")
    if session_id not in sessions and os.path.exists(path):
        sessions[session_id] = json.load(open(path))
    return sessions.get(session_id)


def save():
    for session_id, state in sessions.items():
        with open(os.path.join(store, f"{session_id}.json"), "w") as file:
            json.dump(state, file)


def mint(transcript):
    session_id = f"session-{uuid.uuid4()}"
    sessions[session_id] = {"model": "default", "transcript": list(transcript)}
    return session_id


def hold():
    if not os.path.exists("hold"):
        return
    open("turn-started", "w").close()
    while os.path.exists("hold"):
        time.sleep(0.01)


def send(**fields):
    print(json.dumps({"jsonrpc": "2.0", **fields}), flush=True)


def opened(session_id, **fields):
    model = {
        "type": "select", "id": "agent-model", "name": "Model", "category": "model",
        "currentValue": session(session_id)["model"],
        "options": [{"value": name, "name": name} for name in ("default", "chosen")],
    }
    return {**fields, "configOptions": [model]}


session_capabilities = {name: {} for name in ("resume", "fork", "close") if name in capabilities}
for line in sys.stdin:
    request = json.loads(line)
    method, params = request["method"], request.get("params", {})
    source = params.get("sessionId")
    if method in ("session/resume", "session/load", "session/fork"):
        assert method.removeprefix("session/") in capabilities, method
        if session(source) is None:
            send(id=request["id"], error={"code": -32002, "message": "private missing session"})
            continue

    if method == "initialize":
        result = {"protocolVersion": 1, "agentCapabilities": {
            "loadSession": "load" in capabilities, "sessionCapabilities": session_capabilities,
        }}
    elif method == "session/new":
        created = mint([])
        result = opened(created, sessionId=created)
    elif method in ("session/resume", "session/load"):
        result = opened(source)
    elif method == "session/fork":
        forked = mint(session(source)["transcript"])
        result = opened(forked, sessionId=forked)
    elif method == "session/set_config_option":
        session(source)["model"] = params["value"]
        result = opened(source)
    elif method == "session/prompt":
        hold()
        state = session(source)
        state["transcript"].append(params["prompt"][-1]["text"])
        reply = {"session": source, "model": state["model"], "transcript": state["transcript"]}
        send(method="session/update", params={"sessionId": source, "update": {
            "sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": json.dumps(reply)},
        }})
        result = {"stopReason": "end_turn"}
    elif method == "session/close":
        result = {}
    else:
        raise AssertionError(method)
    save()
    send(id=request["id"], result=result)

"""ACP agent that answers through the client's StructuredOutput MCP tool over HTTP."""
import json
import sys
import urllib.error
import urllib.request

NUDGE = (
    "You finished without submitting your answer. "
    "Call the StructuredOutput tool now with your final answer as its arguments."
)
http_capable = sys.argv[1:] != ["--no-http"]
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def receive():
    message = json.loads(sys.stdin.readline())
    assert message["jsonrpc"] == "2.0"
    return message


def send(**fields):
    print(json.dumps({"jsonrpc": "2.0", **fields}), flush=True)


def result(request, **fields):
    send(id=request["id"], result=fields)


def update(kind, **fields):
    send(method="session/update", params={
        "sessionId": "fixture", "update": {"sessionUpdate": kind, **fields}
    })


initialize = receive()
assert initialize["method"] == "initialize"
result(initialize, protocolVersion=1, agentCapabilities={"mcpCapabilities": {"http": http_capable}})
if not http_capable:
    assert not sys.stdin.readline()
    sys.exit(0)

new = receive()
assert new["method"] == "session/new"
[server] = new["params"]["mcpServers"]
assert server["type"] == "http" and server["name"] == "vertebrae"
assert server["url"].startswith("http://127.0.0.1:") and server["url"].endswith("/mcp")
[header] = server["headers"]
assert header["name"] == "Authorization" and header["value"].startswith("Bearer ")
token = header["value"]
with open("mcp-url", "w") as marker:
    marker.write(server["url"])
result(new, sessionId="fixture")


def mcp(message, authorization=token):
    headers = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream"}
    if authorization is not None:
        headers["Authorization"] = authorization
    request = urllib.request.Request(
        server["url"], data=json.dumps(message).encode(), headers=headers, method="POST"
    )
    try:
        with opener.open(request, timeout=5) as response:
            body = response.read()
            return response.status, json.loads(body) if body else None
    except urllib.error.HTTPError as error:
        return error.code, None


status, initialized = mcp({
    "jsonrpc": "2.0", "id": "init", "method": "initialize",
    "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "fixture", "version": "1"}},
})
assert status == 200 and initialized["result"]["protocolVersion"] == "2025-06-18"
assert mcp({"jsonrpc": "2.0", "method": "notifications/initialized"})[0] == 202
status, listed = mcp({"jsonrpc": "2.0", "id": "list", "method": "tools/list"})
[tool] = listed["result"]["tools"]
assert status == 200 and tool["name"] == "StructuredOutput"
assert tool["inputSchema"]["required"] == ["answer", "score"]


def call(arguments, authorization=token):
    return mcp({
        "jsonrpc": "2.0", "id": "call", "method": "tools/call",
        "params": {"name": "StructuredOutput", "arguments": arguments},
    }, authorization)


def submit(attempts, label):
    for index, attempt in enumerate(attempts):
        answer = {"answer": f"{label}:{index}", "score": index}
        if attempt == "unauthorized":
            assert call(answer, None)[0] == 401
            assert call(answer, token[:-1] + "x")[0] == 401
        elif attempt == "invalid":
            status, reply = call({"answer": index})
            text = reply["result"]["content"][0]["text"]
            assert status == 200 and reply["result"]["isError"] is True
            assert 'at "/answer"' in text and 'at ""' in text, text
        else:
            assert attempt == "valid"
            status, reply = call(answer)
            assert status == 200 and reply["result"]["isError"] is False


def request_permission(request_id, tool_call):
    send(id=request_id, method="session/request_permission", params={
        "sessionId": "fixture",
        "toolCall": tool_call,
        "options": [
            {"optionId": "allow", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "deny", "name": "Reject", "kind": "reject_once"},
        ],
    })
    return receive()


pending_nudge = None
while line := sys.stdin.readline():
    turn = json.loads(line)
    assert turn["method"] == "session/prompt"
    blocks = [block["text"] for block in turn["params"]["prompt"]]
    if blocks == [NUDGE]:
        attempts, label = pending_nudge
        pending_nudge = None
        submit(attempts, label)
        result(turn, stopReason="end_turn")
        continue

    scenario = json.loads(blocks[-1])
    assert (len(blocks) == 2) == scenario["structured"]
    if scenario["structured"]:
        assert "StructuredOutput" in blocks[0]
    if scenario.get("permission"):
        answer = request_permission("own", {"toolCallId": "own", "title": "mcp__vertebrae__StructuredOutput"})
        assert answer["result"]["outcome"] == {"outcome": "selected", "optionId": "allow"}
    if scenario.get("antigravity_permission"):
        answer = request_permission("antigravity", {
            "toolCallId": "antigravity", "title": "MCP Tool StructuredOutput", "kind": "execute",
            "rawInput": {"ServerName": "vertebrae", "ToolName": "StructuredOutput", "Arguments": {}},
        })
        assert answer["result"]["outcome"] == {"outcome": "selected", "optionId": "allow"}
    if scenario.get("foreign_permission"):
        answer = request_permission("foreign", {"toolCallId": "foreign", "title": "StructuredOutput", "kind": "execute"})
        expected = "allow" if scenario.get("policy_allows") else "deny"
        assert answer["result"]["outcome"] == {"outcome": "selected", "optionId": expected}, answer

    submit(scenario.get("attempts", []), scenario["label"])
    if scenario.get("ending") == "cancel":
        update("agent_message_chunk", content={"type": "text", "text": "cancel checkpoint"})
        assert receive() == {"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": "fixture"}}
        result(turn, stopReason="cancelled")
    else:
        pending_nudge = (scenario.get("nudge", []), scenario["label"] + "-nudge")
        result(turn, stopReason="end_turn")

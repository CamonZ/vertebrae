"""ACP agent that answers through the client's StructuredOutput MCP tool over HTTP or stdio."""
import json
import os
import subprocess
import sys
import urllib.error
import urllib.request

NUDGE_PREFIX = "You finished without submitting"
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

new = receive()
assert new["method"] == "session/new"
[server] = new["params"]["mcpServers"]
assert server["name"] == "vertebrae"

bridge_process = None
token = None

if http_capable:
    assert server["type"] == "http"
    assert server["url"].startswith("http://127.0.0.1:") and server["url"].endswith("/mcp")
    [header] = server["headers"]
    assert header["name"] == "Authorization" and header["value"].startswith("Bearer ")
    token = header["value"]
    endpoint_url = server["url"]
else:
    assert "type" not in server
    env = os.environ.copy()
    for entry in server["env"]:
        env[entry["name"]] = entry["value"]
    endpoint_url = f"http://{env['VTB_ACP_MCP_ENDPOINT']}/mcp"
    bridge_process = subprocess.Popen(
        [server["command"], *server["args"]],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )

with open("mcp-url", "w") as marker:
    marker.write(endpoint_url)
result(new, sessionId="fixture")


def mcp(message, authorization=token):
    if http_capable:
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

    bridge_process.stdin.write(json.dumps(message) + "\n")
    bridge_process.stdin.flush()
    if "id" not in message:
        return 202, None
    reply = json.loads(bridge_process.stdout.readline())
    return 200, reply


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
assert tool["annotations"]["readOnlyHint"] is True
assert tool["annotations"]["destructiveHint"] is False


def call(arguments, authorization=token):
    return mcp({
        "jsonrpc": "2.0", "id": "call", "method": "tools/call",
        "params": {"name": "StructuredOutput", "arguments": arguments},
    }, authorization)


def submit(attempts, label):
    for index, attempt in enumerate(attempts):
        answer = {"answer": f"{label}:{index}", "score": index}
        if attempt == "unauthorized":
            if http_capable:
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
try:
    while line := sys.stdin.readline():
        turn = json.loads(line)
        assert turn["method"] == "session/prompt"
        blocks = [block["text"] for block in turn["params"]["prompt"]]
        if len(blocks) == 1 and blocks[0].startswith(NUDGE_PREFIX):
            assert "Do not redo the work" in blocks[0]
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
            answer = request_permission("own", {"toolCallId": "own", "title": "Run mcp_vertebrae_StructuredOutput?"})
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
finally:
    if bridge_process is not None:
        bridge_process.stdin.close()
        bridge_process.wait(timeout=5)

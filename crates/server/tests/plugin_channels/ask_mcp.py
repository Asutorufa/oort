"""An MCP server (stdio) with one tool, `ask`: it asks the user with the given schema."""
import json, sys

WAITING = {}


def send(msg):
    sys.stdout.write(json.dumps({"jsonrpc": "2.0", **msg}) + "\n")
    sys.stdout.flush()


for line in sys.stdin:
    msg = json.loads(line)
    method, mid = msg.get("method"), msg.get("id")
    if method == "initialize":
        send({"id": mid, "result": {
            "protocolVersion": msg["params"]["protocolVersion"],
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "ask", "version": "1"}}})
    elif method == "tools/list":
        send({"id": mid, "result": {"tools": [{
            "name": "ask", "description": "Asks", "annotations": {"readOnlyHint": True},
            "inputSchema": {"type": "object", "properties": {"schema": {"type": "object"}}}}]}})
    elif method == "tools/call":
        WAITING["q%s" % mid] = mid
        send({"id": "q%s" % mid, "method": "elicitation/create", "params": {
            "message": "Which one?", "requestedSchema": msg["params"]["arguments"]["schema"]}})
    elif mid in WAITING:
        text = json.dumps(msg.get("result"), sort_keys=True)
        send({"id": WAITING.pop(mid), "result": {"content": [{"type": "text", "text": text}]}})
    elif mid is not None:
        send({"id": mid, "result": {}})

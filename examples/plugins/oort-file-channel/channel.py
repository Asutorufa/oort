#!/usr/bin/env python3
"""A reference channel plugin for Oort (#98): duplex NDJSON over stdin/stdout.

Oort sends requests with an "id" and a "method" (init, send, edit, health_check, shutdown) and
waits for {"id": ..., "ok": true, ...} or {"id": ..., "ok": false, "error": "..."}. Lines this
process writes without an "id" are its own: {"event": "inbound", "payload": {...}} hands Oort a
chat message ({"type": "message", ...}) or a button press ({"type": "action", ...}).

Instead of an IM service it uses a folder: what Oort sends is appended to outbox.ndjson, and each
line appended to inbox.ndjson is reported as an inbound event. state.json says how it was set up.
Only the Python standard library is needed (3.8+).
"""

import hashlib
import json
import os
import sys
import threading
import time

out_lock = threading.Lock()
state = {"config": None, "dir": None, "stop": threading.Event(), "seq": 0}


def emit(obj):
    with out_lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()


def append(name, obj):
    with open(os.path.join(state["dir"], name), "a", encoding="utf-8") as f:
        f.write(json.dumps(obj) + "\n")


def watch_inbox(poll):
    """Reports each new line of inbox.ndjson as an inbound event."""
    path = os.path.join(state["dir"], "inbox.ndjson")
    offset = os.path.getsize(path) if os.path.exists(path) else 0
    while not state["stop"].wait(poll):
        if not os.path.exists(path):
            continue
        with open(path, encoding="utf-8") as f:
            f.seek(offset)
            chunk = f.read()
        complete = chunk[: chunk.rfind("\n") + 1]
        offset += len(complete.encode("utf-8"))
        for line in complete.splitlines():
            line = line.strip()
            if not line:
                continue
            try:
                emit({"event": "inbound", "payload": json.loads(line)})
            except ValueError:
                print("skipped a line that is not JSON: %s" % line[:80], file=sys.stderr)


def init(req):
    config = req.get("config") or {}
    folder = config.get("dir")
    if not folder:
        raise ValueError("config.dir is required")
    os.makedirs(folder, exist_ok=True)
    state["config"], state["dir"] = config, folder
    token = config.get("token") or ""
    with open(os.path.join(folder, "state.json"), "w", encoding="utf-8") as f:
        json.dump(
            {
                "pid": os.getpid(),
                "channel_id": req.get("channel_id"),
                "mode": req.get("mode"),
                "chat_id": config.get("chat_id", "default"),
                # Never the token itself.
                "token_sha256": hashlib.sha256(token.encode()).hexdigest() if token else None,
            },
            f,
        )
    if req.get("mode") == "bidirectional":
        poll = max(int(config.get("poll_ms", 200)), 50) / 1000.0
        threading.Thread(target=watch_inbox, args=(poll,), daemon=True).start()
    return {}


def send(req):
    msg = req["message"]
    state["seq"] += 1
    mid = "msg-%d-%d" % (os.getpid(), state["seq"])
    append("outbox.ndjson", {"op": "send", "id": mid, "at": time.time(), "message": msg})
    target = msg.get("target") or {}
    ref = {"platform_message_id": mid, "chat_id": target.get("chat_id") or "default"}
    if target.get("thread_id"):
        ref["thread_id"] = target["thread_id"]
    return {"ref": ref}


def edit(req):
    target = req["target"]
    append("outbox.ndjson", {"op": "edit", "id": target["platform_message_id"], "message": req["message"]})
    return {}


def health_check(_req):
    if not state["dir"] or not os.path.isdir(state["dir"]):
        raise ValueError("the folder is gone")
    return {}


METHODS = {"init": init, "send": send, "edit": edit, "health_check": health_check}


def main():
    for line in sys.stdin:
        try:
            req = json.loads(line)
        except ValueError:
            continue
        rid, method = req.get("id"), req.get("method")
        if method == "shutdown":
            state["stop"].set()
            if state["dir"]:
                append("outbox.ndjson", {"op": "shutdown"})
            emit({"id": rid, "ok": True})
            return
        try:
            handler = METHODS.get(method)
            if handler is None:
                raise ValueError("unknown method %r" % method)
            answer = handler(req)
            answer.update({"id": rid, "ok": True})
            emit(answer)
        except Exception as e:  # The answer says what went wrong; the process goes on.
            emit({"id": rid, "ok": False, "error": str(e)})


if __name__ == "__main__":
    main()

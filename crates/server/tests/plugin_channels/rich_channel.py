"""A channel plugin with every capability (#282), for the tests: what Oort asks is appended to
log.ndjson, each line of inbox.ndjson is reported as an inbound event, and answers.json maps a
method to answers used up one by one."""
import json, os, sys, threading, time

lock = threading.Lock()
here = os.getcwd()
seq = 0


def emit(obj):
    with lock:
        sys.stdout.write(json.dumps(obj) + "\n")
        sys.stdout.flush()


def log(obj):
    with open(os.path.join(here, "log.ndjson"), "a", encoding="utf-8") as f:
        f.write(json.dumps(obj) + "\n")


def watch():
    path, offset = os.path.join(here, "inbox.ndjson"), 0
    while True:
        time.sleep(0.02)
        if not os.path.exists(path):
            continue
        with open(path, "rb") as f:
            f.seek(offset)
            chunk = f.read()
        whole = chunk[: chunk.rfind(b"\n") + 1]
        offset += len(whole)
        for line in whole.splitlines():
            emit({"event": "inbound", "payload": json.loads(line)})


def planned(method):
    try:
        with open(os.path.join(here, "answers.json"), encoding="utf-8") as f:
            answers = json.load(f)
    except (OSError, ValueError):
        return None
    if not answers.get(method):
        return None
    first = answers[method].pop(0)
    with open(os.path.join(here, "answers.json"), "w", encoding="utf-8") as f:
        json.dump(answers, f)
    return first


threading.Thread(target=watch, daemon=True).start()
for line in sys.stdin:
    req = json.loads(line)
    method = req["method"]
    answer = {"id": req["id"], "ok": True}
    # The files are gone once the request was answered.
    for a in (req.get("message") or {}).get("attachments", []):
        if a.get("path"):
            with open(a["path"], "rb") as f:
                a["content"] = f.read().decode("utf-8", "replace")
    if method == "init":
        answer["formats"] = ["plain", "markdown"]
        answer["max_message_len"] = 300
    elif method in ("send", "stream_start"):
        seq += 1
        target = req["message"]["target"]
        answer["ref"] = {"platform_message_id": "m%d" % seq, "chat_id": target["chat_id"]}
        req["ref"] = answer["ref"]["platform_message_id"]
    elif method == "webhook":
        r = req["request"]
        answer["status"] = 202
        answer["headers"] = {"content-type": "text/plain", "x-from": "plugin"}
        answer["body"] = "%s %s %s" % (r["method"], r["path"], r.get("body", ""))
    planned_answer = planned(method)
    if planned_answer:
        answer = {"id": req["id"], **planned_answer}
    log(req)
    emit(answer)
    if method == "shutdown":
        break

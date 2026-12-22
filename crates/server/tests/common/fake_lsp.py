"""A tiny language server over the words of `*.toy` files, for the workspace editor tests."""
import glob, json, os, re, sys
from urllib.parse import unquote, urlparse

docs, root, log = {}, "", open("lsp.log", "a", buffering=1)


def send(msg):
    body = json.dumps({"jsonrpc": "2.0", **msg}).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def path(uri):
    return unquote(urlparse(uri).path)


def text(p):
    return docs[p] if p in docs else open(p).read()


def rng(line, start, end):
    return {"start": {"line": line, "character": start}, "end": {"line": line, "character": end}}


def places(name):
    files = sorted(set(glob.glob(root + "/**/*.toy", recursive=True)) | set(docs))
    for p in files:
        for i, line in enumerate(text(p).splitlines()):
            for m in re.finditer(r"\b%s\b" % re.escape(name), line):
                yield p, i, m, line.startswith("def " + name)


def loc(p, i, m):
    return {"uri": "file://" + p, "range": rng(i, m.start(), m.end())}


def word(params):
    pos = params["position"]
    line = text(path(params["textDocument"]["uri"])).splitlines()[pos["line"]]
    for m in re.finditer(r"\w+", line):
        if m.start() <= pos["character"] <= m.end():
            return m.group()
    return ""


def publish(p):
    items = [
        {"range": rng(i, l.index("BUG"), l.index("BUG") + 3), "severity": 1, "source": "toy", "message": "a bug"}
        for i, l in enumerate(text(p).splitlines())
        if "BUG" in l
    ]
    send({"method": "textDocument/publishDiagnostics", "params": {"uri": "file://" + p, "diagnostics": items}})


def answer(method, params):
    global root
    if method == "initialize":
        root = path(params["rootUri"]).rstrip("/")
        names = "references implementation hover documentSymbol workspaceSymbol documentFormatting callHierarchy"
        caps = {n + "Provider": True for n in names.split()}
        return {"capabilities": {"textDocumentSync": 1, "definitionProvider": True,
                                 "renameProvider": {"prepareProvider": True}, **caps}}
    if method == "textDocument/definition":
        return [loc(p, i, m) for p, i, m, d in places(word(params)) if d]
    if method == "textDocument/references":
        return [loc(p, i, m) for p, i, m, _ in places(word(params))]
    if method == "textDocument/implementation":
        return []
    if method == "textDocument/hover":
        return {"contents": {"language": "toy", "value": "def " + word(params)}}
    if method == "textDocument/documentSymbol":
        p = path(params["textDocument"]["uri"])
        return [
            {"name": l.split()[1], "kind": 12, "range": rng(i, 0, len(l)), "selectionRange": rng(i, 4, len(l))}
            for i, l in enumerate(text(p).splitlines())
            if l.startswith("def ")
        ]
    if method == "workspace/symbol":
        return [
            {"name": m.group(), "kind": 12, "location": loc(p, i, m)}
            for p, i, m, d in places(params["query"])
            if d
        ]
    if method == "textDocument/prepareCallHierarchy":
        w = word(params)
        return [{"name": w, "kind": 12, "uri": "file://" + root + "/a.toy", "range": rng(0, 0, 1), "selectionRange": rng(0, 0, 1)}]
    if method == "callHierarchy/incomingCalls":
        return [
            {"from": {**params["item"], "name": "caller", "uri": "file://" + p}, "fromRanges": [loc(p, i, m)["range"]]}
            for p, i, m, d in places(params["item"]["name"])
            if not d
        ]
    if method == "textDocument/formatting":
        lines = text(path(params["textDocument"]["uri"])).splitlines()
        return [{"range": rng(i, len(l.rstrip()), len(l)), "newText": ""} for i, l in enumerate(lines) if l != l.rstrip()]
    if method == "textDocument/prepareRename":
        return rng(0, 0, 1) if word(params) else None
    if method == "textDocument/rename":
        if not params["newName"].isidentifier():
            raise ValueError("not an identifier")
        changes = {}
        for p, i, m, _ in places(word(params)):
            changes.setdefault("file://" + p, []).append({"range": rng(i, m.start(), m.end()), "newText": params["newName"]})
        return {"changes": changes}
    return None


while True:
    size = 0
    while (header := sys.stdin.buffer.readline().strip()):
        if header.lower().startswith(b"content-length:"):
            size = int(header.split(b":")[1])
    if not size:
        break
    msg = json.loads(sys.stdin.buffer.read(size))
    method, params = msg.get("method"), msg.get("params") or {}
    if "id" in msg and method:
        try:
            send({"id": msg["id"], "result": answer(method, params)})
        except ValueError as e:
            send({"id": msg["id"], "error": {"code": -32602, "message": str(e)}})
        continue
    if method == "exit":
        break
    doc = params.get("textDocument", {})
    p = path(doc["uri"]) if doc else ""
    if method == "textDocument/didOpen":
        docs[p] = doc["text"]
        publish(p)
    elif method == "textDocument/didChange":
        docs[p] = params["contentChanges"][-1]["text"]
        publish(p)
    elif method == "textDocument/didClose":
        docs.pop(p, None)
    changed = [os.path.basename(path(c["uri"])) + ":" + str(c["type"]) for c in params.get("changes", [])]
    log.write(" ".join([method or "", os.path.basename(p), *changed]).strip() + "\n")

#!/usr/bin/env python3
"""Jira tickets for oort: one JSON request on stdin, one JSON answer on stdout.

Environment:
  JIRA_BASE_URL              https://example.atlassian.net or a Data Center address
  JIRA_EMAIL, JIRA_API_TOKEN Jira Cloud credentials
  JIRA_TOKEN                 personal access token (Data Center); used when JIRA_EMAIL is not set
Optional:
  JIRA_DONE_STATUS           status a finished ticket moves to, e.g. "In Review"
  OORT_JIRA_LABEL            label that hands a ticket to oort (webhook; default: oort)
  OORT_JIRA_STATUS           status that does so (webhook; default: AI Ready)
  OORT_JIRA_MENTION          mention that calls it in comments (default: @oort)
  OORT_JIRA_PROJECTS         JSON object: Jira project key -> oort project id
"""

import base64
import json
import os
import sys
import urllib.parse
import urllib.request

ENV = os.environ
LABEL = ENV.get("OORT_JIRA_LABEL", "oort")
STATUS = ENV.get("OORT_JIRA_STATUS", "AI Ready")
MENTION = ENV.get("OORT_JIRA_MENTION", "@oort")
# Starts oort's own comments, so they never start another run.
MARKER = "[oort]"
IGNORE = {"action": "ignore"}


def api(path, body=None):
    if ENV.get("JIRA_EMAIL"):
        pair = f"{ENV['JIRA_EMAIL']}:{ENV.get('JIRA_API_TOKEN', '')}"
        auth = "Basic " + base64.b64encode(pair.encode()).decode()
    else:
        auth = f"Bearer {ENV.get('JIRA_TOKEN', '')}"
    req = urllib.request.Request(
        ENV["JIRA_BASE_URL"].rstrip("/") + "/rest/api/2/" + path,
        data=None if body is None else json.dumps(body).encode(),
        headers={
            "Authorization": auth,
            "Accept": "application/json",
            "Content-Type": "application/json",
            "User-Agent": "oort-jira-plugin",
        },
    )
    with urllib.request.urlopen(req, timeout=12) as r:
        text = r.read()
    return json.loads(text) if text.strip() else {}


def event(issue, dedup, comment=None):
    key, f = issue["key"], issue.get("fields") or {}
    summary = f.get("summary") or ""
    text = [f"{key}: {summary}", "", f.get("description") or ""]
    if f.get("parent"):
        text.append(f"\nParent: {f['parent'].get('key')}")
    for sub in f.get("subtasks") or []:
        text.append(f"Subtask: {sub.get('key')} {(sub.get('fields') or {}).get('summary', '')}")
    if comment:
        who = (comment.get("author") or {}).get("displayName")
        text.append(f"\nNew comment by {who}:\n{comment.get('body')}")
    projects = json.loads(ENV.get("OORT_JIRA_PROJECTS") or "{}")
    return {
        "action": "dispatch",
        "dedup_key": dedup,
        "entity_key": key,
        "title": summary,
        "project_id": projects.get(key.rsplit("-", 1)[0]),
        "prompt": "\n".join(str(t) for t in text),
        "metadata": {"source": "jira", "key": key, "summary": summary},
    }


def calls_oort(comment):
    body = str((comment or {}).get("body") or "")
    return MENTION in body and not body.startswith(MARKER)


def webhook(request):
    body = request["body"] or {}
    kind, issue = body.get("webhookEvent", ""), body.get("issue")
    if not issue:
        return IGNORE
    fields = issue.get("fields") or {}
    stamp = f"jira:{issue['key']}:{kind}:{body.get('timestamp')}"
    if kind == "comment_created":
        comment = body.get("comment")
        return event(issue, stamp, comment) if calls_oort(comment) else IGNORE
    if kind == "jira:issue_created":
        ready = LABEL in (fields.get("labels") or [])
        ready = ready or (fields.get("status") or {}).get("name") == STATUS
        return event(issue, stamp) if ready else IGNORE
    if kind == "jira:issue_updated":
        # Only the change that hands it over, not every later edit.
        for c in (body.get("changelog") or {}).get("items") or []:
            before, after = c.get("fromString") or "", c.get("toString") or ""
            if c.get("field") == "status" and after == STATUS:
                return event(issue, stamp)
            if c.get("field") == "labels" and LABEL in after.split() and LABEL not in before.split():
                return event(issue, stamp)
    return IGNORE


def poll(request):
    """The cursor holds the tickets of the last poll and the newest comment of each."""
    seen = request.get("cursor") or {}
    query = urllib.parse.urlencode(
        {
            "jql": request["query_text"],
            "maxResults": 50,
            "fields": "summary,description,status,labels,parent,subtasks,comment,updated",
        }
    )
    cloud = ".atlassian.net" in ENV["JIRA_BASE_URL"]
    found = api(("search/jql?" if cloud else "search?") + query).get("issues") or []
    now, events = {}, []
    for issue in found:
        key, f = issue["key"], issue.get("fields") or {}
        comments = (f.get("comment") or {}).get("comments") or []
        last = comments[-1] if comments else {}
        now[key] = last.get("id")
        if key not in seen:
            events.append(event(issue, f"jira:{key}:{f.get('updated')}"))
        elif seen[key] != now[key] and calls_oort(last):
            events.append(event(issue, f"jira:{key}:comment:{last['id']}", last))
    return {"cursor": now, "events": events}


def write_back(request):
    key = (request.get("metadata") or {}).get("key")
    if not key or not ENV.get("JIRA_BASE_URL"):
        return {}
    ok = request["status"] == "ok"
    text = request.get("summary") or "No answer."
    if not ok:
        text = f"The run did not finish: {request.get('error')}\n\n{text}"
    if request.get("branch"):
        text += f"\n\nBranch: {request['branch']}"
    path = "issue/" + urllib.parse.quote(key)
    api(f"{path}/comment", {"body": f"{MARKER} {text}"})
    detail, target = "comment", ENV.get("JIRA_DONE_STATUS")
    if ok and target:
        for t in api(f"{path}/transitions").get("transitions") or []:
            if target in (t.get("name"), (t.get("to") or {}).get("name")):
                api(f"{path}/transitions", {"transition": {"id": t["id"]}})
                detail = f"comment + status → {target}"
                break
    url = f"{ENV['JIRA_BASE_URL'].rstrip('/')}/browse/{key}"
    return {"ok": True, "target": "Jira", "detail": detail, "url": url}


if __name__ == "__main__":
    request = json.load(sys.stdin)
    handler = {"on_result": write_back, "poll": poll}.get(request["event"], webhook)
    print(json.dumps(handler(request)))

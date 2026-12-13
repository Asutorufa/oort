#!/usr/bin/env python3
"""GitHub events for oort: one JSON request on stdin, one JSON answer on stdout.

Environment (all optional):
  OORT_GITHUB_LABEL          label that hands an issue to oort (default: oort-auto)
  OORT_GITHUB_MENTION        mention that calls it in comments (default: @oort)
  OORT_GITHUB_ALLOW_ANYONE   "1": also react to people without write access to the repository
  OORT_GITHUB_PROJECTS       JSON object: "owner/repo" -> oort project id
  GITHUB_TOKEN               posts the result as a comment; without it nothing is posted
  GITHUB_API_URL             for GitHub Enterprise (default: https://api.github.com)
"""

import json
import os
import sys
import urllib.request

LABEL = os.environ.get("OORT_GITHUB_LABEL", "oort-auto")
MENTION = os.environ.get("OORT_GITHUB_MENTION", "@oort")
# Marks oort's own comments, so they never start another run.
MARKER = "<!-- oort -->"
TRUSTED = {"OWNER", "MEMBER", "COLLABORATOR"}
IGNORE = {"action": "ignore"}


def trusted(item):
    if os.environ.get("OORT_GITHUB_ALLOW_ANYONE") == "1":
        return True
    return item.get("author_association") in TRUSTED


def thread(item, is_pr):
    """Entity key, title and text of an issue or pull request."""
    number = item["number"]
    entity = f"{'PR' if is_pr else 'Issue'} #{number}"
    text = f"{entity}: {item.get('title', '')}\n{item.get('html_url', '')}\n\n{item.get('body') or ''}"
    return entity, item.get("title", ""), text, number


def dispatch(request):
    headers, body = request["headers"], request["body"] or {}
    kind, action = headers.get("x-github-event", ""), body.get("action", "")
    repo = (body.get("repository") or {}).get("full_name", "")

    if kind == "issues" and action == "labeled":
        # Labelling needs triage rights, so the issue may come from anyone.
        if (body.get("label") or {}).get("name") != LABEL:
            return IGNORE
        entity, title, text, number = thread(body["issue"], False)
    elif kind == "pull_request" and action in ("opened", "synchronize", "labeled"):
        pr = body["pull_request"]
        if action == "labeled":
            if (body.get("label") or {}).get("name") != LABEL:
                return IGNORE
        elif not trusted(pr) or pr.get("draft"):
            return IGNORE
        entity, title, text, number = thread(pr, True)
        head, base = pr.get("head") or {}, pr.get("base") or {}
        text += f"\n\nEvent: {action}. Branch {head.get('ref')} ({head.get('sha')}) into {base.get('ref')}."
    elif kind == "issue_comment" and action == "created":
        comment, issue = body["comment"], body["issue"]
        said = comment.get("body") or ""
        if MARKER in said or MENTION not in said or not trusted(comment):
            return IGNORE
        entity, title, text, number = thread(issue, "pull_request" in issue)
        text += f"\n\nNew comment by {(comment.get('user') or {}).get('login')}:\n{said}"
    elif kind == "workflow_run" and action == "completed":
        run = body["workflow_run"]
        if run.get("conclusion") != "failure":
            return IGNORE
        pulls = run.get("pull_requests") or []
        number = pulls[0]["number"] if pulls else None
        entity = f"PR #{number}" if number else f"CI {run.get('head_branch')}"
        title = f"{run.get('name')} failed"
        text = (
            f"Workflow \"{run.get('name')}\" failed on {run.get('head_branch')} "
            f"({run.get('head_sha')}).\n{run.get('html_url')}"
        )
    else:
        return IGNORE

    projects = json.loads(os.environ.get("OORT_GITHUB_PROJECTS") or "{}")
    return {
        "action": "dispatch",
        "dedup_key": headers.get("x-github-delivery"),
        # With several repositories behind one trigger, #7 alone would mix them up.
        "entity_key": f"{repo} {entity}" if projects else entity,
        "title": title,
        "project_id": projects.get(repo),
        "prompt": f"Repository: {repo}\n{text}",
        "metadata": {"source": "github", "repo": repo, "number": number},
    }


def write_back(request):
    token, meta = os.environ.get("GITHUB_TOKEN"), request.get("metadata") or {}
    if not token or not meta.get("number"):
        return {}
    ok = request["status"] == "ok"
    lines = [request.get("summary") or request.get("error") or "No answer."]
    if not ok:
        lines.insert(0, f"The run did not finish: {request.get('error')}\n")
    if request.get("branch"):
        lines.append(f"\nBranch: `{request['branch']}`")
    lines.append(MARKER)
    api = os.environ.get("GITHUB_API_URL", "https://api.github.com").rstrip("/")
    req = urllib.request.Request(
        f"{api}/repos/{meta['repo']}/issues/{meta['number']}/comments",
        data=json.dumps({"body": "\n".join(lines)}).encode(),
        headers={
            "Authorization": f"Bearer {token}",
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
            "User-Agent": "oort-github-plugin",
        },
    )
    with urllib.request.urlopen(req, timeout=15) as r:
        url = json.load(r).get("html_url")
    return {"ok": True, "target": "GitHub", "detail": "comment", "url": url}


if __name__ == "__main__":
    request = json.load(sys.stdin)
    print(json.dumps(write_back(request) if request["event"] == "on_result" else dispatch(request)))

"""Formatting, Markdown-to-Telegram-HTML conversion, and keyboard helpers."""

import html
import re

TELEGRAM_MAX_LEN = 4096
TELEGRAM_CAPTION_MAX_LEN = 1024
TELEGRAM_CALLBACK_DATA_MAX_BYTES = 64
TELEGRAM_COMMAND_DESC_MAX_LEN = 256

SEVERITY_BADGE = {
    "ok": "✅ ",
    "warn": "⚠️ ",
    "danger": "🚨 ",
}

_FENCE_RE = re.compile(
    r"(^|\n)(`{3,}|~{3,})([A-Za-z0-9_+#.-]*)[ \t]*\n(.*?)\n?\2[ \t]*(?=\n|$)",
    re.DOTALL,
)
_INLINE_CODE_RE = re.compile(r"`([^`\n]+)`")
_LINK_RE = re.compile(
    r"\[([^\]\n]+)\]\(((?:https?|tg)://[^)\s]+|mailto:[^)\s]+)\)"
)
_HEADING_RE = re.compile(r"^#{1,6}[ \t]+(.+?)[ \t]*$", re.MULTILINE)
_BOLD_ITALIC_RE = re.compile(r"\*\*\*([^\n]+?)\*\*\*")
_BOLD_RE = re.compile(r"\*\*([^\n]+?)\*\*|(?<!\w)__([^\n]+?)__(?!\w)")
_STRIKE_RE = re.compile(r"~~([^\n]+?)~~")
_ITALIC_RE = re.compile(
    r"(?<!\*)\*(?!\s)([^\n]+?)(?<!\s)\*(?!\*)|(?<!\w)_(?!\s)([^\n]+?)(?<!\s)_(?!\w)"
)
_LOCAL_URL_RE = re.compile(
    r"^https?://(localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:/|$)", re.I
)
_COMMAND_NAME_RE = re.compile(r"^[a-z0-9_]{1,32}$")


def is_local_url(url):
    return bool(_LOCAL_URL_RE.match(url))


def clip_plain(text, limit):
    if len(text) <= limit:
        return text
    if limit <= 1:
        return "…"[:limit]
    return text[: limit - 1].rstrip() + "…"


def _escape_with_budget(raw, budget):
    escaped = html.escape(raw, quote=False)
    if len(escaped) <= budget:
        return escaped
    trimmed = raw
    target = max(0, budget - 1)
    while len(html.escape(trimmed, quote=False)) > target and trimmed:
        cut = max(1, len(html.escape(trimmed, quote=False)) - budget + 1)
        trimmed = trimmed[:-cut]
    return html.escape(trimmed.rstrip(), quote=False) + ("…" if budget > 0 else "")


def _make_sentinel(text):
    token = "OORTPH"
    while token in text:
        token += "X"
    return token


def _convert_blockquotes(escaped_text):
    lines = escaped_text.split("\n")
    out = []
    quote = []

    def flush():
        if quote:
            out.append("<blockquote>%s</blockquote>" % "\n".join(quote))
            quote.clear()

    for line in lines:
        if line == "&gt;" or line.startswith("&gt; "):
            quote.append(line[5:] if line.startswith("&gt; ") else "")
        else:
            flush()
            out.append(line)
    flush()
    return "\n".join(out)


def markdown_to_html(text):
    """Converts common Markdown to Telegram Bot API HTML safely."""
    sentinel = _make_sentinel(text)
    saved = []

    def stash(fragment):
        key = "\x00%s_%d\x00" % (sentinel, len(saved))
        saved.append(fragment)
        return key

    def replace_fence(match):
        lead, _ticks, lang, code = match.groups()
        escaped = html.escape(code, quote=False)
        if lang:
            tag = '<pre><code class="language-%s">%s</code></pre>' % (
                html.escape(lang, quote=True),
                escaped,
            )
        else:
            tag = "<pre>%s</pre>" % escaped
        return lead + stash(tag)

    work = _FENCE_RE.sub(replace_fence, text)
    work = _INLINE_CODE_RE.sub(
        lambda m: stash("<code>%s</code>" % html.escape(m.group(1), quote=False)),
        work,
    )
    work = _LINK_RE.sub(
        lambda m: stash(
            '<a href="%s">%s</a>'
            % (html.escape(m.group(2), quote=True), html.escape(m.group(1), quote=False))
        ),
        work,
    )

    work = html.escape(work, quote=False)
    work = _convert_blockquotes(work)
    work = _HEADING_RE.sub(r"<b>\1</b>", work)
    work = _BOLD_ITALIC_RE.sub(r"<b><i>\1</i></b>", work)
    work = _BOLD_RE.sub(lambda m: "<b>%s</b>" % (m.group(1) or m.group(2)), work)
    work = _STRIKE_RE.sub(r"<s>\1</s>", work)
    work = _ITALIC_RE.sub(lambda m: "<i>%s</i>" % (m.group(1) or m.group(2)), work)

    # Restore in reverse order so nested placeholders resolve properly.
    for idx in range(len(saved) - 1, -1, -1):
        key = "\x00%s_%d\x00" % (sentinel, idx)
        work = work.replace(key, saved[idx])
    return work


def format_message(msg, parse_mode):
    title = (msg.get("title") or "").strip()
    body = (msg.get("text") or "").strip()
    severity = msg.get("severity") or "info"
    url = (msg.get("url") or "").strip()
    msg_format = msg.get("format") or "plain"

    if parse_mode == "HTML":
        header = ""
        if title:
            badge = SEVERITY_BADGE.get(severity, "")
            header = "%s<b>%s</b>" % (badge, html.escape(title, quote=False))
        footer = ""
        if url:
            if is_local_url(url):
                footer = "<code>%s</code>" % html.escape(url, quote=False)
            else:
                footer = '<a href="%s">Open in Oort</a>' % html.escape(url, quote=True)

        # Reserve room for header, footer, and separators so we never cut an HTML tag.
        overhead = len(header) + len(footer) + (4 if header and footer else 2 if (header or footer) else 0)
        body_budget = max(0, TELEGRAM_MAX_LEN - overhead)

        if msg_format == "markdown" and body:
            rendered_body = markdown_to_html(body)
            if len(rendered_body) > body_budget:
                rendered_body = _escape_with_budget(body, body_budget)
        else:
            rendered_body = _escape_with_budget(body, body_budget)

        parts = [p for p in (header, rendered_body, footer) if p]
        rendered = "\n\n".join(parts) or "…"
        return rendered, "HTML"

    header = ""
    if title:
        badge = SEVERITY_BADGE.get(severity, "")
        header = "%s%s" % (badge, title)
    parts = [p for p in (header, body, url) if p]
    rendered = "\n\n".join(parts) or "…"
    return clip_plain(rendered, TELEGRAM_MAX_LEN), None


def build_rich_markdown(msg):
    """Builds Markdown for Telegram Bot API InputRichMessage.markdown."""
    title = (msg.get("title") or "").strip()
    body = (msg.get("text") or "").strip()
    severity = msg.get("severity") or "info"
    url = (msg.get("url") or "").strip()
    parts = []
    if title:
        badge = SEVERITY_BADGE.get(severity, "")
        parts.append("**%s%s**" % (badge, title))
    if body:
        parts.append(body)
    if url:
        if is_local_url(url):
            parts.append("`%s`" % url)
        else:
            parts.append("[Open in Oort](%s)" % url)
    return "\n\n".join(parts) or "…"


def should_use_rich_message(msg, parse_mode):
    return parse_mode == "HTML" and (msg.get("format") or "plain") == "markdown" and bool((msg.get("text") or "").strip())


def can_fallback_from_rich(err):
    code = getattr(err, "error_code", None)
    if code in (401, 403, 429):
        return False
    low = str(err).lower()
    if any(fatal in low for fatal in ("chat not found", "bot was blocked", "user is deactivated", "message is not modified")):
        return False
    return code in (400, 404, 405, 501)


def build_keyboard(actions, log_err=None):
    if not actions:
        return None
    buttons = []
    for act in actions:
        aid = act.get("id")
        label = act.get("label") or aid
        if not aid:
            continue
        data = str(aid)
        if len(data.encode("utf-8")) > TELEGRAM_CALLBACK_DATA_MAX_BYTES:
            if log_err:
                log_err("skipping button with callback_data > 64 bytes: %r" % data[:32])
            continue
        buttons.append({"text": str(label), "callback_data": data})
    if not buttons:
        return None
    total_label_len = sum(len(b["text"]) for b in buttons)
    if len(buttons) <= 3 and total_label_len <= 36:
        return {"inline_keyboard": [buttons]}
    return {"inline_keyboard": [[b] for b in buttons]}


def build_bot_commands(commands):
    """Converts Oort set_commands entries to Telegram BotCommand objects."""
    out = []
    seen = set()
    for cmd in commands or []:
        raw_name = str(cmd.get("name") or "").strip().lstrip("/").lower()
        if not _COMMAND_NAME_RE.match(raw_name) or raw_name in seen:
            continue
        seen.add(raw_name)
        args = str(cmd.get("args") or "").strip()
        desc = str(cmd.get("description") or "").strip()
        if args and desc:
            full_desc = "%s — %s" % (args, desc)
        else:
            full_desc = desc or args or raw_name
        out.append({
            "command": raw_name,
            "description": clip_plain(full_desc, TELEGRAM_COMMAND_DESC_MAX_LEN),
        })
    return out


def strip_bot_mention_from_command(text, bot_username):
    """Turn '/new@mybot hello' into '/new hello' so Oort's inbound router recognizes it."""
    if not bot_username or not text.startswith("/"):
        return text
    pattern = r"^(/[A-Za-z0-9_]+)@" + re.escape(bot_username) + r"(?=\s|$)"
    return re.sub(pattern, r"\1", text, count=1, flags=re.IGNORECASE)


def message_mentions_bot(msg, text, bot_id, bot_username):
    reply = msg.get("reply_to_message") or {}
    reply_from = reply.get("from") or {}
    if bot_id is not None and reply_from.get("id") == bot_id:
        return True
    if not bot_username:
        return False
    needle = "@" + bot_username.lower()
    if needle in text.lower():
        return True
    for ent in msg.get("entities") or msg.get("caption_entities") or []:
        if ent.get("type") in ("mention", "bot_command"):
            off = ent.get("offset", 0)
            length = ent.get("length", 0)
            segment = text[off : off + length].lower()
            if segment == needle or segment.endswith(needle):
                return True
    return False

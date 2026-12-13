#!/usr/bin/env python3
"""Telegram Bot channel plugin for Oort (#98): duplex NDJSON over stdin/stdout.

Speaks Oort's channel protocol (init, send, edit, health_check, shutdown + inbound events)
against the Telegram Bot API using only the Python 3.8+ standard library.

Features:
- Outbound notifications with HTML or plain formatting, severity icons, and Oort session links
- Inline keyboard Approve/Deny buttons and in-place edits when approvals settle
- Forum topic (message_thread_id) and reply threading support
- Bidirectional chat via getUpdates long polling (direct messages, group @mentions, /commands)
- Stickers (the `stickers` capability): uploaded once with sendSticker, then sent by file_id
"""

import base64
import html
import json
import re
import sys
import threading
import urllib.error
import urllib.request
import uuid

TELEGRAM_MAX_LEN = 4096
OUTBOUND_TIMEOUT = 7.0
INIT_TIMEOUT = 10.0

SEVERITY_BADGE = {
    "ok": "✅ ",
    "warn": "⚠️ ",
    "danger": "🚨 ",
}

out_lock = threading.Lock()
state = {
    "token": None,
    "api_base": "https://api.telegram.org",
    "chat_id": None,
    "thread_id": None,
    "parse_mode": "HTML",
    "disable_notification": False,
    "bot_id": None,
    "bot_username": None,
    "stop": threading.Event(),
}


def emit(obj):
    with out_lock:
        sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
        sys.stdout.flush()


def redact(text):
    token = state.get("token")
    if token and token in text:
        return text.replace(token, "<redacted>")
    return text


def log_err(msg):
    print(redact(str(msg)), file=sys.stderr, flush=True)


class TelegramApiError(Exception):
    def __init__(self, description, error_code=None, retry_after=None):
        super().__init__(description)
        self.error_code = error_code
        self.retry_after = retry_after


def tg_call(method, payload=None, timeout=OUTBOUND_TIMEOUT):
    body = json.dumps(payload or {}, ensure_ascii=False).encode("utf-8")
    return tg_request(method, body, "application/json; charset=utf-8", timeout)


def form_value(value):
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, (dict, list)):
        return json.dumps(value, ensure_ascii=False)
    return str(value)


def tg_upload(method, fields, file_field, filename, data, mime, timeout=OUTBOUND_TIMEOUT):
    """Calls `method` with `fields` and one file, as multipart/form-data."""
    boundary = uuid.uuid4().hex
    chunks = []
    for name, value in fields.items():
        chunks.append(
            (
                '--%s\r\nContent-Disposition: form-data; name="%s"\r\n\r\n%s\r\n'
                % (boundary, name, form_value(value))
            ).encode("utf-8")
        )
    chunks.append(
        (
            '--%s\r\nContent-Disposition: form-data; name="%s"; filename="%s"\r\n'
            "Content-Type: %s\r\n\r\n" % (boundary, file_field, filename, mime)
        ).encode("utf-8")
        + data
        + b"\r\n"
    )
    chunks.append(("--%s--\r\n" % boundary).encode("utf-8"))
    return tg_request(method, b"".join(chunks), "multipart/form-data; boundary=" + boundary, timeout)


def tg_request(method, body, content_type, timeout):
    token = state["token"]
    if not token:
        raise ValueError("bot_token is not configured")
    url = "%s/bot%s/%s" % (state["api_base"].rstrip("/"), token, method)
    req = urllib.request.Request(
        url,
        data=body,
        headers={"Content-Type": content_type},
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            raw = resp.read().decode("utf-8", errors="replace")
    except urllib.error.HTTPError as e:
        raw = e.read().decode("utf-8", errors="replace")
        try:
            data = json.loads(raw)
        except ValueError:
            raise TelegramApiError(
                "Telegram HTTP %d: %s" % (e.code, redact(raw[:200])),
                error_code=e.code,
            )
        desc = data.get("description") or ("HTTP %d" % e.code)
        params = data.get("parameters") or {}
        raise TelegramApiError(
            redact(desc),
            error_code=data.get("error_code", e.code),
            retry_after=params.get("retry_after"),
        )
    except urllib.error.URLError as e:
        raise TelegramApiError("Telegram request failed: %s" % redact(str(e.reason)))
    except OSError as e:
        raise TelegramApiError("Telegram request failed: %s" % redact(str(e)))

    try:
        data = json.loads(raw)
    except ValueError:
        raise TelegramApiError("Telegram returned non-JSON response")
    if not data.get("ok"):
        params = data.get("parameters") or {}
        raise TelegramApiError(
            redact(data.get("description") or "Telegram API error"),
            error_code=data.get("error_code"),
            retry_after=params.get("retry_after"),
        )
    return data.get("result")


def is_local_url(url):
    return bool(re.match(r"^https?://(localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:/|$)", url, re.I))


def clip_plain(text, limit):
    if len(text) <= limit:
        return text
    if limit <= 1:
        return "…"[:limit]
    return text[: limit - 1].rstrip() + "…"


def format_message(msg, parse_mode):
    title = (msg.get("title") or "").strip()
    body = (msg.get("text") or "").strip()
    severity = msg.get("severity") or "info"
    url = (msg.get("url") or "").strip()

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

        # Reserve room for header, footer, and separators before escaping body so we never cut an HTML tag.
        overhead = len(header) + len(footer) + (4 if header and footer else 2 if (header or footer) else 0)
        body_budget = max(0, TELEGRAM_MAX_LEN - overhead)
        escaped_body = html.escape(body, quote=False)
        if len(escaped_body) > body_budget:
            # Trim raw body conservatively until escaped fits.
            raw = body
            while len(html.escape(raw, quote=False)) > max(0, body_budget - 1) and raw:
                cut = max(1, (len(html.escape(raw, quote=False)) - body_budget + 1))
                raw = raw[:-cut]
            escaped_body = html.escape(raw.rstrip(), quote=False) + ("…" if body_budget > 0 else "")

        parts = [p for p in (header, escaped_body, footer) if p]
        rendered = "\n\n".join(parts) or "…"
        return rendered, "HTML"

    # Plain text mode
    header = ""
    if title:
        badge = SEVERITY_BADGE.get(severity, "")
        header = "%s%s" % (badge, title)
    parts = [p for p in (header, body, url) if p]
    rendered = "\n\n".join(parts) or "…"
    return clip_plain(rendered, TELEGRAM_MAX_LEN), None


def build_keyboard(actions):
    if not actions:
        return None
    row = []
    for act in actions:
        aid = act.get("id")
        label = act.get("label") or aid
        if not aid:
            continue
        row.append({"text": str(label), "callback_data": str(aid)})
    if not row:
        return None
    return {"inline_keyboard": [row]}


def resolve_chat_and_thread(target):
    target = target or {}
    chat_id = (target.get("chat_id") or "").strip()
    used_default = False
    if not chat_id or chat_id == "default":
        chat_id = (state.get("chat_id") or "").strip()
        used_default = True
    if not chat_id or chat_id == "default":
        raise ValueError("chat_id is required: configure a default chat_id or bind a chat")

    thread_id = (target.get("thread_id") or "").strip() or None
    if not thread_id and (used_default or chat_id == state.get("chat_id")):
        thread_id = (state.get("thread_id") or "").strip() or None
    return chat_id, thread_id


def parse_int_id(val):
    try:
        return int(str(val).strip())
    except (TypeError, ValueError):
        return None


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


def handle_update(upd):
    if "callback_query" in upd:
        cq = upd["callback_query"]
        cq_id = cq.get("id")
        if cq_id:
            try:
                tg_call("answerCallbackQuery", {"callback_query_id": cq_id}, timeout=5.0)
            except Exception as e:
                log_err("answerCallbackQuery failed: %s" % e)
        sender = cq.get("from") or {}
        if sender.get("is_bot"):
            return
        sender_id = sender.get("id")
        action_id = cq.get("data")
        msg = cq.get("message") or {}
        chat = msg.get("chat") or {}
        chat_id = chat.get("id")
        if sender_id is None or chat_id is None or not action_id:
            return
        payload = {
            "type": "action",
            "sender_id": str(sender_id),
            "chat_id": str(chat_id),
            "action_id": str(action_id),
        }
        if msg.get("message_id") is not None:
            payload["message_id"] = str(msg["message_id"])
        emit({"event": "inbound", "payload": payload})
        return

    msg = upd.get("message")
    if not msg:
        return
    sender = msg.get("from") or {}
    if sender.get("is_bot"):
        return
    sender_id = sender.get("id")
    chat = msg.get("chat") or {}
    chat_id = chat.get("id")
    raw_text = msg.get("text") if msg.get("text") is not None else msg.get("caption")
    sticker = msg.get("sticker") or {}
    if sender_id is None or chat_id is None or not (raw_text or sticker.get("file_unique_id")):
        return
    raw_text = raw_text or ""

    is_direct = chat.get("type") == "private"
    mentioned = message_mentions_bot(msg, raw_text, state["bot_id"], state["bot_username"])
    text = strip_bot_mention_from_command(raw_text.strip(), state["bot_username"])

    payload = {
        "type": "message",
        "sender_id": str(sender_id),
        "chat_id": str(chat_id),
        "text": text,
        "is_direct": is_direct,
        "mentioned_bot": mentioned,
    }
    if sticker.get("file_unique_id"):
        # Oort turns it into the sticker of an imported pack, or a note with its emoji.
        payload["sticker"] = {"id": sticker["file_unique_id"], "emoji": sticker.get("emoji") or ""}
        if sticker.get("set_name"):
            payload["sticker"]["set"] = sticker["set_name"]
    if msg.get("message_id") is not None:
        payload["message_id"] = str(msg["message_id"])
    if msg.get("message_thread_id") is not None:
        payload["thread_id"] = str(msg["message_thread_id"])
    reply = msg.get("reply_to_message") or {}
    if reply.get("message_id") is not None:
        payload["reply_to_message_id"] = str(reply["message_id"])

    emit({"event": "inbound", "payload": payload})


def poll_updates(poll_timeout, drop_pending):
    offset = None
    if drop_pending:
        try:
            pending = tg_call(
                "getUpdates",
                {"offset": -1, "limit": 1, "timeout": 0, "allowed_updates": ["message", "callback_query"]},
                timeout=INIT_TIMEOUT,
            )
            if pending:
                offset = pending[-1]["update_id"] + 1
        except Exception as e:
            log_err("failed to drop pending updates: %s" % e)

    backoff = 1.0
    while not state["stop"].is_set():
        params = {
            "timeout": poll_timeout,
            "allowed_updates": ["message", "callback_query"],
        }
        if offset is not None:
            params["offset"] = offset
        try:
            updates = tg_call("getUpdates", params, timeout=poll_timeout + 10.0)
            backoff = 1.0
            for upd in updates or []:
                uid = upd.get("update_id")
                if uid is not None:
                    offset = uid + 1
                try:
                    handle_update(upd)
                except Exception as e:
                    log_err("failed to handle update %r: %s" % (uid, e))
        except TelegramApiError as e:
            if state["stop"].is_set():
                return
            wait = float(e.retry_after) if e.retry_after else backoff
            log_err("getUpdates error: %s (retrying in %.1fs)" % (e, wait))
            state["stop"].wait(wait)
            backoff = min(backoff * 2.0, 30.0)
        except Exception as e:
            if state["stop"].is_set():
                return
            log_err("getUpdates unexpected error: %s (retrying in %.1fs)" % (e, backoff))
            state["stop"].wait(backoff)
            backoff = min(backoff * 2.0, 30.0)


def init(req):
    config = req.get("config") or {}
    token = (config.get("bot_token") or "").strip()
    if not token:
        raise ValueError("config.bot_token is required")

    state["token"] = token
    state["api_base"] = (config.get("api_base") or "https://api.telegram.org").strip().rstrip("/")
    state["chat_id"] = (config.get("chat_id") or "").strip() or None
    state["thread_id"] = (config.get("thread_id") or "").strip() or None
    state["parse_mode"] = config.get("parse_mode") or "HTML"
    state["disable_notification"] = bool(config.get("disable_notification", False))

    me = tg_call("getMe", timeout=INIT_TIMEOUT)
    state["bot_id"] = me.get("id")
    state["bot_username"] = me.get("username")

    if req.get("mode") == "bidirectional":
        poll_timeout = max(1, min(int(config.get("poll_timeout_secs", 25)), 50))
        drop_pending = bool(config.get("drop_pending_updates", True))
        threading.Thread(
            target=poll_updates,
            args=(poll_timeout, drop_pending),
            daemon=True,
        ).start()
    return {}


# How each sticker format is sent, and where the result keeps its file_id.
STICKER_METHODS = {
    "tgs": ("sendSticker", "sticker"),
    "webp": ("sendSticker", "sticker"),
    "webm": ("sendSticker", "sticker"),
    "png": ("sendPhoto", "photo"),
    "gif": ("sendAnimation", "animation"),
}

# (pack, id, version) -> the file_id Telegram gave the upload: later sends skip the upload.
sticker_ids = {}


def file_id_of(sent, field):
    media = (sent or {}).get(field)
    if isinstance(media, list):
        media = media[-1] if media else None
    return (media or {}).get("file_id")


def send_sticker(common, reply, sticker):
    fmt = sticker.get("format")
    if fmt not in STICKER_METHODS:
        raise ValueError("unsupported sticker format %r" % fmt)
    method, field = STICKER_METHODS[fmt]
    fields = dict(common)
    if reply:
        fields["reply_parameters"] = reply
    key = (sticker.get("pack"), sticker.get("id"), sticker.get("version"))
    cached = sticker_ids.get(key)
    if cached:
        try:
            return tg_call(method, dict(fields, **{field: cached}))
        except TelegramApiError:
            sticker_ids.pop(key, None)
    data = base64.b64decode(sticker.get("data") or "")
    if not data:
        raise ValueError("the sticker has no data")
    if method == "sendSticker" and sticker.get("emoji"):
        fields["emoji"] = sticker["emoji"]
    name = "%s.%s" % (sticker.get("id") or "sticker", fmt)
    sent = tg_upload(method, fields, field, name, data, sticker.get("mime") or "application/octet-stream")
    file_id = file_id_of(sent, field)
    if file_id:
        sticker_ids[key] = file_id
    return sent


def send(req):
    msg = req["message"]
    target = msg.get("target") or {}
    chat_id, thread_id = resolve_chat_and_thread(target)
    stickers = msg.get("stickers") or []

    common = {"chat_id": chat_id}
    if state["disable_notification"]:
        common["disable_notification"] = True
    if thread_id:
        tid = parse_int_id(thread_id)
        if tid is not None:
            common["message_thread_id"] = tid
    reply_id = parse_int_id(target.get("reply_to_message_id"))
    reply = (
        {"message_id": reply_id, "allow_sending_without_reply": True}
        if reply_id is not None
        else None
    )

    first = None
    has_text = any(
        (msg.get(k) or "").strip() for k in ("title", "text", "url")
    ) or msg.get("actions")
    if has_text or not stickers:
        text, parse_mode = format_message(msg, state["parse_mode"])
        payload = dict(common, text=text, link_preview_options={"is_disabled": True})
        if parse_mode:
            payload["parse_mode"] = parse_mode
        if reply:
            payload["reply_parameters"] = reply
        keyboard = build_keyboard(msg.get("actions"))
        if keyboard:
            payload["reply_markup"] = keyboard
        first = tg_call("sendMessage", payload, timeout=OUTBOUND_TIMEOUT)

    for sticker in stickers:
        reply_here = reply if first is None else None
        try:
            sent = send_sticker(common, reply_here, sticker)
        except (TelegramApiError, ValueError) as e:
            # The sticker as text, so nothing goes missing.
            log_err("sticker %s/%s not sent: %s" % (sticker.get("pack"), sticker.get("id"), e))
            payload = dict(common, text=sticker.get("fallback") or sticker.get("emoji") or "[sticker]")
            if reply_here:
                payload["reply_parameters"] = reply_here
            sent = tg_call("sendMessage", payload, timeout=OUTBOUND_TIMEOUT)
        if first is None:
            first = sent

    sent = first
    ref = {
        "platform_message_id": str(sent["message_id"]),
        "chat_id": str((sent.get("chat") or {}).get("id", chat_id)),
    }
    sent_thread = sent.get("message_thread_id")
    if sent_thread is not None:
        ref["thread_id"] = str(sent_thread)
    elif thread_id:
        ref["thread_id"] = thread_id
    return {"ref": ref}


def edit(req):
    target = req["target"]
    msg = req["message"]
    chat_id = (target.get("chat_id") or "").strip()
    message_id = parse_int_id(target.get("platform_message_id"))
    if not chat_id or message_id is None:
        raise ValueError("edit target requires chat_id and numeric platform_message_id")

    text, parse_mode = format_message(msg, state["parse_mode"])
    keyboard = build_keyboard(msg.get("actions")) or {"inline_keyboard": []}
    payload = {
        "chat_id": chat_id,
        "message_id": message_id,
        "text": text,
        "link_preview_options": {"is_disabled": True},
        "reply_markup": keyboard,
    }
    if parse_mode:
        payload["parse_mode"] = parse_mode

    try:
        tg_call("editMessageText", payload, timeout=OUTBOUND_TIMEOUT)
    except TelegramApiError as e:
        if "message is not modified" in str(e).lower():
            return {}
        raise
    return {}


def health_check(_req):
    tg_call("getMe", timeout=OUTBOUND_TIMEOUT)
    return {}


METHODS = {
    "init": init,
    "send": send,
    "edit": edit,
    "health_check": health_check,
}


def main():
    for line in sys.stdin:
        try:
            req = json.loads(line)
        except ValueError:
            continue
        rid, method = req.get("id"), req.get("method")
        if method == "shutdown":
            state["stop"].set()
            emit({"id": rid, "ok": True})
            return
        try:
            handler = METHODS.get(method)
            if handler is None:
                raise ValueError("unknown method %r" % method)
            answer = handler(req)
            answer.update({"id": rid, "ok": True})
            emit(answer)
        except Exception as e:
            emit({"id": rid, "ok": False, "error": redact(str(e))})


if __name__ == "__main__":
    main()

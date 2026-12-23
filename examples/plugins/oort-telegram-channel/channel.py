#!/usr/bin/env python3
"""Telegram Bot channel plugin for Oort: duplex NDJSON over stdin/stdout.

Speaks Oort's full channel protocol against the Telegram Bot API using only
the Python 3.8+ standard library.

Capabilities:
- send / edit / delete / health_check / shutdown
- Markdown -> Telegram HTML conversion, severity icons, session links
- Inline keyboard buttons (approvals & MCP elicitation questions)
- Forum topics (message_thread_id) and reply threading
- Stickers (sendSticker / sendPhoto / sendAnimation with file_id caching)
- Attachments & voice both ways via staging_dir
- typing indicators (typing, upload_photo, upload_document, record_voice)
- reactions (with status hints: seen -> 👀, done -> 👍, failed -> 👎)
- set_commands (registers Oort's slash commands with setMyCommands)
- Bidirectional updates via getUpdates long polling or verified webhooks
- Inbound message_edited, message_reaction, and rich sender/chat/reply metadata
"""

import collections
import hmac
import json
import queue
import secrets
import sys
import threading
import urllib.error
import urllib.parse
import urllib.request
import uuid

from tg_format import (
    TELEGRAM_MAX_LEN,
    build_bot_commands,
    build_keyboard,
    build_rich_markdown,
    can_fallback_from_rich,
    clip_plain,
    format_message,
    message_mentions_bot,
    should_use_rich_message,
    strip_bot_mention_from_command,
)
from tg_media import (
    MEDIA_TIMEOUT,
    download_inbound_attachments,
    send_attachment,
    send_sticker,
)
import tg_stream

OUTBOUND_TIMEOUT = 7.0
INIT_TIMEOUT = 10.0
ALLOWED_UPDATES = ["message", "edited_message", "callback_query", "message_reaction"]
MAX_SEEN_UPDATES = 1000
REPLY_TEXT_MAX_LEN = 500

CHAT_ACTION_MAP = {
    "typing": "typing",
    "upload_photo": "upload_photo",
    "upload_file": "upload_document",
    "record_voice": "record_voice",
}

# Telegram's ReactionTypeEmoji allowlist accepts 👀/👍/👎 but rejects ✅/❌.
STATUS_EMOJI = {
    "seen": "👀",
    "done": "👍",
    "failed": "👎",
}

out_lock = threading.Lock()
state = {
    "token": None,
    "api_base": "https://api.telegram.org",
    "chat_id": None,
    "thread_id": None,
    "parse_mode": "HTML",
    "disable_notification": False,
    "transport": "polling",
    "webhook_secret": None,
    "staging_dir": None,
    "bot_id": None,
    "bot_username": None,
    "stop": threading.Event(),
}

# (pack, id, version) -> the file_id Telegram gave the upload: later sends skip the upload.
sticker_ids = {}

webhook_queue = queue.Queue()
seen_updates_lock = threading.Lock()
seen_updates_order = collections.deque()
seen_updates_set = set()


def emit(obj):
    with out_lock:
        sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
        sys.stdout.flush()


def redact(text):
    token = state.get("token")
    if token and token in text:
        text = text.replace(token, "<redacted>")
    secret = state.get("webhook_secret")
    if secret and secret in text:
        text = text.replace(secret, "<redacted>")
    return text


def log_err(msg):
    print(redact(str(msg)), file=sys.stderr, flush=True)


class TelegramApiError(Exception):
    def __init__(self, description, error_code=None, retry_after=None, retryable=None):
        super().__init__(description)
        self.error_code = error_code
        self.retry_after = retry_after
        if retryable is not None:
            self.retryable = retryable
        elif error_code == 429 or (error_code is not None and error_code >= 500):
            self.retryable = True
        elif error_code is not None and 400 <= error_code < 500:
            self.retryable = False
        else:
            self.retryable = True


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


def tg_download(remote_path, timeout=MEDIA_TIMEOUT):
    token = state["token"]
    if not token:
        raise ValueError("bot_token is not configured")
    quoted = urllib.parse.quote(remote_path.lstrip("/"), safe="/")
    url = "%s/file/bot%s/%s" % (state["api_base"].rstrip("/"), token, quoted)
    req = urllib.request.Request(url, method="GET")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.read()
    except urllib.error.HTTPError as e:
        raise TelegramApiError("Telegram file HTTP %d" % e.code, error_code=e.code)
    except urllib.error.URLError as e:
        raise TelegramApiError("Telegram file download failed: %s" % redact(str(e.reason)))
    except OSError as e:
        raise TelegramApiError("Telegram file download failed: %s" % redact(str(e)))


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


def _sender_context(sender, chat, reply):
    extra = {}
    name = " ".join(p for p in (sender.get("first_name"), sender.get("last_name")) if p).strip()
    if name:
        extra["sender_name"] = name
    username = (sender.get("username") or "").strip()
    if username:
        extra["sender_username"] = username
    chat_title = (chat.get("title") or "").strip()
    if chat_title:
        extra["chat_title"] = chat_title
    reply_raw = reply.get("text") if reply.get("text") is not None else reply.get("caption")
    if reply_raw:
        extra["reply_to_text"] = clip_plain(reply_raw.strip(), REPLY_TEXT_MAX_LEN)
    return extra


def _reaction_emojis(items):
    return {
        item["emoji"]
        for item in (items or [])
        if item.get("type") == "emoji" and item.get("emoji")
    }


def _remember_update_id(uid):
    if uid is None:
        return True
    with seen_updates_lock:
        if uid in seen_updates_set:
            return False
        seen_updates_set.add(uid)
        seen_updates_order.append(uid)
        while len(seen_updates_order) > MAX_SEEN_UPDATES:
            old = seen_updates_order.popleft()
            seen_updates_set.discard(old)
    return True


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

    if "message_reaction" in upd:
        mr = upd["message_reaction"]
        user = mr.get("user") or {}
        if not user or user.get("is_bot"):
            return
        sender_id = user.get("id")
        chat = mr.get("chat") or {}
        chat_id = chat.get("id")
        message_id = mr.get("message_id")
        if sender_id is None or chat_id is None or message_id is None:
            return
        old = _reaction_emojis(mr.get("old_reaction"))
        new = _reaction_emojis(mr.get("new_reaction"))
        for emoji in sorted(new - old):
            emit({
                "event": "inbound",
                "payload": {
                    "type": "reaction",
                    "sender_id": str(sender_id),
                    "chat_id": str(chat_id),
                    "message_id": str(message_id),
                    "emoji": emoji,
                    "added": True,
                },
            })
        for emoji in sorted(old - new):
            emit({
                "event": "inbound",
                "payload": {
                    "type": "reaction",
                    "sender_id": str(sender_id),
                    "chat_id": str(chat_id),
                    "message_id": str(message_id),
                    "emoji": emoji,
                    "added": False,
                },
            })
        return

    if "edited_message" in upd:
        msg = upd["edited_message"]
        sender = msg.get("from") or {}
        if sender.get("is_bot"):
            return
        sender_id = sender.get("id")
        chat = msg.get("chat") or {}
        chat_id = chat.get("id")
        message_id = msg.get("message_id")
        if sender_id is None or chat_id is None or message_id is None:
            return
        raw_text = msg.get("text") if msg.get("text") is not None else msg.get("caption")
        text = (raw_text or "").strip()
        attachments = download_inbound_attachments(
            msg, state.get("staging_dir"), tg_call, tg_download, log_err
        )
        if not text and not attachments:
            return
        payload = {
            "type": "message_edited",
            "message_id": str(message_id),
            "chat_id": str(chat_id),
            "sender_id": str(sender_id),
            "text": text,
        }
        if msg.get("message_thread_id") is not None:
            payload["thread_id"] = str(msg["message_thread_id"])
        if attachments:
            payload["attachments"] = attachments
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
    if sender_id is None or chat_id is None:
        return
    raw_text = msg.get("text") if msg.get("text") is not None else msg.get("caption")
    raw_text = raw_text or ""
    sticker = msg.get("sticker") or {}
    attachments = download_inbound_attachments(
        msg, state.get("staging_dir"), tg_call, tg_download, log_err
    )
    if not (raw_text.strip() or sticker.get("file_unique_id") or attachments):
        return

    is_direct = chat.get("type") == "private"
    mentioned = message_mentions_bot(msg, raw_text, state["bot_id"], state["bot_username"])
    text = strip_bot_mention_from_command(raw_text.strip(), state["bot_username"])
    reply = msg.get("reply_to_message") or {}

    payload = {
        "type": "message",
        "sender_id": str(sender_id),
        "chat_id": str(chat_id),
        "text": text,
        "is_direct": is_direct,
        "mentioned_bot": mentioned,
    }
    payload.update(_sender_context(sender, chat, reply))
    if sticker.get("file_unique_id"):
        payload["sticker"] = {"id": sticker["file_unique_id"], "emoji": sticker.get("emoji") or ""}
        if sticker.get("set_name"):
            payload["sticker"]["set"] = sticker["set_name"]
    if attachments:
        payload["attachments"] = attachments
    if msg.get("message_id") is not None:
        payload["message_id"] = str(msg["message_id"])
    if msg.get("message_thread_id") is not None:
        payload["thread_id"] = str(msg["message_thread_id"])
    if reply.get("message_id") is not None:
        payload["reply_to_message_id"] = str(reply["message_id"])

    emit({"event": "inbound", "payload": payload})


def webhook_worker():
    while not state["stop"].is_set():
        try:
            upd = webhook_queue.get(timeout=0.5)
        except queue.Empty:
            continue
        if upd is None:
            return
        try:
            handle_update(upd)
        except Exception as e:
            log_err("failed to handle webhook update %r: %s" % (upd.get("update_id"), e))


def poll_updates(poll_timeout, drop_pending):
    offset = None
    if drop_pending:
        try:
            pending = tg_call(
                "getUpdates",
                {"offset": -1, "limit": 1, "timeout": 0, "allowed_updates": ALLOWED_UPDATES},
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
            "allowed_updates": ALLOWED_UPDATES,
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
    state["transport"] = (config.get("transport") or "polling").strip().lower()
    state["staging_dir"] = (req.get("staging_dir") or "").strip() or None
    state["webhook_secret"] = (config.get("webhook_secret") or "").strip() or None

    me = tg_call("getMe", timeout=INIT_TIMEOUT)
    state["bot_id"] = me.get("id")
    state["bot_username"] = me.get("username")

    if req.get("mode") == "bidirectional":
        drop_pending = bool(config.get("drop_pending_updates", True))
        if state["transport"] == "webhook":
            webhook_url = (req.get("webhook_url") or "").strip()
            if not webhook_url:
                raise ValueError("webhook transport requires webhook_url from Oort")
            if not state["webhook_secret"]:
                state["webhook_secret"] = secrets.token_urlsafe(24)
            tg_call(
                "setWebhook",
                {
                    "url": webhook_url,
                    "secret_token": state["webhook_secret"],
                    "allowed_updates": ALLOWED_UPDATES,
                    "drop_pending_updates": drop_pending,
                },
                timeout=INIT_TIMEOUT,
            )
            threading.Thread(target=webhook_worker, daemon=True).start()
        else:
            poll_timeout = max(1, min(int(config.get("poll_timeout_secs", 25)), 50))
            threading.Thread(
                target=poll_updates,
                args=(poll_timeout, drop_pending),
                daemon=True,
            ).start()

    formats = ["markdown", "plain"] if state["parse_mode"] == "HTML" else ["plain"]
    return {"formats": formats, "max_message_len": TELEGRAM_MAX_LEN}


def send(req):
    msg = req["message"]
    target = msg.get("target") or {}
    chat_id, thread_id = resolve_chat_and_thread(target)
    stickers = msg.get("stickers") or []
    attachments = msg.get("attachments") or []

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
    if has_text or (not stickers and not attachments):
        keyboard = build_keyboard(msg.get("actions"), log_err=log_err)
        if should_use_rich_message(msg, state["parse_mode"]):
            rich_payload = dict(common, rich_message={"markdown": build_rich_markdown(msg)})
            if reply:
                rich_payload["reply_parameters"] = reply
            if keyboard:
                rich_payload["reply_markup"] = keyboard
            try:
                first = tg_call("sendRichMessage", rich_payload, timeout=OUTBOUND_TIMEOUT)
            except TelegramApiError as e:
                if not can_fallback_from_rich(e):
                    raise
                log_err("sendRichMessage unavailable (%s); falling back to sendMessage" % e)
        if first is None:
            text, parse_mode = format_message(msg, state["parse_mode"])
            payload = dict(common, text=text, link_preview_options={"is_disabled": True})
            if parse_mode:
                payload["parse_mode"] = parse_mode
            if reply:
                payload["reply_parameters"] = reply
            if keyboard:
                payload["reply_markup"] = keyboard
            first = tg_call("sendMessage", payload, timeout=OUTBOUND_TIMEOUT)

    for att in attachments:
        reply_here = reply if first is None else None
        sent = send_attachment(
            common, reply_here, att, state.get("staging_dir"), tg_upload, timeout=MEDIA_TIMEOUT
        )
        if first is None:
            first = sent

    for sticker in stickers:
        reply_here = reply if first is None else None
        try:
            sent = send_sticker(
                common, reply_here, sticker, sticker_ids, tg_call, tg_upload, TelegramApiError
            )
        except (TelegramApiError, ValueError) as e:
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
    keyboard = build_keyboard(msg.get("actions"), log_err=log_err) or {"inline_keyboard": []}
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


def delete(req):
    target = req["target"]
    chat_id = (target.get("chat_id") or "").strip()
    message_id = parse_int_id(target.get("platform_message_id"))
    if not chat_id or message_id is None:
        raise ValueError("delete target requires chat_id and numeric platform_message_id")
    try:
        tg_call("deleteMessage", {"chat_id": chat_id, "message_id": message_id}, timeout=OUTBOUND_TIMEOUT)
    except TelegramApiError as e:
        low = str(e).lower()
        if "message to delete not found" in low or "message can't be deleted" in low:
            return {}
        raise
    return {}


def typing(req):
    target = req.get("target") or {}
    chat_id, thread_id = resolve_chat_and_thread(target)
    action = CHAT_ACTION_MAP.get(req.get("action") or "typing", "typing")
    payload = {"chat_id": chat_id, "action": action}
    if thread_id:
        tid = parse_int_id(thread_id)
        if tid is not None:
            payload["message_thread_id"] = tid
    tg_call("sendChatAction", payload, timeout=OUTBOUND_TIMEOUT)
    return {}


def react(req):
    target = req["target"]
    chat_id = (target.get("chat_id") or "").strip()
    message_id = parse_int_id(target.get("platform_message_id"))
    if not chat_id or message_id is None:
        raise ValueError("react target requires chat_id and numeric platform_message_id")
    remove = bool(req.get("remove", False))
    status = req.get("status")
    emoji = STATUS_EMOJI.get(status, req.get("emoji") or "") if status else (req.get("emoji") or "")
    if remove:
        reaction = []
    elif emoji:
        reaction = [{"type": "emoji", "emoji": emoji}]
    else:
        raise ValueError("emoji is required when remove is false")
    tg_call(
        "setMessageReaction",
        {"chat_id": chat_id, "message_id": message_id, "reaction": reaction},
        timeout=OUTBOUND_TIMEOUT,
    )
    return {}


def set_commands(req):
    commands = build_bot_commands(req.get("commands") or [])
    if commands:
        tg_call("setMyCommands", {"commands": commands}, timeout=OUTBOUND_TIMEOUT)
    return {}


def webhook(req):
    if state.get("transport") != "webhook":
        return {"status": 404, "body": "webhook transport is not enabled"}
    http_req = req.get("request") or {}
    if (http_req.get("method") or "").upper() != "POST":
        return {"status": 405, "body": "method not allowed"}
    expected = state.get("webhook_secret") or ""
    headers = {str(k).lower(): str(v) for k, v in (http_req.get("headers") or {}).items()}
    got = headers.get("x-telegram-bot-api-secret-token") or ""
    if not expected or not hmac.compare_digest(got, expected):
        return {"status": 403, "body": "forbidden"}
    raw = http_req.get("body")
    if raw is None and http_req.get("body_b64") is not None:
        import base64

        raw = base64.b64decode(http_req["body_b64"]).decode("utf-8", errors="replace")
    try:
        upd = json.loads(raw or "{}")
    except ValueError:
        return {"status": 400, "body": "invalid json"}
    if not isinstance(upd, dict):
        return {"status": 400, "body": "expected json object"}
    if _remember_update_id(upd.get("update_id")):
        webhook_queue.put(upd)
    return {"status": 200, "body": "ok"}


def stream_start(req):
    return tg_stream.stream_start(
        req, state, resolve_chat_and_thread, parse_int_id, tg_call, TelegramApiError, log_err
    )


def stream_delta(req):
    return tg_stream.stream_delta(req, state, parse_int_id, tg_call, TelegramApiError)


def stream_end(req):
    return tg_stream.stream_end(req, state, parse_int_id, tg_call, TelegramApiError, log_err=log_err)


def health_check(_req):
    tg_call("getMe", timeout=OUTBOUND_TIMEOUT)
    return {}


METHODS = {
    "init": init,
    "send": send,
    "edit": edit,
    "delete": delete,
    "typing": typing,
    "react": react,
    "stream_start": stream_start,
    "stream_delta": stream_delta,
    "stream_end": stream_end,
    "set_commands": set_commands,
    "webhook": webhook,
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
            webhook_queue.put(None)
            emit({"id": rid, "ok": True})
            return
        try:
            handler = METHODS.get(method)
            if handler is None:
                raise ValueError("unknown method %r" % method)
            answer = handler(req)
            answer.update({"id": rid, "ok": True})
            emit(answer)
        except TelegramApiError as e:
            err = {"id": rid, "ok": False, "error": redact(str(e)), "retryable": e.retryable}
            if e.retry_after is not None:
                err["retry_after_ms"] = int(float(e.retry_after) * 1000)
            emit(err)
        except ValueError as e:
            emit({"id": rid, "ok": False, "error": redact(str(e)), "retryable": False})
        except Exception as e:
            emit({"id": rid, "ok": False, "error": redact(str(e))})


if __name__ == "__main__":
    main()

"""Native Telegram streaming with Rich Messages (Bot API 10.1+) and automatic fallback.

Preference order:
- Private chats: `sendRichMessageDraft` -> `sendMessageDraft` -> `sendMessage` + `editMessageText`
  and finalized with `sendRichMessage` -> `sendMessage` on `stream_end`.
- Groups/supergroups: `sendRichMessage` + `editMessageText(rich_message)` ->
  classic `sendMessage` + `editMessageText(HTML)`.
"""

import random
import threading

from tg_format import (
    TELEGRAM_MAX_LEN,
    build_rich_markdown,
    can_fallback_from_rich,
    clip_plain,
    format_message,
    should_use_rich_message,
)

TELEGRAM_RICH_MAX_LEN = 32768

_draft_lock = threading.Lock()
_draft_seq = random.randint(1, 1_000_000_000)
_draft_meta = {}
_edit_streams = {}


def next_draft_id():
    global _draft_seq
    with _draft_lock:
        did = _draft_seq
        _draft_seq += 1
        return did


def is_private_chat(chat_id):
    """Telegram private user chat IDs are positive integers; groups/channels are negative."""
    try:
        return int(str(chat_id).strip()) > 0
    except (TypeError, ValueError):
        return False


def split_chunks(text, limit=TELEGRAM_MAX_LEN):
    """Splits text into chunks <= limit, preferring paragraph, line, then word breaks."""
    text = text or ""
    if len(text) <= limit:
        return [text or "…"]
    chunks = []
    remaining = text
    while len(remaining) > limit:
        window = remaining[:limit]
        cut = -1
        for sep in ("\n\n", "\n", " "):
            pos = window.rfind(sep)
            if pos >= limit // 3:
                cut = pos + len(sep)
                break
        if cut <= 0:
            cut = limit
        part = remaining[:cut].rstrip()
        if part:
            chunks.append(part)
        remaining = remaining[cut:].lstrip("\n")
    if remaining:
        chunks.append(remaining)
    return chunks or ["…"]


def _format_draft_text(msg, parse_mode):
    raw = (msg.get("text") or "").strip()
    if not raw:
        return "", None
    if len(raw) > TELEGRAM_MAX_LEN:
        raw = "…" + raw[-(TELEGRAM_MAX_LEN - 1) :]
    return format_message(dict(msg, text=raw), parse_mode)


def _format_rich_draft_md(msg):
    raw = build_rich_markdown(msg)
    if len(raw) > TELEGRAM_RICH_MAX_LEN:
        raw = "…" + raw[-(TELEGRAM_RICH_MAX_LEN - 1) :]
    return raw


def _send_rich_draft(draft_common, draft_id, msg, tg_call):
    payload = dict(
        draft_common,
        draft_id=draft_id,
        rich_message={"markdown": _format_rich_draft_md(msg)},
    )
    tg_call("sendRichMessageDraft", payload)


def _send_text_draft(draft_common, draft_id, msg, parse_mode, tg_call, api_error):
    text, mode = _format_draft_text(msg, parse_mode)
    payload = dict(draft_common, draft_id=draft_id, text=text)
    if mode:
        payload["parse_mode"] = mode
    try:
        tg_call("sendMessageDraft", payload)
    except api_error as e:
        if mode and "parse entities" in str(e).lower():
            plain_payload = dict(
                draft_common,
                draft_id=draft_id,
                text=clip_plain(msg.get("text") or "", TELEGRAM_MAX_LEN),
            )
            tg_call("sendMessageDraft", plain_payload)
        else:
            raise


def _can_fallback_from_draft(err):
    code = getattr(err, "error_code", None)
    if code in (401, 403, 429):
        return False
    low = str(err).lower()
    return code in (404, 405, 501) or any(
        hint in low
        for hint in (
            "method not found",
            "sendmessagedraft",
            "sendrichmessagedraft",
            "not supported",
            "not allowed",
            "private chat",
            "chat_id",
            "draft",
            "bad request",
        )
    )


def _build_draft_common(chat_id, thread_id, parse_int_id):
    common = {"chat_id": chat_id}
    if thread_id:
        tid = parse_int_id(thread_id)
        if tid is not None:
            common["message_thread_id"] = tid
    return common


def _build_common(chat_id, thread_id, disable_notification, parse_int_id):
    common = _build_draft_common(chat_id, thread_id, parse_int_id)
    if disable_notification:
        common["disable_notification"] = True
    return common


def _build_reply(reply_to_id, parse_int_id):
    rid = parse_int_id(reply_to_id)
    if rid is None:
        return None
    return {"message_id": rid, "allow_sending_without_reply": True}


def _send_rich_chunks(chat_id, thread_id, reply_to_id, msg, disable_notification, tg_call, parse_int_id, api_error, existing=None):
    common = _build_common(chat_id, thread_id, disable_notification, parse_int_id)
    reply = _build_reply(reply_to_id, parse_int_id)
    chunks = split_chunks(msg.get("text") or "", TELEGRAM_RICH_MAX_LEN)
    parts = list(existing or [])

    for idx, chunk_text in enumerate(chunks):
        chunk_msg = dict(msg, text=chunk_text)
        if idx > 0:
            chunk_msg["title"] = ""
            chunk_msg["url"] = None
        md = build_rich_markdown(chunk_msg)

        if idx < len(parts):
            mid, prev = parts[idx]
            if prev == md:
                continue
            payload = {"chat_id": chat_id, "message_id": mid, "rich_message": {"markdown": md}}
            try:
                tg_call("editMessageText", payload)
            except api_error as e:
                if "message is not modified" not in str(e).lower():
                    raise
            parts[idx] = (mid, md)
        else:
            payload = dict(common, rich_message={"markdown": md})
            if idx == 0 and reply:
                payload["reply_parameters"] = reply
            sent = tg_call("sendRichMessage", payload)
            parts.append((sent["message_id"], md))

    return parts


def _send_edit_chunks(chat_id, thread_id, reply_to_id, msg, parse_mode, disable_notification, tg_call, parse_int_id, api_error, existing=None):
    common = _build_common(chat_id, thread_id, disable_notification, parse_int_id)
    reply = _build_reply(reply_to_id, parse_int_id)
    chunks = split_chunks(msg.get("text") or "", TELEGRAM_MAX_LEN)
    parts = list(existing or [])

    for idx, chunk_text in enumerate(chunks):
        chunk_msg = dict(msg, text=chunk_text)
        if idx > 0:
            chunk_msg["title"] = ""
            chunk_msg["url"] = None
        rendered, mode = format_message(chunk_msg, parse_mode)

        if idx < len(parts):
            mid, prev = parts[idx]
            if prev == rendered:
                continue
            payload = {
                "chat_id": chat_id,
                "message_id": mid,
                "text": rendered,
                "link_preview_options": {"is_disabled": True},
            }
            if mode:
                payload["parse_mode"] = mode
            try:
                tg_call("editMessageText", payload)
            except api_error as e:
                low = str(e).lower()
                if "message is not modified" in low:
                    pass
                elif mode and "parse entities" in low:
                    plain_payload = {
                        "chat_id": chat_id,
                        "message_id": mid,
                        "text": clip_plain(chunk_text, TELEGRAM_MAX_LEN),
                        "link_preview_options": {"is_disabled": True},
                    }
                    tg_call("editMessageText", plain_payload)
                else:
                    raise
            parts[idx] = (mid, rendered)
        else:
            payload = dict(common, text=rendered, link_preview_options={"is_disabled": True})
            if mode:
                payload["parse_mode"] = mode
            if idx == 0 and reply:
                payload["reply_parameters"] = reply
            try:
                sent = tg_call("sendMessage", payload)
            except api_error as e:
                if mode and "parse entities" in str(e).lower():
                    plain_payload = dict(
                        common,
                        text=clip_plain(chunk_text, TELEGRAM_MAX_LEN),
                        link_preview_options={"is_disabled": True},
                    )
                    if idx == 0 and reply:
                        plain_payload["reply_parameters"] = reply
                    sent = tg_call("sendMessage", plain_payload)
                else:
                    raise
            parts.append((sent["message_id"], rendered))

    return parts


def _ref(platform_message_id, chat_id, thread_id):
    ref = {"platform_message_id": str(platform_message_id), "chat_id": str(chat_id)}
    if thread_id:
        ref["thread_id"] = str(thread_id)
    return ref


def stream_start(req, state, resolve_chat_and_thread, parse_int_id, tg_call, api_error, log_err):
    msg = req["message"]
    target = msg.get("target") or {}
    chat_id, thread_id = resolve_chat_and_thread(target)
    reply_to_id = target.get("reply_to_message_id")
    parse_mode = state["parse_mode"]
    disable_notif = state["disable_notification"]
    want_rich = should_use_rich_message(msg, parse_mode)

    try_rich = want_rich
    if is_private_chat(chat_id):
        draft_id = next_draft_id()
        draft_thread = (target.get("thread_id") or "").strip() or None
        draft_common = _build_draft_common(chat_id, draft_thread, parse_int_id)

        if try_rich:
            try:
                _send_rich_draft(draft_common, draft_id, msg, tg_call)
                with _draft_lock:
                    _draft_meta[draft_id] = {
                        "chat_id": chat_id,
                        "thread_id": draft_thread,
                        "reply_to_message_id": reply_to_id,
                        "mode": "rich",
                        "failed": False,
                    }
                return {"ref": _ref("draft:%d" % draft_id, chat_id, draft_thread or thread_id)}
            except api_error as e:
                if not can_fallback_from_rich(e):
                    raise
                try_rich = False
                log_err("sendRichMessageDraft unavailable (%s); trying sendMessageDraft" % e)

        try:
            _send_text_draft(draft_common, draft_id, msg, parse_mode, tg_call, api_error)
            with _draft_lock:
                _draft_meta[draft_id] = {
                    "chat_id": chat_id,
                    "thread_id": draft_thread,
                    "reply_to_message_id": reply_to_id,
                    "mode": "text",
                    "failed": False,
                }
            return {"ref": _ref("draft:%d" % draft_id, chat_id, draft_thread or thread_id)}
        except api_error as e:
            if not _can_fallback_from_draft(e):
                raise
            log_err("sendMessageDraft unavailable (%s); falling back to edit streaming" % e)

    if try_rich:
        try:
            parts = _send_rich_chunks(
                chat_id, thread_id, reply_to_id, msg, disable_notif, tg_call, parse_int_id, api_error
            )
            first_id = str(parts[0][0])
            with _draft_lock:
                _edit_streams[(str(chat_id), first_id)] = ("rich", parts)
            return {"ref": _ref(first_id, chat_id, thread_id)}
        except api_error as e:
            if not can_fallback_from_rich(e):
                raise
            log_err("sendRichMessage unavailable (%s); falling back to sendMessage" % e)

    parts = _send_edit_chunks(
        chat_id, thread_id, reply_to_id, msg, parse_mode, disable_notif, tg_call, parse_int_id, api_error
    )
    first_id = str(parts[0][0])
    with _draft_lock:
        _edit_streams[(str(chat_id), first_id)] = ("text", parts)
    return {"ref": _ref(first_id, chat_id, thread_id)}


def stream_delta(req, state, parse_int_id, tg_call, api_error):
    target = req["target"]
    msg = req["message"]
    chat_id = (target.get("chat_id") or "").strip()
    thread_id = (target.get("thread_id") or "").strip() or None
    pid = str(target.get("platform_message_id") or "")
    parse_mode = state["parse_mode"]
    disable_notif = state["disable_notification"]

    if pid.startswith("draft:"):
        draft_id = parse_int_id(pid[len("draft:") :])
        if draft_id is None:
            raise ValueError("invalid draft id %r" % pid)
        with _draft_lock:
            meta = _draft_meta.get(draft_id) or {}
        if meta.get("failed"):
            return {}
        draft_common = _build_draft_common(chat_id, thread_id or meta.get("thread_id"), parse_int_id)
        try:
            if meta.get("mode") == "rich":
                _send_rich_draft(draft_common, draft_id, msg, tg_call)
            else:
                _send_text_draft(draft_common, draft_id, msg, parse_mode, tg_call, api_error)
        except api_error as e:
            if getattr(e, "error_code", None) == 429:
                raise
            with _draft_lock:
                if draft_id in _draft_meta:
                    _draft_meta[draft_id]["failed"] = True
        return {}

    message_id = parse_int_id(pid)
    if not chat_id or message_id is None:
        raise ValueError("stream_delta target requires chat_id and numeric platform_message_id")
    key = (chat_id, str(message_id))
    with _draft_lock:
        entry = _edit_streams.get(key)
    mode_kind, existing = entry if entry else ("text", [(message_id, None)])
    if mode_kind == "rich":
        try:
            parts = _send_rich_chunks(
                chat_id, thread_id, None, msg, disable_notif, tg_call, parse_int_id, api_error, existing=existing
            )
            with _draft_lock:
                _edit_streams[key] = ("rich", parts)
            return {}
        except api_error as e:
            if not can_fallback_from_rich(e):
                raise
            existing = [(mid, None) for mid, _ in existing]
    parts = _send_edit_chunks(
        chat_id, thread_id, None, msg, parse_mode, disable_notif, tg_call, parse_int_id, api_error, existing=existing
    )
    with _draft_lock:
        _edit_streams[key] = ("text", parts)
    return {}


def stream_end(req, state, parse_int_id, tg_call, api_error, log_err=None):
    target = req["target"]
    msg = req["message"]
    chat_id = (target.get("chat_id") or "").strip()
    thread_id = (target.get("thread_id") or "").strip() or None
    pid = str(target.get("platform_message_id") or "")
    parse_mode = state["parse_mode"]
    disable_notif = state["disable_notification"]
    want_rich = should_use_rich_message(msg, parse_mode)

    if pid.startswith("draft:"):
        draft_id = parse_int_id(pid[len("draft:") :])
        with _draft_lock:
            meta = _draft_meta.pop(draft_id, None) or {}
        reply_to_id = (msg.get("target") or {}).get("reply_to_message_id") or meta.get("reply_to_message_id")
        final_thread = thread_id or meta.get("thread_id")
        if want_rich:
            try:
                _send_rich_chunks(
                    chat_id, final_thread, reply_to_id, msg, disable_notif, tg_call, parse_int_id, api_error
                )
                return {}
            except api_error as e:
                if not can_fallback_from_rich(e):
                    raise
                if log_err:
                    log_err("sendRichMessage unavailable (%s); falling back to sendMessage" % e)
        _send_edit_chunks(
            chat_id, final_thread, reply_to_id, msg, parse_mode, disable_notif, tg_call, parse_int_id, api_error
        )
        return {}

    message_id = parse_int_id(pid)
    if not chat_id or message_id is None:
        raise ValueError("stream_end target requires chat_id and numeric platform_message_id")
    key = (chat_id, str(message_id))
    with _draft_lock:
        entry = _edit_streams.pop(key, None)
    mode_kind, existing = entry if entry else ("text", [(message_id, None)])
    if mode_kind == "rich":
        try:
            _send_rich_chunks(
                chat_id, thread_id, None, msg, disable_notif, tg_call, parse_int_id, api_error, existing=existing
            )
            return {}
        except api_error as e:
            if not can_fallback_from_rich(e):
                raise
            existing = [(mid, None) for mid, _ in existing]
    _send_edit_chunks(
        chat_id, thread_id, None, msg, parse_mode, disable_notif, tg_call, parse_int_id, api_error, existing=existing
    )
    return {}

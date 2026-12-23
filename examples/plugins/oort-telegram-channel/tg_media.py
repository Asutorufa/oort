"""Stickers, outbound attachments/voice, and inbound media download helpers."""

import base64
import mimetypes
import os
import re
import uuid

from tg_format import TELEGRAM_CAPTION_MAX_LEN, clip_plain

MEDIA_TIMEOUT = 55.0

# How each sticker format is sent, and where the result keeps its file_id.
STICKER_METHODS = {
    "tgs": ("sendSticker", "sticker"),
    "webp": ("sendSticker", "sticker"),
    "webm": ("sendSticker", "sticker"),
    "png": ("sendPhoto", "photo"),
    "gif": ("sendAnimation", "animation"),
}

PHOTO_MIMES = {"image/jpeg", "image/png", "image/webp"}
VOICE_MIMES = {"audio/ogg", "audio/opus", "application/ogg"}
_SAFE_NAME_RE = re.compile(r"[^A-Za-z0-9._-]+")


def file_id_of(sent, field):
    media = (sent or {}).get(field)
    if isinstance(media, list):
        media = media[-1] if media else None
    return (media or {}).get("file_id")


def safe_filename(name, default="file"):
    base = os.path.basename(str(name or "").strip())
    base = _SAFE_NAME_RE.sub("_", base).strip("._")
    if not base:
        return default
    return base[:120]


def send_sticker(common, reply, sticker, sticker_ids, tg_call, tg_upload, api_error):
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
        except api_error:
            sticker_ids.pop(key, None)
    data = base64.b64decode(sticker.get("data") or "")
    if not data:
        raise ValueError("the sticker has no data")
    if method == "sendSticker" and sticker.get("emoji"):
        fields["emoji"] = sticker["emoji"]
    name = "%s.%s" % (safe_filename(sticker.get("id"), "sticker"), fmt)
    sent = tg_upload(method, fields, field, name, data, sticker.get("mime") or "application/octet-stream")
    file_id = file_id_of(sent, field)
    if file_id:
        sticker_ids[key] = file_id
    return sent


def choose_attachment_method(att):
    kind = (att.get("kind") or "file").lower()
    mime = (att.get("mime") or "").split(";", 1)[0].strip().lower()
    name = (att.get("filename") or "").lower()
    if kind == "image":
        if mime == "image/gif" or name.endswith(".gif"):
            return "sendAnimation", "animation", "image.gif"
        if mime in PHOTO_MIMES or name.endswith((".jpg", ".jpeg", ".png", ".webp")):
            return "sendPhoto", "photo", "image.jpg"
        return "sendDocument", "document", "image"
    if kind == "voice":
        # Telegram sendVoice requires OGG/OPUS; send MP3/M4A via sendAudio so playback works everywhere.
        if mime in VOICE_MIMES or name.endswith((".ogg", ".opus", ".oga")):
            return "sendVoice", "voice", "voice.ogg"
        return "sendAudio", "audio", "voice.mp3"
    if kind == "audio":
        return "sendAudio", "audio", "audio.mp3"
    if kind == "video":
        return "sendVideo", "video", "video.mp4"
    return "sendDocument", "document", "file"


def read_attachment_bytes(att, staging_dir=None):
    path = att.get("path")
    inline = att.get("data")
    if path and inline:
        raise ValueError("attachment must have only one of path or data")
    if path:
        real = os.path.realpath(path)
        if staging_dir:
            root = os.path.realpath(staging_dir)
            if not (real == root or real.startswith(root + os.sep)):
                raise ValueError("attachment path is outside staging_dir")
        if not os.path.isfile(real):
            raise ValueError("attachment file does not exist")
        with open(real, "rb") as f:
            return f.read(), os.path.basename(real)
    if inline is not None:
        return base64.b64decode(inline), None
    raise ValueError("attachment has neither path nor data")


def send_attachment(common, reply, att, staging_dir, tg_upload, timeout=MEDIA_TIMEOUT):
    method, field, default_name = choose_attachment_method(att)
    data, path_name = read_attachment_bytes(att, staging_dir)
    if not data:
        raise ValueError("attachment is empty")
    mime = (att.get("mime") or "").strip() or mimetypes.guess_type(
        att.get("filename") or path_name or default_name
    )[0] or "application/octet-stream"
    name = safe_filename(att.get("filename") or path_name or default_name, default_name)

    fields = dict(common)
    if reply:
        fields["reply_parameters"] = reply
    caption = (att.get("caption") or "").strip()
    if caption:
        fields["caption"] = clip_plain(caption, TELEGRAM_CAPTION_MAX_LEN)
    duration = att.get("duration_secs")
    if duration is not None and method in ("sendVoice", "sendAudio", "sendVideo"):
        try:
            dur_int = int(round(float(duration)))
            if dur_int > 0:
                fields["duration"] = dur_int
        except (TypeError, ValueError):
            pass

    return tg_upload(method, fields, field, name, data, mime, timeout=timeout)


def _describe_inbound_media(msg):
    """Returns a list of (file_id, descriptor_dict) for supported Telegram media fields."""
    items = []
    photos = msg.get("photo")
    if isinstance(photos, list) and photos:
        best = max(photos, key=lambda p: (p.get("file_size") or 0, (p.get("width") or 0) * (p.get("height") or 0)))
        if best.get("file_id"):
            items.append((
                best["file_id"],
                {
                    "kind": "image",
                    "mime": "image/jpeg",
                    "filename": "photo.jpg",
                    "size": best.get("file_size"),
                },
            ))

    voice = msg.get("voice") or {}
    if voice.get("file_id"):
        desc = {
            "kind": "voice",
            "mime": voice.get("mime_type") or "audio/ogg",
            "filename": "voice.ogg",
            "size": voice.get("file_size"),
        }
        if voice.get("duration") is not None:
            desc["duration_secs"] = float(voice["duration"])
        items.append((voice["file_id"], desc))

    audio = msg.get("audio") or {}
    if audio.get("file_id"):
        desc = {
            "kind": "audio",
            "mime": audio.get("mime_type") or "audio/mpeg",
            "filename": safe_filename(audio.get("file_name"), "audio.mp3"),
            "size": audio.get("file_size"),
        }
        if audio.get("duration") is not None:
            desc["duration_secs"] = float(audio["duration"])
        items.append((audio["file_id"], desc))

    video = msg.get("video") or {}
    if video.get("file_id"):
        desc = {
            "kind": "video",
            "mime": video.get("mime_type") or "video/mp4",
            "filename": safe_filename(video.get("file_name"), "video.mp4"),
            "size": video.get("file_size"),
        }
        if video.get("duration") is not None:
            desc["duration_secs"] = float(video["duration"])
        items.append((video["file_id"], desc))

    video_note = msg.get("video_note") or {}
    if video_note.get("file_id"):
        desc = {
            "kind": "video",
            "mime": "video/mp4",
            "filename": "video_note.mp4",
            "size": video_note.get("file_size"),
        }
        if video_note.get("duration") is not None:
            desc["duration_secs"] = float(video_note["duration"])
        items.append((video_note["file_id"], desc))

    animation = msg.get("animation") or {}
    if animation.get("file_id"):
        desc = {
            "kind": "video",
            "mime": animation.get("mime_type") or "video/mp4",
            "filename": safe_filename(animation.get("file_name"), "animation.mp4"),
            "size": animation.get("file_size"),
        }
        if animation.get("duration") is not None:
            desc["duration_secs"] = float(animation["duration"])
        items.append((animation["file_id"], desc))

    doc = msg.get("document") or {}
    # Avoid duplicating animated GIFs when Telegram includes both `animation` and `document`.
    if doc.get("file_id") and doc.get("file_id") != animation.get("file_id"):
        mime = (doc.get("mime_type") or "application/octet-stream").strip()
        kind = "image" if mime.split(";", 1)[0].strip().lower() in PHOTO_MIMES | {"image/gif"} else "file"
        items.append((
            doc["file_id"],
            {
                "kind": kind,
                "mime": mime,
                "filename": safe_filename(doc.get("file_name"), "document"),
                "size": doc.get("file_size"),
            },
        ))
    return items


def download_inbound_attachments(msg, staging_dir, tg_call, tg_download, log_err):
    """Downloads Telegram media into staging_dir and returns Oort ChannelAttachment dicts."""
    if not staging_dir:
        return []
    descriptors = _describe_inbound_media(msg)
    if not descriptors:
        return []
    os.makedirs(staging_dir, exist_ok=True)
    out = []
    for file_id, desc in descriptors:
        try:
            info = tg_call("getFile", {"file_id": file_id}, timeout=MEDIA_TIMEOUT)
            remote_path = (info or {}).get("file_path")
            if not remote_path:
                raise ValueError("getFile returned no file_path")
            data = tg_download(remote_path, timeout=MEDIA_TIMEOUT)
            ext_hint = os.path.splitext(remote_path)[1]
            fname = desc["filename"]
            if ext_hint and not os.path.splitext(fname)[1]:
                fname = safe_filename(fname + ext_hint, "file" + ext_hint)
            local_name = "%s_%s" % (uuid.uuid4().hex[:12], fname)
            dest = os.path.join(staging_dir, local_name)
            with open(dest, "wb") as f:
                f.write(data)
            att = {
                "kind": desc["kind"],
                "mime": desc["mime"],
                "filename": fname,
                "size": len(data),
                "path": local_name,
            }
            if "duration_secs" in desc:
                att["duration_secs"] = desc["duration_secs"]
            out.append(att)
        except Exception as e:
            log_err("failed to download inbound media %s: %s" % (desc.get("filename"), e))
    return out

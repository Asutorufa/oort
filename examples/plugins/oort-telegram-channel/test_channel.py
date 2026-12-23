#!/usr/bin/env python3
"""Tests for oort-telegram-channel against a local mock Telegram Bot API server."""

import base64
import email.parser
import http.server
import json
import os
import queue
import subprocess
import sys
import tempfile
import threading
import unittest

PLUGIN_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, PLUGIN_DIR)
import channel  # noqa: E402
import tg_format  # noqa: E402
import tg_media  # noqa: E402


class MockTelegramServer:
    def __init__(self, expected_token="123456:TEST_SECRET_TOKEN"):
        self.expected_token = expected_token
        self.calls = []
        self.updates = queue.Queue()
        self.not_modified = False
        self.delete_missing = False
        self.draft_unsupported = False
        self.rich_unsupported = False
        self.next_error = None
        self.files = {"voice/file_1.ogg": b"OGG_BYTES", "photos/pic.jpg": b"JPG_BYTES", "docs/notes.txt": b"NOTE"}
        self.msg_seq = 100
        self.lock = threading.Lock()
        server_ref = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, _fmt, *_args):
                pass

            def do_GET(self):
                prefix = "/file/bot" + server_ref.expected_token + "/"
                if not self.path.startswith(prefix):
                    self._reply(401, {"ok": False, "error_code": 401, "description": "Unauthorized"})
                    return
                remote = self.path[len(prefix) :]
                data = server_ref.files.get(remote)
                if data is None:
                    self._reply(404, {"ok": False, "error_code": 404, "description": "Not Found"})
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_POST(self):
                prefix = "/bot" + server_ref.expected_token + "/"
                if not self.path.startswith(prefix):
                    self._reply(401, {"ok": False, "error_code": 401, "description": "Unauthorized"})
                    return
                method = self.path[len(prefix) :]
                length = int(self.headers.get("Content-Length", "0"))
                raw_bytes = self.rfile.read(length) if length else b""
                ctype = self.headers.get("Content-Type", "")
                if ctype.startswith("multipart/form-data"):
                    body = parse_multipart(ctype, raw_bytes)
                else:
                    raw = raw_bytes.decode("utf-8") or "{}"
                    body = json.loads(raw)
                with server_ref.lock:
                    server_ref.calls.append((method, body))
                    forced = server_ref.next_error
                    server_ref.next_error = None

                if forced is not None:
                    code, payload = forced
                    self._reply(code, payload)
                    return

                if method == "getMe":
                    self._reply(200, {"ok": True, "result": {"id": 999, "is_bot": True, "username": "oort_test_bot"}})
                elif method in ("sendMessage", "sendRichMessage", "sendPhoto", "sendDocument", "sendAudio", "sendVoice", "sendVideo", "sendAnimation"):
                    if method == "sendRichMessage" and server_ref.rich_unsupported:
                        self._reply(404, {"ok": False, "error_code": 404, "description": "Not Found: method not found"})
                        return
                    with server_ref.lock:
                        server_ref.msg_seq += 1
                        mid = server_ref.msg_seq
                    res = {"message_id": mid, "chat": {"id": int(body["chat_id"])}}
                    if "message_thread_id" in body:
                        res["message_thread_id"] = int(body["message_thread_id"])
                    self._reply(200, {"ok": True, "result": res})
                elif method == "sendSticker":
                    with server_ref.lock:
                        server_ref.msg_seq += 1
                        mid = server_ref.msg_seq
                    sticker = body.get("sticker")
                    file_id = "FILE-%d" % mid if isinstance(sticker, bytes) else sticker
                    res = {"message_id": mid, "chat": {"id": int(body["chat_id"])}, "sticker": {"file_id": file_id}}
                    self._reply(200, {"ok": True, "result": res})
                elif method == "editMessageText":
                    if server_ref.not_modified:
                        self._reply(
                            400,
                            {
                                "ok": False,
                                "error_code": 400,
                                "description": "Bad Request: message is not modified",
                            },
                        )
                    else:
                        self._reply(200, {"ok": True, "result": {"message_id": body["message_id"]}})
                elif method == "deleteMessage":
                    if server_ref.delete_missing:
                        self._reply(
                            400,
                            {"ok": False, "error_code": 400, "description": "Bad Request: message to delete not found"},
                        )
                    else:
                        self._reply(200, {"ok": True, "result": True})
                elif method in ("sendMessageDraft", "sendRichMessageDraft"):
                    if method == "sendRichMessageDraft" and server_ref.rich_unsupported:
                        self._reply(404, {"ok": False, "error_code": 404, "description": "Not Found: method not found"})
                    elif method == "sendMessageDraft" and server_ref.draft_unsupported:
                        self._reply(404, {"ok": False, "error_code": 404, "description": "Not Found: method not found"})
                    else:
                        self._reply(200, {"ok": True, "result": True})
                elif method in ("sendChatAction", "setMessageReaction", "setMyCommands", "setWebhook", "answerCallbackQuery"):
                    self._reply(200, {"ok": True, "result": True})
                elif method == "getFile":
                    fid = body.get("file_id")
                    mapping = {
                        "f_voice": "voice/file_1.ogg",
                        "f_photo_lg": "photos/pic.jpg",
                        "f_doc": "docs/notes.txt",
                    }
                    path = mapping.get(fid)
                    if not path:
                        self._reply(400, {"ok": False, "error_code": 400, "description": "Bad Request: invalid file_id"})
                    else:
                        self._reply(200, {"ok": True, "result": {"file_id": fid, "file_path": path}})
                elif method == "getUpdates":
                    if body.get("timeout", 0) == 0:
                        self._reply(200, {"ok": True, "result": []})
                        return
                    try:
                        batch = server_ref.updates.get(timeout=0.5)
                    except queue.Empty:
                        batch = []
                    self._reply(200, {"ok": True, "result": batch})
                else:
                    self._reply(404, {"ok": False, "error_code": 404, "description": "Not Found"})

            def _reply(self, code, payload):
                encoded = json.dumps(payload).encode("utf-8")
                try:
                    self.send_response(code)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(encoded)))
                    self.end_headers()
                    self.wfile.write(encoded)
                except (BrokenPipeError, ConnectionResetError):
                    pass

        self.httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.base_url = "http://127.0.0.1:%d" % self.httpd.server_address[1]
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    def close(self):
        self.httpd.shutdown()
        self.httpd.server_close()


def parse_multipart(ctype, raw):
    """Fields as strings, files as bytes."""
    msg = email.parser.BytesParser().parsebytes(b"Content-Type: " + ctype.encode() + b"\r\n\r\n" + raw)
    out = {}
    for part in msg.get_payload():
        name = part.get_param("name", header="content-disposition")
        data = part.get_payload(decode=True)
        out[name] = data if part.get_filename() else data.decode("utf-8")
    return out


class FormatTests(unittest.TestCase):
    def test_html_formatting_and_escaping(self):
        text, mode = tg_format.format_message(
            {
                "title": "Tool <bash>",
                "text": "Run a < b & c > d",
                "severity": "warn",
                "url": "https://oort.example.com/#/chat/s1",
            },
            "HTML",
        )
        self.assertEqual(mode, "HTML")
        self.assertIn("⚠️ <b>Tool &lt;bash&gt;</b>", text)
        self.assertIn("Run a &lt; b &amp; c &gt; d", text)
        self.assertIn('<a href="https://oort.example.com/#/chat/s1">Open in Oort</a>', text)

    def test_markdown_to_telegram_html(self):
        md = (
            "# Summary\n\n"
            "Use **bold**, *italic*, ~~old~~, `a < b`, and foo_bar_baz.\n"
            "See [Oort](https://oort.example.com/a_b) and <script>x</script>.\n\n"
            "> quote line\n\n"
            "```python\nprint('<b>hi</b>')\n```"
        )
        text, mode = tg_format.format_message({"text": md, "format": "markdown"}, "HTML")
        self.assertEqual(mode, "HTML")
        self.assertIn("<b>Summary</b>", text)
        self.assertIn("<b>bold</b>", text)
        self.assertIn("<i>italic</i>", text)
        self.assertIn("<s>old</s>", text)
        self.assertIn("<code>a &lt; b</code>", text)
        self.assertIn("foo_bar_baz", text)
        self.assertIn('<a href="https://oort.example.com/a_b">Oort</a>', text)
        self.assertIn("&lt;script&gt;x&lt;/script&gt;", text)
        self.assertIn("<blockquote>quote line</blockquote>", text)
        self.assertIn('<pre><code class="language-python">print(\'&lt;b&gt;hi&lt;/b&gt;\')</code></pre>', text)

    def test_markdown_falls_back_when_exceeding_limit(self):
        md = "**" + ("a" * 3900) + "**"
        text, mode = tg_format.format_message({"text": md, "format": "markdown"}, "HTML")
        self.assertEqual(mode, "HTML")
        self.assertLessEqual(len(text), tg_format.TELEGRAM_MAX_LEN)

    def test_localhost_url_rendered_as_code(self):
        text, _ = tg_format.format_message(
            {"title": "Done", "text": "ok", "severity": "ok", "url": "http://127.0.0.1:8080/#/chat/1"},
            "HTML",
        )
        self.assertIn("<code>http://127.0.0.1:8080/#/chat/1</code>", text)
        self.assertNotIn("<a href=", text)

    def test_long_html_body_clipped_within_limit(self):
        text, mode = tg_format.format_message(
            {"title": "Long", "text": "<" * 2000, "severity": "info"},
            "HTML",
        )
        self.assertEqual(mode, "HTML")
        self.assertLessEqual(len(text), tg_format.TELEGRAM_MAX_LEN)
        self.assertTrue(text.endswith("…"))

    def test_keyboard_layout_and_callback_limit(self):
        kb = tg_format.build_keyboard([
            {"id": "deny:n1", "label": "Deny"},
            {"id": "approve:n1", "label": "Approve"},
        ])
        self.assertEqual(len(kb["inline_keyboard"]), 1)
        self.assertEqual(len(kb["inline_keyboard"][0]), 2)

        many = tg_format.build_keyboard([
            {"id": "opt:%d" % i, "label": "Option number %d" % i} for i in range(4)
        ])
        self.assertEqual(len(many["inline_keyboard"]), 4)

        too_long = tg_format.build_keyboard([{"id": "x" * 65, "label": "Too big"}])
        self.assertIsNone(too_long)

    def test_build_bot_commands(self):
        cmds = tg_format.build_bot_commands([
            {"name": "/New", "args": "<prompt>", "description": "Start a session"},
            {"name": "new", "args": "", "description": "Duplicate"},
            {"name": "bad-name", "args": "", "description": "Ignored"},
            {"name": "status", "args": "", "description": "Show status"},
        ])
        self.assertEqual(
            cmds,
            [
                {"command": "new", "description": "<prompt> — Start a session"},
                {"command": "status", "description": "Show status"},
            ],
        )

    def test_command_mention_stripped(self):
        self.assertEqual(
            tg_format.strip_bot_mention_from_command("/new@oort_test_bot fix tests", "oort_test_bot"),
            "/new fix tests",
        )
        self.assertEqual(
            tg_format.strip_bot_mention_from_command("/status@OORT_TEST_BOT", "oort_test_bot"),
            "/status",
        )
        self.assertEqual(
            tg_format.strip_bot_mention_from_command("/new@other_bot hi", "oort_test_bot"),
            "/new@other_bot hi",
        )

    def test_voice_and_image_method_selection(self):
        self.assertEqual(tg_media.choose_attachment_method({"kind": "voice", "mime": "audio/ogg"})[0], "sendVoice")
        self.assertEqual(tg_media.choose_attachment_method({"kind": "voice", "mime": "audio/mpeg"})[0], "sendAudio")
        self.assertEqual(tg_media.choose_attachment_method({"kind": "image", "mime": "image/png"})[0], "sendPhoto")
        self.assertEqual(tg_media.choose_attachment_method({"kind": "image", "mime": "image/gif"})[0], "sendAnimation")
        self.assertEqual(tg_media.choose_attachment_method({"kind": "image", "mime": "image/svg+xml"})[0], "sendDocument")

    def test_redact_replaces_both_token_and_webhook_secret(self):
        old_token, old_secret = channel.state["token"], channel.state["webhook_secret"]
        try:
            channel.state["token"] = "TOK123"
            channel.state["webhook_secret"] = "SEC456"
            self.assertEqual(channel.redact("a TOK123 b SEC456"), "a <redacted> b <redacted>")
        finally:
            channel.state["token"], channel.state["webhook_secret"] = old_token, old_secret


class ProtocolTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.staging = os.path.join(self.tmp.name, "staging")
        os.makedirs(self.staging, exist_ok=True)
        self.tg = MockTelegramServer()
        self.proc = subprocess.Popen(
            [sys.executable, os.path.join(PLUGIN_DIR, "channel.py")],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            bufsize=1,
        )
        self.responses = queue.Queue()
        self.events = queue.Queue()
        self.seq = 0
        self.reader = threading.Thread(target=self._read_stdout, daemon=True)
        self.reader.start()

    def tearDown(self):
        if self.proc.poll() is None:
            try:
                self._call("shutdown")
            except Exception:
                pass
            self.proc.wait(timeout=3)
        for pipe in (self.proc.stdin, self.proc.stdout, self.proc.stderr):
            if pipe is not None:
                pipe.close()
        self.tg.close()
        self.tmp.cleanup()

    def _read_stdout(self):
        for line in self.proc.stdout:
            obj = json.loads(line)
            if "id" in obj:
                self.responses.put(obj)
            elif obj.get("event") == "inbound":
                self.events.put(obj["payload"])

    def _call(self, method, **extra):
        self.seq += 1
        req = {"id": "req-%s-%d" % (method, self.seq), "method": method}
        req.update(extra)
        self.proc.stdin.write(json.dumps(req) + "\n")
        self.proc.stdin.flush()
        resp = self.responses.get(timeout=5)
        self.assertEqual(resp["id"], req["id"])
        return resp

    def test_full_bidirectional_lifecycle(self):
        r = self._call(
            "init",
            channel_id="ch-1",
            kind="telegram",
            mode="bidirectional",
            name="Test TG",
            staging_dir=self.staging,
            config={
                "bot_token": self.tg.expected_token,
                "chat_id": "-100123456",
                "thread_id": "42",
                "api_base": self.tg.base_url,
                "poll_timeout_secs": 1,
                "drop_pending_updates": True,
            },
        )
        self.assertTrue(r["ok"], r)
        self.assertEqual(r["formats"], ["markdown", "plain"])
        self.assertEqual(r["max_message_len"], 4096)

        # Health check & set_commands
        self.assertTrue(self._call("health_check")["ok"])
        self.assertTrue(
            self._call(
                "set_commands",
                commands=[{"name": "new", "args": "<prompt>", "description": "Start session"}],
            )["ok"]
        )
        cmd_calls = [b for m, b in self.tg.calls if m == "setMyCommands"]
        self.assertEqual(cmd_calls[0]["commands"], [{"command": "new", "description": "<prompt> — Start session"}])

        # Typing & reactions (status hints map seen/done/failed -> 👀/👍/👎)
        self.assertTrue(self._call("typing", target={"chat_id": "-100123456", "thread_id": "42"}, action="upload_file")["ok"])
        action_calls = [b for m, b in self.tg.calls if m == "sendChatAction"]
        self.assertEqual(action_calls[0], {"chat_id": "-100123456", "action": "upload_document", "message_thread_id": 42})

        ref_in = {"platform_message_id": "200", "chat_id": "-100123456"}
        self.assertTrue(self._call("react", target=ref_in, emoji="✅", remove=False, status="done")["ok"])
        self.assertTrue(self._call("react", target=ref_in, emoji="🔥", remove=False)["ok"])
        self.assertTrue(self._call("react", target=ref_in, emoji="👀", remove=True, status="seen")["ok"])
        react_calls = [b for m, b in self.tg.calls if m == "setMessageReaction"]
        self.assertEqual(react_calls[0]["reaction"], [{"type": "emoji", "emoji": "👍"}])
        self.assertEqual(react_calls[1]["reaction"], [{"type": "emoji", "emoji": "🔥"}])
        self.assertEqual(react_calls[2]["reaction"], [])

        # Send with default chat_id fallback, actions, and reply_to_message_id
        sent = self._call(
            "send",
            message={
                "target": {"chat_id": "default", "reply_to_message_id": "55"},
                "title": "Tool approval required",
                "text": "Run cargo test",
                "severity": "warn",
                "url": "https://oort.example.com/#/chat/s1",
                "actions": [
                    {"id": "deny:n1", "label": "Deny", "style": "danger"},
                    {"id": "approve:n1", "label": "Approve", "style": "primary"},
                ],
            },
        )
        self.assertTrue(sent["ok"], sent)
        ref = sent["ref"]
        self.assertEqual(ref["chat_id"], "-100123456")
        self.assertEqual(ref["thread_id"], "42")
        self.assertEqual(ref["platform_message_id"], "101")

        # Edit removes buttons
        edited = self._call(
            "edit",
            target=ref,
            message={
                "target": {"chat_id": "-100123456"},
                "title": "Tool approval required",
                "text": "Run cargo test\nApproved by 777",
                "severity": "info",
                "actions": [],
            },
        )
        self.assertTrue(edited["ok"], edited)
        edit_calls = [b for m, b in self.tg.calls if m == "editMessageText"]
        self.assertEqual(edit_calls[0]["reply_markup"], {"inline_keyboard": []})

        # "message is not modified" is treated as success
        self.tg.not_modified = True
        self.assertTrue(
            self._call(
                "edit",
                target=ref,
                message={"target": {"chat_id": "-100123456"}, "title": "", "text": "same", "severity": "info"},
            )["ok"]
        )

        # Delete (normal and already-deleted)
        self.assertTrue(self._call("delete", target=ref)["ok"])
        self.tg.delete_missing = True
        self.assertTrue(self._call("delete", target=ref)["ok"])
        del_calls = [b for m, b in self.tg.calls if m == "deleteMessage"]
        self.assertEqual(len(del_calls), 2)

        # Inbound updates: mention + rich context, sticker, callback_query, voice, edited_message, reaction
        self.tg.updates.put(
            [
                {
                    "update_id": 10,
                    "message": {
                        "message_id": 200,
                        "message_thread_id": 42,
                        "from": {"id": 777, "is_bot": False, "first_name": "Ada", "last_name": "Lovelace", "username": "ada"},
                        "chat": {"id": -100123456, "type": "supergroup", "title": "Oort Dev"},
                        "text": "/new@oort_test_bot check CI",
                        "entities": [{"type": "bot_command", "offset": 0, "length": 18}],
                        "reply_to_message": {"message_id": 199, "text": "previous note"},
                    },
                },
                {
                    "update_id": 11,
                    "message": {
                        "message_id": 201,
                        "from": {"id": 777, "is_bot": False},
                        "chat": {"id": 777, "type": "private"},
                        "sticker": {"file_unique_id": "AgADxyz", "emoji": "\U0001f633", "set_name": "Cat_Memes"},
                    },
                },
                {
                    "update_id": 12,
                    "callback_query": {
                        "id": "cbq-1",
                        "from": {"id": 777, "is_bot": False},
                        "data": "approve:n1",
                        "message": {"message_id": 101, "chat": {"id": -100123456, "type": "supergroup"}},
                    },
                },
                {
                    "update_id": 13,
                    "message": {
                        "message_id": 202,
                        "from": {"id": 777, "is_bot": False},
                        "chat": {"id": 777, "type": "private"},
                        "voice": {"file_id": "f_voice", "mime_type": "audio/ogg", "duration": 4, "file_size": 9},
                    },
                },
                {
                    "update_id": 14,
                    "edited_message": {
                        "message_id": 200,
                        "message_thread_id": 42,
                        "from": {"id": 777, "is_bot": False},
                        "chat": {"id": -100123456, "type": "supergroup"},
                        "text": "updated text",
                    },
                },
                {
                    "update_id": 15,
                    "message_reaction": {
                        "chat": {"id": -100123456, "type": "supergroup"},
                        "message_id": 101,
                        "user": {"id": 777, "is_bot": False},
                        "old_reaction": [{"type": "emoji", "emoji": "👀"}],
                        "new_reaction": [{"type": "emoji", "emoji": "👍"}],
                    },
                },
            ]
        )

        ev1 = self.events.get(timeout=5)
        self.assertEqual(
            ev1,
            {
                "type": "message",
                "sender_id": "777",
                "sender_name": "Ada Lovelace",
                "sender_username": "ada",
                "chat_id": "-100123456",
                "chat_title": "Oort Dev",
                "thread_id": "42",
                "message_id": "200",
                "reply_to_message_id": "199",
                "reply_to_text": "previous note",
                "text": "/new check CI",
                "is_direct": False,
                "mentioned_bot": True,
            },
        )

        sticker = self.events.get(timeout=5)
        self.assertEqual(sticker["sticker"], {"id": "AgADxyz", "emoji": "\U0001f633", "set": "Cat_Memes"})

        cbq = self.events.get(timeout=5)
        self.assertEqual(
            cbq,
            {
                "type": "action",
                "sender_id": "777",
                "chat_id": "-100123456",
                "message_id": "101",
                "action_id": "approve:n1",
            },
        )

        voice = self.events.get(timeout=5)
        self.assertEqual(voice["text"], "")
        self.assertEqual(len(voice["attachments"]), 1)
        att = voice["attachments"][0]
        self.assertEqual(att["kind"], "voice")
        self.assertEqual(att["duration_secs"], 4.0)
        self.assertEqual(att["size"], len(b"OGG_BYTES"))
        with open(os.path.join(self.staging, att["path"]), "rb") as f:
            self.assertEqual(f.read(), b"OGG_BYTES")

        edited_ev = self.events.get(timeout=5)
        self.assertEqual(
            edited_ev,
            {
                "type": "message_edited",
                "message_id": "200",
                "thread_id": "42",
                "chat_id": "-100123456",
                "sender_id": "777",
                "text": "updated text",
            },
        )

        rx_add = self.events.get(timeout=5)
        rx_del = self.events.get(timeout=5)
        self.assertEqual(
            rx_add,
            {"type": "reaction", "sender_id": "777", "chat_id": "-100123456", "message_id": "101", "emoji": "👍", "added": True},
        )
        self.assertEqual(
            rx_del,
            {"type": "reaction", "sender_id": "777", "chat_id": "-100123456", "message_id": "101", "emoji": "👀", "added": False},
        )

        # Polling mode rejects webhook calls.
        wh = self._call("webhook", request={"method": "POST", "headers": {}, "body": "{}"})
        self.assertEqual(wh["status"], 404)

    def test_stream_private_draft_group_edit_and_fallback(self):
        config = {"bot_token": self.tg.expected_token, "chat_id": "777", "api_base": self.tg.base_url}
        self.assertTrue(self._call("init", channel_id="ch-st", kind="telegram", mode="bidirectional", name="ST", config=config)["ok"])

        # Private chat Markdown uses sendRichMessageDraft -> sendRichMessage (preserving reply_to_message_id).
        table_md = "| A | B |\n|---|---|\n| 1 | 2 |"
        s1 = self._call(
            "stream_start",
            message={"target": {"chat_id": "777", "reply_to_message_id": "55"}, "text": "Hello", "format": "markdown"},
        )
        self.assertTrue(s1["ok"], s1)
        ref1 = s1["ref"]
        self.assertTrue(ref1["platform_message_id"].startswith("draft:"), ref1)
        self.assertTrue(
            self._call(
                "stream_delta",
                target=ref1,
                delta=" table",
                message={"target": {"chat_id": "777"}, "text": table_md, "format": "markdown"},
            )["ok"]
        )
        self.assertTrue(
            self._call(
                "stream_end",
                target=ref1,
                message={"target": {"chat_id": "777"}, "text": table_md, "format": "markdown"},
            )["ok"]
        )
        rich_drafts = [b for m, b in self.tg.calls if m == "sendRichMessageDraft"]
        self.assertEqual(len(rich_drafts), 2)
        self.assertEqual(rich_drafts[0]["draft_id"], rich_drafts[1]["draft_id"])
        self.assertEqual(rich_drafts[1]["rich_message"], {"markdown": table_md})
        self.assertNotIn("disable_notification", rich_drafts[0])
        rich_sends = [b for m, b in self.tg.calls if m == "sendRichMessage"]
        self.assertEqual(len(rich_sends), 1)
        self.assertEqual(rich_sends[0]["rich_message"], {"markdown": table_md})
        self.assertEqual(rich_sends[0]["reply_parameters"]["message_id"], 55)

        # Group chat Markdown uses sendRichMessage + editMessageText(rich_message).
        self.tg.calls.clear()
        s2 = self._call(
            "stream_start",
            message={"target": {"chat_id": "-100123", "thread_id": "9"}, "text": "Part 1", "format": "markdown"},
        )
        self.assertTrue(s2["ok"], s2)
        ref2 = s2["ref"]
        self.assertFalse(ref2["platform_message_id"].startswith("draft:"))
        self.assertTrue(
            self._call(
                "stream_delta",
                target=ref2,
                delta=" more",
                message={"target": {"chat_id": "-100123"}, "text": "Part 1 more", "format": "markdown"},
            )["ok"]
        )
        self.assertTrue(
            self._call(
                "stream_end",
                target=ref2,
                message={"target": {"chat_id": "-100123"}, "text": table_md, "format": "markdown"},
            )["ok"]
        )
        self.assertEqual([m for m, _ in self.tg.calls], ["sendRichMessage", "editMessageText", "editMessageText"])
        self.assertEqual(self.tg.calls[2][1]["rich_message"], {"markdown": table_md})

        # Non-streamed send uses sendRichMessage for Markdown tables, falling back to sendMessage on 404.
        self.tg.calls.clear()
        self.assertTrue(
            self._call(
                "send",
                message={"target": {"chat_id": "777"}, "title": "Report", "text": table_md, "format": "markdown"},
            )["ok"]
        )
        self.assertEqual(self.tg.calls[0][0], "sendRichMessage")
        self.assertIn("**Report**", self.tg.calls[0][1]["rich_message"]["markdown"])

        # Fallback chain: sendRichMessageDraft (404) -> sendMessageDraft (404) -> sendMessage.
        self.tg.calls.clear()
        self.tg.rich_unsupported = True
        self.tg.draft_unsupported = True
        s3 = self._call(
            "stream_start",
            message={"target": {"chat_id": "777"}, "text": "Fallback start", "format": "markdown"},
        )
        self.assertTrue(s3["ok"], s3)
        self.assertFalse(s3["ref"]["platform_message_id"].startswith("draft:"))
        self.assertEqual([m for m, _ in self.tg.calls], ["sendRichMessageDraft", "sendMessageDraft", "sendMessage"])

    def test_outbound_attachments_and_voice(self):
        config = {"bot_token": self.tg.expected_token, "chat_id": "-1001", "api_base": self.tg.base_url}
        r = self._call("init", channel_id="ch-m", kind="telegram", mode="notify_only", name="M", staging_dir=self.staging, config=config)
        self.assertTrue(r["ok"], r)

        staged_file = os.path.join(self.staging, "report.txt")
        with open(staged_file, "wb") as f:
            f.write(b"hello report")

        sent = self._call(
            "send",
            message={
                "target": {"chat_id": "default", "reply_to_message_id": "9"},
                "text": "",
                "attachments": [
                    {"kind": "file", "mime": "text/plain", "filename": "report.txt", "path": staged_file, "caption": "See report"},
                    {"kind": "voice", "mime": "audio/mpeg", "filename": "voice.mp3", "data": base64.b64encode(b"MP3").decode(), "duration_secs": 3.2},
                ],
            },
        )
        self.assertTrue(sent["ok"], sent)
        media_calls = [(m, b) for m, b in self.tg.calls if m in ("sendDocument", "sendAudio")]
        self.assertEqual([m for m, _ in media_calls], ["sendDocument", "sendAudio"])
        self.assertEqual(media_calls[0][1]["document"], b"hello report")
        self.assertEqual(media_calls[0][1]["caption"], "See report")
        self.assertEqual(json.loads(media_calls[0][1]["reply_parameters"])["message_id"], 9)
        self.assertEqual(media_calls[1][1]["audio"], b"MP3")
        self.assertEqual(media_calls[1][1]["duration"], "3")
        self.assertNotIn("reply_parameters", media_calls[1][1])

        # Path outside staging_dir is refused with retryable=False.
        outside = os.path.join(self.tmp.name, "secret.txt")
        with open(outside, "wb") as f:
            f.write(b"nope")
        bad = self._call(
            "send",
            message={"target": {"chat_id": "default"}, "attachments": [{"kind": "file", "path": outside}]},
        )
        self.assertFalse(bad["ok"])
        self.assertIs(bad["retryable"], False)

    def test_webhook_mode_verification_and_dedup(self):
        config = {
            "bot_token": self.tg.expected_token,
            "chat_id": "-1001",
            "api_base": self.tg.base_url,
            "transport": "webhook",
            "webhook_secret": "MY_SECRET_TOKEN",
        }
        r = self._call(
            "init",
            channel_id="ch-w",
            kind="telegram",
            mode="bidirectional",
            name="W",
            webhook_url="https://oort.example.com/api/channels/ch-w/webhook",
            config=config,
        )
        self.assertTrue(r["ok"], r)
        wh_setup = [b for m, b in self.tg.calls if m == "setWebhook"]
        self.assertEqual(wh_setup[0]["url"], "https://oort.example.com/api/channels/ch-w/webhook")
        self.assertEqual(wh_setup[0]["secret_token"], "MY_SECRET_TOKEN")

        self.assertEqual(self._call("webhook", request={"method": "GET", "headers": {}, "body": ""})["status"], 405)
        self.assertEqual(
            self._call("webhook", request={"method": "POST", "headers": {"X-Telegram-Bot-Api-Secret-Token": "WRONG"}, "body": "{}"})["status"],
            403,
        )
        self.assertEqual(
            self._call("webhook", request={"method": "POST", "headers": {"x-telegram-bot-api-secret-token": "MY_SECRET_TOKEN"}, "body": "{"})["status"],
            400,
        )

        body = json.dumps({
            "update_id": 500,
            "message": {
                "message_id": 10,
                "from": {"id": 777, "is_bot": False},
                "chat": {"id": 777, "type": "private"},
                "text": "hello via webhook",
            },
        })
        req = {"method": "POST", "headers": {"X-Telegram-Bot-Api-Secret-Token": "MY_SECRET_TOKEN"}, "body": body}
        self.assertEqual(self._call("webhook", request=req)["status"], 200)
        # Duplicate update_id is accepted with 200 but ignored.
        self.assertEqual(self._call("webhook", request=req)["status"], 200)

        ev = self.events.get(timeout=5)
        self.assertEqual(ev["text"], "hello via webhook")
        with self.assertRaises(queue.Empty):
            self.events.get(timeout=0.3)

    def test_retryable_and_retry_after_hints(self):
        config = {"bot_token": self.tg.expected_token, "chat_id": "-1001", "api_base": self.tg.base_url}
        self.assertTrue(self._call("init", channel_id="ch-r", kind="telegram", mode="notify_only", name="R", config=config)["ok"])

        self.tg.next_error = (429, {"ok": False, "error_code": 429, "description": "Too Many Requests", "parameters": {"retry_after": 3}})
        r = self._call("send", message={"target": {"chat_id": "default"}, "text": "hi"})
        self.assertFalse(r["ok"])
        self.assertIs(r["retryable"], True)
        self.assertEqual(r["retry_after_ms"], 3000)

        self.tg.next_error = (403, {"ok": False, "error_code": 403, "description": "Forbidden: bot was blocked by the user"})
        r = self._call("send", message={"target": {"chat_id": "default"}, "text": "hi"})
        self.assertFalse(r["ok"])
        self.assertIs(r["retryable"], False)

    def test_stickers_are_uploaded_once_then_sent_by_file_id(self):
        config = {"bot_token": self.tg.expected_token, "chat_id": "-1001", "api_base": self.tg.base_url}
        r = self._call("init", channel_id="ch-s", kind="telegram", mode="notify_only", name="S", config=config)
        self.assertTrue(r["ok"], r)
        wave = {
            "pack": "oort-basic", "id": "wave", "format": "tgs", "mime": "application/x-tgsticker",
            "emoji": "\U0001f44b", "fallback": "\U0001f44b", "version": 1,
            "data": base64.b64encode(b"\x1f\x8bTGS").decode(),
        }
        target = {"chat_id": "default", "reply_to_message_id": "7"}

        sent = self._call("send", message={"target": target, "text": "hi", "stickers": [wave]})
        self.assertTrue(sent["ok"], sent)
        calls = [(m, b) for m, b in self.tg.calls if m in ("sendMessage", "sendSticker")]
        self.assertEqual([m for m, _ in calls], ["sendMessage", "sendSticker"])
        self.assertEqual(sent["ref"]["platform_message_id"], str(self.tg.msg_seq - 1))
        upload = calls[1][1]
        self.assertEqual(upload["sticker"], b"\x1f\x8bTGS")
        self.assertEqual(upload["emoji"], "\U0001f44b")
        self.assertNotIn("reply_parameters", upload)

        self.tg.calls.clear()
        sent = self._call("send", message={"target": target, "text": "", "stickers": [wave]})
        self.assertTrue(sent["ok"], sent)
        self.assertEqual([m for m, _ in self.tg.calls], ["sendSticker"])
        again = self.tg.calls[0][1]
        self.assertTrue(again["sticker"].startswith("FILE-"), again)
        self.assertEqual(again["reply_parameters"]["message_id"], 7)
        self.assertEqual(sent["ref"]["platform_message_id"], str(self.tg.msg_seq))

        self.tg.calls.clear()
        odd = dict(wave, format="svg", id="odd", fallback="[odd]")
        sent = self._call("send", message={"target": target, "text": "", "stickers": [odd]})
        self.assertTrue(sent["ok"], sent)
        self.assertEqual([(m, b["text"]) for m, b in self.tg.calls], [("sendMessage", "[odd]")])

    def test_token_redacted_on_init_failure(self):
        r = self._call(
            "init",
            channel_id="ch-bad",
            kind="telegram",
            mode="notify_only",
            name="Bad TG",
            config={"bot_token": "999999:SUPER_SECRET", "api_base": self.tg.base_url},
        )
        self.assertFalse(r["ok"])
        self.assertNotIn("SUPER_SECRET", r["error"])


if __name__ == "__main__":
    unittest.main()

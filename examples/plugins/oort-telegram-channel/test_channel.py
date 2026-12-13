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
import threading
import unittest

PLUGIN_DIR = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, PLUGIN_DIR)
import channel  # noqa: E402


class MockTelegramServer:
    def __init__(self, expected_token="123456:TEST_SECRET_TOKEN"):
        self.expected_token = expected_token
        self.calls = []
        self.updates = queue.Queue()
        self.not_modified = False
        self.msg_seq = 100
        self.lock = threading.Lock()
        server_ref = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, _fmt, *_args):
                pass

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

                if method == "getMe":
                    self._reply(200, {"ok": True, "result": {"id": 999, "is_bot": True, "username": "oort_test_bot"}})
                elif method == "sendMessage":
                    with server_ref.lock:
                        server_ref.msg_seq += 1
                        mid = server_ref.msg_seq
                    res = {"message_id": mid, "chat": {"id": int(body["chat_id"])}}
                    if "message_thread_id" in body:
                        res["message_thread_id"] = body["message_thread_id"]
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
                elif method == "answerCallbackQuery":
                    self._reply(200, {"ok": True, "result": True})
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
                self.send_response(code)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(encoded)))
                self.end_headers()
                self.wfile.write(encoded)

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
        text, mode = channel.format_message(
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

    def test_localhost_url_rendered_as_code(self):
        text, _ = channel.format_message(
            {"title": "Done", "text": "ok", "severity": "ok", "url": "http://127.0.0.1:8080/#/chat/1"},
            "HTML",
        )
        self.assertIn("<code>http://127.0.0.1:8080/#/chat/1</code>", text)
        self.assertNotIn("<a href=", text)

    def test_long_html_body_clipped_within_limit(self):
        text, mode = channel.format_message(
            {"title": "Long", "text": "<" * 2000, "severity": "info"},
            "HTML",
        )
        self.assertEqual(mode, "HTML")
        self.assertLessEqual(len(text), channel.TELEGRAM_MAX_LEN)
        self.assertTrue(text.endswith("…"))

    def test_command_mention_stripped(self):
        self.assertEqual(
            channel.strip_bot_mention_from_command("/new@oort_test_bot fix tests", "oort_test_bot"),
            "/new fix tests",
        )
        self.assertEqual(
            channel.strip_bot_mention_from_command("/status@OORT_TEST_BOT", "oort_test_bot"),
            "/status",
        )
        self.assertEqual(
            channel.strip_bot_mention_from_command("/new@other_bot hi", "oort_test_bot"),
            "/new@other_bot hi",
        )


class ProtocolTests(unittest.TestCase):
    def setUp(self):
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

    def _read_stdout(self):
        for line in self.proc.stdout:
            obj = json.loads(line)
            if "id" in obj:
                self.responses.put(obj)
            elif obj.get("event") == "inbound":
                self.events.put(obj["payload"])

    def _call(self, method, **extra):
        req = {"id": "req-%s-%d" % (method, id(extra)), "method": method}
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

        # Health check
        self.assertTrue(self._call("health_check")["ok"])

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

        # Verify sendMessage payload sent to Telegram
        send_calls = [b for m, b in self.tg.calls if m == "sendMessage"]
        self.assertEqual(len(send_calls), 1)
        self.assertEqual(send_calls[0]["message_thread_id"], 42)
        self.assertEqual(
            send_calls[0]["reply_parameters"],
            {"message_id": 55, "allow_sending_without_reply": True},
        )
        self.assertEqual(
            send_calls[0]["reply_markup"]["inline_keyboard"][0][1]["callback_data"],
            "approve:n1",
        )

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

        # Inbound group message mentioning bot + callback_query action
        self.tg.updates.put(
            [
                {
                    "update_id": 10,
                    "message": {
                        "message_id": 200,
                        "message_thread_id": 42,
                        "from": {"id": 777, "is_bot": False},
                        "chat": {"id": -100123456, "type": "supergroup"},
                        "text": "/new@oort_test_bot check CI",
                        "entities": [{"type": "bot_command", "offset": 0, "length": 18}],
                    },
                },
                {
                    "update_id": 12,
                    "message": {
                        "message_id": 201,
                        "from": {"id": 777, "is_bot": False},
                        "chat": {"id": 777, "type": "private"},
                        "sticker": {"file_unique_id": "AgADxyz", "emoji": "\U0001f633", "set_name": "Cat_Memes"},
                    },
                },
                {
                    "update_id": 11,
                    "callback_query": {
                        "id": "cbq-1",
                        "from": {"id": 777, "is_bot": False},
                        "data": "approve:n1",
                        "message": {"message_id": 101, "chat": {"id": -100123456, "type": "supergroup"}},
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
                "chat_id": "-100123456",
                "thread_id": "42",
                "message_id": "200",
                "text": "/new check CI",
                "is_direct": False,
                "mentioned_bot": True,
            },
        )

        sticker = self.events.get(timeout=5)
        self.assertEqual(sticker["text"], "")
        self.assertTrue(sticker["is_direct"])
        self.assertEqual(sticker["sticker"], {"id": "AgADxyz", "emoji": "\U0001f633", "set": "Cat_Memes"})

        ev2 = self.events.get(timeout=5)
        self.assertEqual(
            ev2,
            {
                "type": "action",
                "sender_id": "777",
                "chat_id": "-100123456",
                "message_id": "101",
                "action_id": "approve:n1",
            },
        )

        # answerCallbackQuery was invoked
        ack_calls = [b for m, b in self.tg.calls if m == "answerCallbackQuery"]
        self.assertEqual(ack_calls, [{"callback_query_id": "cbq-1"}])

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

        # Text first, then the sticker uploaded as a file.
        sent = self._call("send", message={"target": target, "text": "hi", "stickers": [wave]})
        self.assertTrue(sent["ok"], sent)
        calls = [(m, b) for m, b in self.tg.calls if m in ("sendMessage", "sendSticker")]
        self.assertEqual([m for m, _ in calls], ["sendMessage", "sendSticker"])
        self.assertEqual(sent["ref"]["platform_message_id"], str(self.tg.msg_seq - 1))
        upload = calls[1][1]
        self.assertEqual(upload["sticker"], b"\x1f\x8bTGS")
        self.assertEqual(upload["emoji"], "\U0001f44b")
        self.assertNotIn("reply_parameters", upload)

        # A sticker alone: by file_id, replying where the message would have.
        self.tg.calls.clear()
        sent = self._call("send", message={"target": target, "text": "", "stickers": [wave]})
        self.assertTrue(sent["ok"], sent)
        self.assertEqual([m for m, _ in self.tg.calls], ["sendSticker"])
        again = self.tg.calls[0][1]
        self.assertTrue(again["sticker"].startswith("FILE-"), again)
        self.assertEqual(again["reply_parameters"]["message_id"], 7)
        self.assertEqual(sent["ref"]["platform_message_id"], str(self.tg.msg_seq))

        # A format Telegram cannot take as a sticker falls back to its text.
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

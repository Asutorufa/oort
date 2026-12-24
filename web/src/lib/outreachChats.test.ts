import assert from "node:assert/strict";
import test from "node:test";
import { chatId, chatName, pinnedChat, shownChats, WEB_SHOWN } from "./outreachChats.ts";

const web = (chat_id: string, muted = false) => ({ channel_id: "web", chat_id, thread_id: "", is_web: true, muted });

test("the chosen chat", () => {
  assert.equal(pinnedChat({ heartbeat_channel_id: null, heartbeat_chat_id: null, heartbeat_thread_id: null }), null);
  const c = pinnedChat({ heartbeat_channel_id: "web", heartbeat_chat_id: "s", heartbeat_thread_id: null });
  assert.equal(c && chatId(c), chatId(web("s")));
});

test("names", () => {
  assert.equal(chatName({ is_web: true, title: " Exams ", chat_id: "s", thread_id: "" }, "Untitled"), "Exams");
  assert.equal(chatName({ is_web: true, title: " ", chat_id: "s", thread_id: "" }, "Untitled"), "Untitled");
  assert.equal(chatName({ is_web: false, title: "Exams", chat_id: "42", thread_id: "7" }, "Untitled"), "42 · 7");
});

test("many web chats fold, except those something was set for", () => {
  const many = Array.from({ length: WEB_SHOWN + 4 }, (_, i) => web(`s${i}`, i === WEB_SHOWN + 1));
  const im = { channel_id: "tg", chat_id: "42", thread_id: "", is_web: false, muted: false };
  const ids = (all: boolean) => shownChats([...many, im], web(`s${WEB_SHOWN + 3}`), all).map((c) => c.chat_id);
  assert.deepEqual(ids(false).slice(WEB_SHOWN), [`s${WEB_SHOWN + 1}`, `s${WEB_SHOWN + 3}`, "42"]);
  assert.equal(ids(true).length, WEB_SHOWN + 5);
});

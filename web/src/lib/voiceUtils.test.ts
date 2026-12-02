import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  formatElapsed,
  insertTranscriptAtCursor,
  pickRecorderMimeType,
  resolveSpeechLang,
  resolveWhisperLang,
} from "./voiceUtils.ts";

describe("voiceUtils helpers", () => {
  it("resolves BCP-47 speech recognition language from preference or UI locale", () => {
    assert.equal(resolveSpeechLang("auto", "ja"), "ja-JP");
    assert.equal(resolveSpeechLang("auto", "ko"), "ko-KR");
    assert.equal(resolveSpeechLang("auto", "en"), "en-US");
    assert.equal(resolveSpeechLang("zh", "en"), "zh-CN");
    assert.equal(resolveSpeechLang("en", "ja"), "en-US");
  });

  it("resolves Whisper language parameter", () => {
    assert.equal(resolveWhisperLang("auto"), "");
    assert.equal(resolveWhisperLang("ja"), "ja");
    assert.equal(resolveWhisperLang("zh"), "zh");
  });

  it("picks Opus WebM first and falls back to MP4 for iOS Safari", () => {
    assert.equal(
      pickRecorderMimeType((m) => m === "audio/webm;codecs=opus" || m === "audio/mp4"),
      "audio/webm;codecs=opus",
    );
    assert.equal(
      pickRecorderMimeType((m) => m === "audio/mp4"),
      "audio/mp4",
    );
    assert.equal(
      pickRecorderMimeType(() => false),
      "",
    );
  });

  it("inserts transcript at cursor with clean spacing", () => {
    assert.deepEqual(insertTranscriptAtCursor("", "hello world", 0, 0), {
      text: "hello world",
      caret: 11,
    });
    assert.deepEqual(insertTranscriptAtCursor("check", "Rust borrow checker", 5, 5), {
      text: "check Rust borrow checker",
      caret: 25,
    });
    assert.deepEqual(insertTranscriptAtCursor("hello world", "beautiful", 6, 6), {
      text: "hello beautiful world",
      caret: 16,
    });
    assert.deepEqual(insertTranscriptAtCursor("hello old world", "new", 6, 9), {
      text: "hello new world",
      caret: 9,
    });
  });

  it("formats elapsed recording seconds", () => {
    assert.equal(formatElapsed(0), "0:00");
    assert.equal(formatElapsed(12), "0:12");
    assert.equal(formatElapsed(65), "1:05");
    assert.equal(formatElapsed(120), "2:00");
  });
});

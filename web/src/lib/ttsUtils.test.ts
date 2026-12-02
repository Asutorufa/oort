import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { chunkSpeechText, detectSpeechLang, pickBestBrowserVoice, stripMarkdownForSpeech } from "./ttsUtils.ts";

describe("ttsUtils helpers", () => {
  it("strips markdown syntax, links, and code blocks for natural speech", () => {
    const md = "## 标题\n\n**加粗**和[链接](https://example.com)以及`code`。\n\n```ts\nconst x = 1;\n```\n\n结束！";
    const plain = stripMarkdownForSpeech(md);
    assert.ok(plain.includes("标题"));
    assert.ok(plain.includes("加粗"));
    assert.ok(plain.includes("链接"));
    assert.ok(plain.includes("code"));
    assert.ok(!plain.includes("https://example.com"));
    assert.ok(!plain.includes("const x = 1"));
    assert.ok(!plain.includes("**"));
  });

  it("chunks long text on sentence boundaries under maxLen", () => {
    const text = "第一句话很长。".repeat(30);
    const chunks = chunkSpeechText(text, 50);
    assert.ok(chunks.length > 1);
    for (const c of chunks) {
      assert.ok(c.length <= 50);
    }
    assert.equal(chunks.join(""), text);
  });

  it("detects zh/ja/ko/en speech language from reply text", () => {
    assert.equal(detectSpeechLang("一个物理层面的提示：打第一关别瞄目标本身。", "ja"), "zh-CN");
    assert.equal(detectSpeechLang("これはテストの日本語メッセージです。", "en"), "ja-JP");
    assert.equal(detectSpeechLang("안녕하세요 테스트 메시지입니다.", "en"), "ko-KR");
    assert.equal(detectSpeechLang("This is an English response about Rust.", "ja"), "en-US");
  });

  it("prefers Natural/Google/Enhanced browser voices over compact defaults and honors explicit voiceURI", () => {
    const voices = [
      { name: "Tingting (Compact)", lang: "zh-CN", voiceURI: "tingting-compact", localService: true },
      { name: "Google 普通话（中国大陆）", lang: "zh-CN", voiceURI: "google-zh", localService: false },
      { name: "Microsoft Xiaoxiao Online (Natural) - Chinese (Mainland)", lang: "zh-CN", voiceURI: "ms-xiaoxiao", localService: false },
      { name: "Kyoko (Enhanced)", lang: "ja-JP", voiceURI: "kyoko-enh", localService: true },
    ];
    assert.equal(pickBestBrowserVoice(voices, "zh-CN")?.voiceURI, "ms-xiaoxiao");
    assert.equal(pickBestBrowserVoice(voices, "ja-JP")?.voiceURI, "kyoko-enh");
    assert.equal(pickBestBrowserVoice(voices, "zh-CN", "google-zh")?.voiceURI, "google-zh");
  });
});

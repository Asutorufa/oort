export type TtsEngine = "browser" | "api";

/**
 * Strips Markdown formatting so spoken output sounds natural instead of reading punctuation,
 * code fences, or raw URLs verbatim.
 */
export function stripMarkdownForSpeech(markdown: string): string {
  return markdown
    // Remove fenced code blocks completely (reading raw code aloud is rarely helpful)
    .replace(/```[\s\S]*?```/g, " ")
    // Remove HTML comments & tags
    .replace(/<!--[\s\S]*?-->/g, " ")
    .replace(/<\/?[a-z][^>]*>/gi, " ")
    // Images: drop completely
    .replace(/!\[[^\]]*\]\([^)]*\)/g, " ")
    // Links: keep visible label
    .replace(/\[([^\]]+)\]\([^)]*\)/g, "$1")
    // Inline code: keep inner text without backticks
    .replace(/`([^`]+)`/g, "$1")
    // Headings & blockquotes & horizontal rules
    .replace(/^\s{0,3}#{1,6}\s+/gm, "")
    .replace(/^\s{0,3}>\s?/gm, "")
    .replace(/^\s{0,3}([-*_]){3,}\s*$/gm, " ")
    // List bullets
    .replace(/^\s*[-*+]\s+/gm, "")
    // Bold / italic / strikethrough markers
    .replace(/(\*\*|__)(.*?)\1/g, "$2")
    .replace(/(\*|_)(.*?)\1/g, "$2")
    .replace(/~~(.*?)~~/g, "$1")
    // Table pipes
    .replace(/\|/g, " ")
    // Collapse whitespace
    .replace(/[ \t]+/g, " ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

/**
 * Splits long text into natural sentence/paragraph chunks under `maxLen` characters so neither
 * browser speechSynthesis nor API providers truncate long assistant replies.
 */
export function chunkSpeechText(text: string, maxLen = 1200): string[] {
  const clean = text.trim();
  if (!clean) return [];
  if (clean.length <= maxLen) return [clean];

  const chunks: string[] = [];
  let remaining = clean;
  while (remaining.length > maxLen) {
    const windowStr = remaining.slice(0, maxLen);
    // Prefer paragraph break, then sentence-ending punctuation, then whitespace.
    let splitAt = windowStr.lastIndexOf("\n\n");
    if (splitAt < maxLen * 0.3) {
      const sentenceMatches = [...windowStr.matchAll(/[。！？.!?](?:\s|$)/g)];
      const last = sentenceMatches[sentenceMatches.length - 1];
      if (last && last.index !== undefined && last.index >= maxLen * 0.3) {
        splitAt = last.index + 1;
      }
    }
    if (splitAt < maxLen * 0.3) {
      const sp = windowStr.lastIndexOf(" ");
      splitAt = sp >= maxLen * 0.3 ? sp : maxLen;
    }
    const head = remaining.slice(0, splitAt).trim();
    if (head) chunks.push(head);
    remaining = remaining.slice(splitAt).trim();
  }
  if (remaining) chunks.push(remaining);
  return chunks;
}

/**
 * Infers the best BCP-47 speech language from the text itself (so Chinese replies are spoken in
 * Chinese even when the UI is in Japanese), falling back to the active UI locale.
 */
export function detectSpeechLang(text: string, fallbackLocale: "en" | "ja" | "ko"): string {
  const sample = text.slice(0, 600);
  const kanaCount = (sample.match(/[\u3040-\u30ff]/g) ?? []).length;
  const hangulCount = (sample.match(/[\uac00-\ud7af]/g) ?? []).length;
  const hanCount = (sample.match(/[\u4e00-\u9fff]/g) ?? []).length;

  if (kanaCount >= 3) return "ja-JP";
  if (hangulCount >= 3) return "ko-KR";
  if (hanCount >= 4) return "zh-CN";
  const latinCount = (sample.match(/[A-Za-z]/g) ?? []).length;
  if (latinCount >= 12) return "en-US";

  switch (fallbackLocale) {
    case "ja":
      return "ja-JP";
    case "ko":
      return "ko-KR";
    default:
      return "en-US";
  }
}

export interface BrowserVoiceLike {
  name: string;
  lang: string;
  voiceURI: string;
  localService?: boolean;
  default?: boolean;
}

/** Scores a browser SpeechSynthesisVoice so Natural/Enhanced/Google voices outrank robotic compact ones. */
export function scoreBrowserVoice(voice: BrowserVoiceLike, targetLang: string): number {
  const vLang = voice.lang.toLowerCase().replace("_", "-");
  const tLang = targetLang.toLowerCase().replace("_", "-");
  const tBase = tLang.split("-")[0];
  let score = 0;

  if (vLang === tLang) score += 40;
  else if (vLang.startsWith(`${tBase}-`) || vLang === tBase) score += 20;
  else return -1000;

  const n = voice.name.toLowerCase();
  if (n.includes("natural") || n.includes("neural")) score += 60;
  if (n.includes("online")) score += 35;
  if (n.includes("premium") || n.includes("enhanced") || n.includes("siri")) score += 30;
  if (n.includes("google")) score += 25;
  if (n.includes("microsoft")) score += 10;
  if (n.includes("compact") || n.includes("espeak")) score -= 25;
  if (voice.localService === false) score += 8;
  return score;
}

/** Picks the user's preferred voiceURI if present, or the highest-scoring voice for `targetLang`. */
export function pickBestBrowserVoice<T extends BrowserVoiceLike>(
  voices: readonly T[],
  targetLang: string,
  preferredUri?: string,
): T | null {
  if (!voices.length) return null;
  if (preferredUri) {
    const exact = voices.find((v) => v.voiceURI === preferredUri || v.name === preferredUri);
    if (exact) return exact;
  }
  let best: T | null = null;
  let bestScore = -1000;
  for (const v of voices) {
    const s = scoreBrowserVoice(v, targetLang);
    if (s > bestScore) {
      bestScore = s;
      best = v;
    }
  }
  return best;
}

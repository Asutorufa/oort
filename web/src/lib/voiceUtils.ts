export type VoiceEngine = "auto" | "browser" | "whisper";
export type VoiceLanguage = "auto" | "en" | "ja" | "ko" | "zh";
export type UiLocaleCode = "en" | "ja" | "ko";

/** Resolves a BCP-47 speech recognition tag from user preference and active UI locale. */
export function resolveSpeechLang(pref: VoiceLanguage, uiLocale: UiLocaleCode): string {
  const code = pref === "auto" ? uiLocale : pref;
  switch (code) {
    case "ja":
      return "ja-JP";
    case "ko":
      return "ko-KR";
    case "zh":
      return "zh-CN";
    default:
      return "en-US";
  }
}

/** Resolves the ISO-639-1 language parameter sent to Whisper (empty string means auto-detect). */
export function resolveWhisperLang(pref: VoiceLanguage): string {
  return pref === "auto" ? "" : pref;
}

/** Picks the best MediaRecorder MIME type supported by the current browser (Opus → WebM → iOS MP4). */
export function pickRecorderMimeType(isSupported: (mime: string) => boolean): string {
  const candidates = ["audio/webm;codecs=opus", "audio/webm", "audio/mp4", "audio/ogg;codecs=opus"];
  for (const mime of candidates) {
    if (isSupported(mime)) return mime;
  }
  return "";
}

/** Inserts transcribed text at `[start, end]` in a draft, adding tidy whitespace when needed. */
export function insertTranscriptAtCursor(
  draft: string,
  transcript: string,
  start: number,
  end: number,
): { text: string; caret: number } {
  const clean = transcript.trim();
  const s = Math.max(0, Math.min(start, draft.length));
  const e = Math.max(s, Math.min(end, draft.length));
  if (!clean) return { text: draft, caret: e };

  const before = draft.slice(0, s);
  const after = draft.slice(e);
  const needsLeadSpace = before.length > 0 && !/[\s(\[{「『（【]$/.test(before) && !/^[\s,.;:!?、。！？)\]}」』）】]/.test(clean);
  const needsTrailSpace = after.length > 0 && !/^[\s,.;:!?、。！？)\]}」』）】]/.test(after);

  const inserted = `${needsLeadSpace ? " " : ""}${clean}${needsTrailSpace ? " " : ""}`;
  return {
    text: `${before}${inserted}${after}`,
    caret: before.length + inserted.length,
  };
}

/** Formats elapsed recording seconds as `m:ss`. */
export function formatElapsed(totalSeconds: number): string {
  const sec = Math.max(0, Math.floor(totalSeconds));
  const m = Math.floor(sec / 60);
  const s = sec % 60;
  return `${m}:${s < 10 ? "0" : ""}${s}`;
}

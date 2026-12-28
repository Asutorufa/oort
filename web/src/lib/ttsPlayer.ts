import { useEffect, useState, useSyncExternalStore } from "react";
import { synthesizeSpeechStream } from "../api/audio";
import { currentLocale } from "../i18n";
import { CUSTOM_TTS_PROVIDER, getTtsPrefs, type TtsPrefs } from "./ttsPrefs";
import { chunkSpeechText, detectSpeechLang, pickBestBrowserVoice, scoreBrowserVoice, stripMarkdownForSpeech } from "./ttsUtils";

export type TtsStatus = "idle" | "loading" | "playing";

export interface TtsAdapterContext {
  chunks: string[];
  lang: string;
  prefs: TtsPrefs;
  signal: AbortSignal;
  onPlaying: () => void;
}

/** Pluggable frontend TTS playback adapter (Browser SpeechSynthesis, Backend API, etc.). */
export interface TtsAdapter {
  speak(ctx: TtsAdapterContext): Promise<void>;
  stop(): void;
}

function pickBrowserVoice(lang: string, preferredUri?: string): SpeechSynthesisVoice | null {
  if (typeof window === "undefined" || !("speechSynthesis" in window)) return null;
  const voices = window.speechSynthesis.getVoices();
  return pickBestBrowserVoice(voices, lang, preferredUri);
}

class BrowserTtsAdapter implements TtsAdapter {
  async speak({ chunks, lang, prefs, signal, onPlaying }: TtsAdapterContext): Promise<void> {
    if (typeof window === "undefined" || !("speechSynthesis" in window)) {
      throw new Error("UNSUPPORTED");
    }
    const synth = window.speechSynthesis;
    synth.cancel();

    for (let i = 0; i < chunks.length; i++) {
      if (signal.aborted) return;
      await new Promise<void>((resolve, reject) => {
        const utter = new SpeechSynthesisUtterance(chunks[i]);
        utter.lang = lang;
        utter.rate = prefs.speed;
        const voice = pickBrowserVoice(lang, prefs.browserVoice);
        if (voice) utter.voice = voice;

        const onAbort = () => {
          synth.cancel();
          resolve();
        };
        signal.addEventListener("abort", onAbort, { once: true });

        utter.onstart = () => {
          if (i === 0) onPlaying();
        };
        utter.onend = () => {
          signal.removeEventListener("abort", onAbort);
          resolve();
        };
        utter.onerror = (ev) => {
          signal.removeEventListener("abort", onAbort);
          if (signal.aborted || ev.error === "canceled" || ev.error === "interrupted") {
            resolve();
          } else {
            reject(new Error(ev.error || "speech error"));
          }
        };
        synth.speak(utter);
      });
    }
  }

  stop(): void {
    if (typeof window !== "undefined" && "speechSynthesis" in window) {
      window.speechSynthesis.cancel();
    }
  }
}

function canStreamMse(mimeType: string): boolean {
  return (
    typeof MediaSource !== "undefined" &&
    typeof MediaSource.isTypeSupported === "function" &&
    MediaSource.isTypeSupported(mimeType)
  );
}

function waitForUpdateEnd(sb: SourceBuffer, signal: AbortSignal): Promise<void> {
  if (!sb.updating || signal.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const done = () => {
      sb.removeEventListener("updateend", done);
      sb.removeEventListener("error", done);
      signal.removeEventListener("abort", done);
      resolve();
    };
    sb.addEventListener("updateend", done, { once: true });
    sb.addEventListener("error", done, { once: true });
    signal.addEventListener("abort", done, { once: true });
  });
}

class ApiTtsAdapter implements TtsAdapter {
  private audio: HTMLAudioElement | null = null;
  private objectUrl: string | null = null;

  private releaseAudio() {
    if (this.audio) {
      this.audio.pause();
      this.audio.src = "";
      this.audio = null;
    }
    if (this.objectUrl) {
      URL.revokeObjectURL(this.objectUrl);
      this.objectUrl = null;
    }
  }

  private async playBlob(blob: Blob, signal: AbortSignal, notifyPlaying: () => void): Promise<void> {
    await new Promise<void>((resolve, reject) => {
      this.releaseAudio();
      const url = URL.createObjectURL(blob);
      const audio = new Audio(url);
      this.objectUrl = url;
      this.audio = audio;

      const onAbort = () => {
        this.releaseAudio();
        resolve();
      };
      signal.addEventListener("abort", onAbort, { once: true });

      audio.onplay = () => {
        notifyPlaying();
      };
      audio.onended = () => {
        signal.removeEventListener("abort", onAbort);
        this.releaseAudio();
        resolve();
      };
      audio.onerror = () => {
        signal.removeEventListener("abort", onAbort);
        this.releaseAudio();
        reject(new Error("audio playback failed"));
      };
      audio.play().catch((err) => {
        signal.removeEventListener("abort", onAbort);
        this.releaseAudio();
        reject(err instanceof Error ? err : new Error(String(err)));
      });
    });
  }

  private async playStream(
    body: ReadableStream<Uint8Array>,
    mimeType: string,
    signal: AbortSignal,
    notifyPlaying: () => void,
  ): Promise<void> {
    this.releaseAudio();
    const mediaSource = new MediaSource();
    const url = URL.createObjectURL(mediaSource);
    const audio = new Audio(url);
    this.objectUrl = url;
    this.audio = audio;

    const reader = body.getReader();

    let settlePlayback!: (err?: Error) => void;
    let playbackSettled = false;
    const finishPlayback = (err?: Error) => {
      if (playbackSettled) return;
      playbackSettled = true;
      settlePlayback(err);
    };

    const playbackDone = new Promise<void>((resolve, reject) => {
      settlePlayback = (err?: Error) => {
        if (err) reject(err);
        else resolve();
      };
    });

    const onAbort = () => {
      reader.cancel().catch(() => {});
      this.releaseAudio();
      finishPlayback();
    };
    signal.addEventListener("abort", onAbort, { once: true });

    audio.onplay = () => {
      notifyPlaying();
    };
    audio.onended = () => {
      finishPlayback();
    };
    audio.onerror = () => {
      if (!signal.aborted) finishPlayback(new Error("audio playback failed"));
    };

    try {
      await new Promise<void>((resolve) => {
        if (mediaSource.readyState === "open" || signal.aborted) {
          resolve();
          return;
        }
        const onOpen = () => {
          mediaSource.removeEventListener("sourceopen", onOpen);
          signal.removeEventListener("abort", onOpen);
          resolve();
        };
        mediaSource.addEventListener("sourceopen", onOpen, { once: true });
        signal.addEventListener("abort", onOpen, { once: true });
      });

      if (signal.aborted || mediaSource.readyState !== "open") return;

      const sourceBuffer = mediaSource.addSourceBuffer(mimeType);
      let started = false;
      let appendedAny = false;

      while (!signal.aborted) {
        const { done, value } = await reader.read();
        if (done) break;
        if (!value || value.byteLength === 0) continue;

        await waitForUpdateEnd(sourceBuffer, signal);
        if (signal.aborted || mediaSource.readyState !== "open") break;

        try {
          sourceBuffer.appendBuffer(value as Uint8Array<ArrayBuffer>);
        } catch (err) {
          if (err instanceof DOMException && err.name === "QuotaExceededError") {
            const evictEnd = Math.max(0, audio.currentTime - 5);
            if (evictEnd > 0) {
              sourceBuffer.remove(0, evictEnd);
              await waitForUpdateEnd(sourceBuffer, signal);
              if (signal.aborted || mediaSource.readyState !== "open") break;
              sourceBuffer.appendBuffer(value as Uint8Array<ArrayBuffer>);
            } else {
              throw err;
            }
          } else {
            throw err;
          }
        }
        appendedAny = true;

        if (!started) {
          started = true;
          audio.play().catch((err) => {
            if (!signal.aborted) {
              finishPlayback(err instanceof Error ? err : new Error(String(err)));
            }
          });
        }
      }

      if (signal.aborted) return;

      await waitForUpdateEnd(sourceBuffer, signal);
      if (mediaSource.readyState === "open") {
        try {
          mediaSource.endOfStream();
        } catch {
          // ignore if already ended/closed
        }
      }

      if (!appendedAny) {
        finishPlayback();
      }
      await playbackDone;
    } finally {
      signal.removeEventListener("abort", onAbort);
      reader.cancel().catch(() => {});
      this.releaseAudio();
    }
  }

  async speak({ chunks, lang, prefs, signal, onPlaying }: TtsAdapterContext): Promise<void> {
    const isCustom = prefs.providerId === CUSTOM_TTS_PROVIDER;
    let notifiedPlaying = false;
    const notifyPlaying = () => {
      if (!notifiedPlaying) {
        notifiedPlaying = true;
        onPlaying();
      }
    };

    for (let i = 0; i < chunks.length; i++) {
      if (signal.aborted) return;
      const res = await synthesizeSpeechStream(
        {
          text: chunks[i],
          backend: "openai_compatible",
          providerId: !isCustom && prefs.providerId ? prefs.providerId : undefined,
          baseUrl: isCustom ? prefs.baseUrl.trim() || undefined : undefined,
          apiKey: isCustom ? prefs.apiKey.trim() || undefined : undefined,
          model: prefs.model.trim() || "tts-1",
          voice: prefs.voice.trim() || "alloy",
          speed: prefs.speed,
          language: lang.split("-")[0],
        },
        signal,
      );
      if (signal.aborted) return;

      const mimeType =
        res.headers.get("content-type")?.split(";")[0]?.trim().toLowerCase() || "audio/mpeg";
      if (res.body && canStreamMse(mimeType)) {
        await this.playStream(res.body, mimeType, signal, notifyPlaying);
      } else {
        const blob = await res.blob();
        if (signal.aborted) return;
        await this.playBlob(blob, signal, notifyPlaying);
      }
    }
  }

  stop(): void {
    this.releaseAudio();
  }
}

interface PlayerState {
  activeId: string | null;
  status: TtsStatus;
}

const listeners = new Set<() => void>();
let state: PlayerState = { activeId: null, status: "idle" };
let activeAbort: AbortController | null = null;
let activeAdapter: TtsAdapter | null = null;

function emit(next: PlayerState) {
  state = next;
  for (const fn of listeners) fn();
}

export function stopSpeaking(): void {
  activeAbort?.abort();
  activeAbort = null;
  activeAdapter?.stop();
  activeAdapter = null;
  if (state.status !== "idle" || state.activeId !== null) {
    emit({ activeId: null, status: "idle" });
  }
}

export async function toggleSpeakMessage(id: string, markdown: string, onError: (msg: string) => void): Promise<void> {
  if (state.activeId === id && state.status !== "idle") {
    stopSpeaking();
    return;
  }

  stopSpeaking();
  const plain = stripMarkdownForSpeech(markdown);
  if (!plain) return;

  const prefs = getTtsPrefs();
  const lang = detectSpeechLang(plain, currentLocale());
  const maxChunk = prefs.engine === "api" ? 3000 : 800;
  const chunks = chunkSpeechText(plain, maxChunk);
  if (!chunks.length) return;

  const ctrl = new AbortController();
  const adapter: TtsAdapter = prefs.engine === "api" ? new ApiTtsAdapter() : new BrowserTtsAdapter();
  activeAbort = ctrl;
  activeAdapter = adapter;
  emit({ activeId: id, status: "loading" });

  try {
    await adapter.speak({
      chunks,
      lang,
      prefs,
      signal: ctrl.signal,
      onPlaying: () => {
        if (activeAbort === ctrl) emit({ activeId: id, status: "playing" });
      },
    });
  } catch (err) {
    if (!ctrl.signal.aborted) {
      onError(err instanceof Error ? err.message : String(err));
    }
  } finally {
    if (activeAbort === ctrl) {
      activeAbort = null;
      activeAdapter = null;
      emit({ activeId: null, status: "idle" });
    }
  }
}

export function useTtsStatus(id: string): TtsStatus {
  const snap = useSyncExternalStore(
    (cb) => {
      listeners.add(cb);
      return () => listeners.delete(cb);
    },
    () => state,
    () => state,
  );
  return snap.activeId === id ? snap.status : "idle";
}

/** Lists available browser SpeechSynthesis voices, sorted with higher-quality voices first. */
export function useBrowserVoices(): SpeechSynthesisVoice[] {
  const [voices, setVoices] = useState<SpeechSynthesisVoice[]>(() =>
    typeof window !== "undefined" && "speechSynthesis" in window ? window.speechSynthesis.getVoices() : [],
  );

  useEffect(() => {
    if (typeof window === "undefined" || !("speechSynthesis" in window)) return;
    const synth = window.speechSynthesis;
    const sync = () => {
      const list = [...synth.getVoices()].sort((a, b) => {
        const sa = scoreBrowserVoice(a, a.lang);
        const sb = scoreBrowserVoice(b, b.lang);
        if (sb !== sa) return sb - sa;
        const langCmp = a.lang.localeCompare(b.lang);
        return langCmp !== 0 ? langCmp : a.name.localeCompare(b.name);
      });
      setVoices(list);
    };
    sync();
    synth.addEventListener?.("voiceschanged", sync);
    return () => synth.removeEventListener?.("voiceschanged", sync);
  }, []);

  return voices;
}

import { useCallback, useEffect, useRef, useState } from "react";
import { transcribeAudio } from "../api/audio";
import { useI18n } from "../i18n";
import {
  CUSTOM_WHISPER_PROVIDER,
  pickRecorderMimeType,
  resolveSpeechLang,
  resolveWhisperLang,
  useVoicePrefs,
} from "../lib/voicePrefs";

export type VoiceState = "idle" | "recording" | "transcribing";

interface SpeechRecognitionAlternativeLike {
  transcript: string;
}
interface SpeechRecognitionResultLike {
  readonly isFinal: boolean;
  readonly length: number;
  [index: number]: SpeechRecognitionAlternativeLike;
}
interface SpeechRecognitionEventLike extends Event {
  readonly resultIndex: number;
  readonly results: {
    readonly length: number;
    [index: number]: SpeechRecognitionResultLike;
  };
}
interface SpeechRecognitionErrorEventLike extends Event {
  readonly error: string;
}
interface SpeechRecognitionLike extends EventTarget {
  continuous: boolean;
  interimResults: boolean;
  lang: string;
  onresult: ((e: SpeechRecognitionEventLike) => void) | null;
  onerror: ((e: SpeechRecognitionErrorEventLike) => void) | null;
  onend: (() => void) | null;
  start(): void;
  stop(): void;
  abort(): void;
}
type SpeechRecognitionCtor = new () => SpeechRecognitionLike;

function getSpeechRecognitionCtor(): SpeechRecognitionCtor | null {
  if (typeof window === "undefined") return null;
  const w = window as unknown as {
    SpeechRecognition?: SpeechRecognitionCtor;
    webkitSpeechRecognition?: SpeechRecognitionCtor;
  };
  return w.SpeechRecognition ?? w.webkitSpeechRecognition ?? null;
}

const MAX_DURATION_SEC = 120;
const BAR_COUNT = 12;
const EMPTY_BARS = Array.from({ length: BAR_COUNT }, () => 0.14);

export interface UseVoiceInputOptions {
  /** Called with live interim transcript text while Browser SpeechRecognition is active. */
  onInterim?: (text: string) => void;
  /** Called when dictation finishes with the final transcribed text. */
  onCommit: (text: string, autoSend: boolean) => void;
  /** Called when recording is canceled so any interim draft preview can be reverted. */
  onCancel?: () => void;
  /** Called to surface user-friendly error or limit notifications. */
  onError?: (message: string) => void;
}

export function useVoiceInput({ onInterim, onCommit, onCancel, onError }: UseVoiceInputOptions) {
  const { t, locale } = useI18n();
  const prefs = useVoicePrefs();
  const [state, setState] = useState<VoiceState>("idle");
  const [elapsedSec, setElapsedSec] = useState(0);
  const [levels, setLevels] = useState<number[]>(EMPTY_BARS);

  const stateRef = useRef<VoiceState>("idle");
  const modeRef = useRef<"browser" | "whisper" | null>(null);
  const cancelledRef = useRef(false);
  const recognitionRef = useRef<SpeechRecognitionLike | null>(null);
  const recorderRef = useRef<MediaRecorder | null>(null);
  const chunksRef = useRef<Blob[]>([]);
  const streamRef = useRef<MediaStream | null>(null);
  const audioCtxRef = useRef<AudioContext | null>(null);
  const rafRef = useRef<number>(0);
  const timerRef = useRef<number>(0);
  const abortRef = useRef<AbortController | null>(null);
  const transcriptRef = useRef("");

  const callbacksRef = useRef({ onInterim, onCommit, onCancel, onError });
  callbacksRef.current = { onInterim, onCommit, onCancel, onError };

  const setVoiceState = (next: VoiceState) => {
    stateRef.current = next;
    setState(next);
  };

  const cleanupMedia = useCallback(() => {
    if (rafRef.current) {
      cancelAnimationFrame(rafRef.current);
      rafRef.current = 0;
    }
    if (timerRef.current) {
      window.clearInterval(timerRef.current);
      timerRef.current = 0;
    }
    if (audioCtxRef.current) {
      audioCtxRef.current.close().catch(() => undefined);
      audioCtxRef.current = null;
    }
    if (streamRef.current) {
      for (const track of streamRef.current.getTracks()) track.stop();
      streamRef.current = null;
    }
    setLevels(EMPTY_BARS);
  }, []);

  const startLevelMeter = useCallback((stream: MediaStream) => {
    try {
      const Ctx = window.AudioContext || (window as unknown as { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!Ctx) return;
      const ctx = new Ctx();
      audioCtxRef.current = ctx;
      const src = ctx.createMediaStreamSource(stream);
      const analyser = ctx.createAnalyser();
      analyser.fftSize = 64;
      analyser.smoothingTimeConstant = 0.72;
      src.connect(analyser);
      const data = new Uint8Array(analyser.frequencyBinCount);
      const tick = () => {
        if (stateRef.current !== "recording") return;
        analyser.getByteFrequencyData(data);
        const next: number[] = [];
        const step = Math.max(1, Math.floor(data.length / BAR_COUNT));
        for (let i = 0; i < BAR_COUNT; i++) {
          const val = data[Math.min(data.length - 1, i * step)] / 255;
          next.push(Math.max(0.14, Math.min(1, val * 1.35)));
        }
        setLevels(next);
        rafRef.current = requestAnimationFrame(tick);
      };
      rafRef.current = requestAnimationFrame(tick);
    } catch {
      // Fallback: static subtle bars if AudioContext is blocked.
    }
  }, []);

  const stop = useCallback(() => {
    if (stateRef.current !== "recording") return;
    cancelledRef.current = false;
    if (modeRef.current === "browser") {
      try {
        recognitionRef.current?.stop();
      } catch {
        // ignore
      }
      return;
    }
    if (modeRef.current === "whisper") {
      const rec = recorderRef.current;
      if (rec && rec.state !== "inactive") {
        rec.stop();
      } else {
        cleanupMedia();
        setVoiceState("idle");
      }
    }
  }, [cleanupMedia]);

  const cancel = useCallback(() => {
    cancelledRef.current = true;
    abortRef.current?.abort();
    abortRef.current = null;
    if (recognitionRef.current) {
      try {
        recognitionRef.current.abort();
      } catch {
        // ignore
      }
      recognitionRef.current = null;
    }
    if (recorderRef.current && recorderRef.current.state !== "inactive") {
      try {
        recorderRef.current.stop();
      } catch {
        // ignore
      }
    }
    recorderRef.current = null;
    chunksRef.current = [];
    transcriptRef.current = "";
    cleanupMedia();
    setVoiceState("idle");
    setElapsedSec(0);
    callbacksRef.current.onCancel?.();
  }, [cleanupMedia]);

  const startTimer = useCallback(() => {
    setElapsedSec(0);
    const startedAt = Date.now();
    timerRef.current = window.setInterval(() => {
      const secs = Math.floor((Date.now() - startedAt) / 1000);
      setElapsedSec(secs);
      if (secs >= MAX_DURATION_SEC) {
        callbacksRef.current.onError?.(t("voice.maxDuration"));
        stop();
      }
    }, 500);
  }, [stop, t]);

  const startBrowser = useCallback(async () => {
    const Ctor = getSpeechRecognitionCtor();
    if (!Ctor) {
      callbacksRef.current.onError?.(t("voice.unsupported"));
      return;
    }
    cancelledRef.current = false;
    transcriptRef.current = "";
    modeRef.current = "browser";

    // Optional level meter via getUserMedia; ignore if browser restricts simultaneous mic access.
    if (navigator.mediaDevices?.getUserMedia) {
      navigator.mediaDevices
        .getUserMedia({ audio: true })
        .then((stream) => {
          if (stateRef.current !== "recording") {
            for (const tr of stream.getTracks()) tr.stop();
            return;
          }
          streamRef.current = stream;
          startLevelMeter(stream);
        })
        .catch(() => undefined);
    }

    const rec = new Ctor();
    rec.continuous = true;
    rec.interimResults = true;
    rec.lang = resolveSpeechLang(prefs.language, locale);
    recognitionRef.current = rec;

    let finalText = "";
    rec.onresult = (ev) => {
      let interim = "";
      for (let i = ev.resultIndex; i < ev.results.length; i++) {
        const res = ev.results[i];
        const text = res[0]?.transcript ?? "";
        if (res.isFinal) finalText += text;
        else interim += text;
      }
      const combined = (finalText + interim).trim();
      transcriptRef.current = combined;
      callbacksRef.current.onInterim?.(combined);
    };

    rec.onerror = (ev) => {
      if (cancelledRef.current) return;
      if (ev.error === "not-allowed") {
        callbacksRef.current.onError?.(t("voice.permissionDenied"));
      } else if (ev.error === "network" || ev.error === "service-not-allowed") {
        callbacksRef.current.onError?.(t("voice.networkUnavailable"));
      } else if (ev.error === "no-speech") {
        callbacksRef.current.onError?.(t("voice.noSpeech"));
      } else if (ev.error !== "aborted") {
        callbacksRef.current.onError?.(t("voice.failed", { error: ev.error }));
      }
    };

    rec.onend = () => {
      recognitionRef.current = null;
      cleanupMedia();
      const wasCancelled = cancelledRef.current;
      const result = transcriptRef.current.trim();
      transcriptRef.current = "";
      setVoiceState("idle");
      setElapsedSec(0);
      if (!wasCancelled) {
        if (result) callbacksRef.current.onCommit(result, prefs.autoSend);
        else callbacksRef.current.onCancel?.();
      }
    };

    setVoiceState("recording");
    startTimer();
    try {
      rec.start();
    } catch (err) {
      cleanupMedia();
      setVoiceState("idle");
      callbacksRef.current.onError?.(t("voice.failed", { error: err instanceof Error ? err.message : String(err) }));
    }
  }, [cleanupMedia, locale, prefs.autoSend, prefs.language, startLevelMeter, startTimer, t]);

  const startWhisper = useCallback(async () => {
    if (!navigator.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
      callbacksRef.current.onError?.(t("voice.unsupported"));
      return;
    }
    cancelledRef.current = false;
    modeRef.current = "whisper";
    chunksRef.current = [];

    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch {
      callbacksRef.current.onError?.(t("voice.permissionDenied"));
      return;
    }

    streamRef.current = stream;
    const mimeType = pickRecorderMimeType((m) => MediaRecorder.isTypeSupported(m));
    const recorder = mimeType ? new MediaRecorder(stream, { mimeType }) : new MediaRecorder(stream);
    recorderRef.current = recorder;

    recorder.ondataavailable = (ev) => {
      if (ev.data.size > 0) chunksRef.current.push(ev.data);
    };

    recorder.onstop = async () => {
      recorderRef.current = null;
      const blob = new Blob(chunksRef.current, { type: mimeType || recorder.mimeType || "audio/webm" });
      chunksRef.current = [];
      cleanupMedia();
      if (cancelledRef.current || blob.size === 0) {
        setVoiceState("idle");
        setElapsedSec(0);
        return;
      }

      setVoiceState("transcribing");
      const ctrl = new AbortController();
      abortRef.current = ctrl;
      try {
        const isCustom = prefs.whisperProviderId === CUSTOM_WHISPER_PROVIDER;
        const res = await transcribeAudio(
          blob,
          {
            providerId: !isCustom && prefs.whisperProviderId ? prefs.whisperProviderId : undefined,
            baseUrl: isCustom ? prefs.whisperBaseUrl.trim() || undefined : undefined,
            apiKey: isCustom ? prefs.whisperApiKey.trim() || undefined : undefined,
            model: prefs.whisperModel.trim() || "whisper-1",
            language: resolveWhisperLang(prefs.language) || undefined,
          },
          ctrl.signal,
        );
        if (!cancelledRef.current) {
          if (res.text.trim()) {
            callbacksRef.current.onCommit(res.text.trim(), prefs.autoSend);
          } else {
            callbacksRef.current.onError?.(t("voice.noSpeech"));
          }
        }
      } catch (err) {
        if (!cancelledRef.current) {
          const msg = err instanceof Error ? err.message : String(err);
          callbacksRef.current.onError?.(t("voice.failed", { error: msg }));
        }
      } finally {
        abortRef.current = null;
        setVoiceState("idle");
        setElapsedSec(0);
      }
    };

    setVoiceState("recording");
    startLevelMeter(stream);
    startTimer();
    recorder.start(250);
  }, [
    cleanupMedia,
    prefs.autoSend,
    prefs.language,
    prefs.whisperApiKey,
    prefs.whisperBaseUrl,
    prefs.whisperModel,
    prefs.whisperProviderId,
    startLevelMeter,
    startTimer,
    t,
  ]);

  const start = useCallback(() => {
    if (stateRef.current !== "idle") return;
    const hasBrowser = getSpeechRecognitionCtor() !== null;
    if (prefs.engine === "whisper") {
      void startWhisper();
    } else if (prefs.engine === "browser") {
      void startBrowser();
    } else if (hasBrowser) {
      void startBrowser();
    } else {
      void startWhisper();
    }
  }, [prefs.engine, startBrowser, startWhisper]);

  const toggle = useCallback(() => {
    if (stateRef.current === "idle") start();
    else if (stateRef.current === "recording") stop();
  }, [start, stop]);

  useEffect(() => {
    return () => {
      cancelledRef.current = true;
      abortRef.current?.abort();
      try {
        recognitionRef.current?.abort();
      } catch {
        // ignore
      }
      if (recorderRef.current && recorderRef.current.state !== "inactive") {
        try {
          recorderRef.current.stop();
        } catch {
          // ignore
        }
      }
      cleanupMedia();
    };
  }, [cleanupMedia]);

  const supported =
    getSpeechRecognitionCtor() !== null ||
    (typeof navigator !== "undefined" && Boolean(navigator.mediaDevices?.getUserMedia) && typeof MediaRecorder !== "undefined");

  return { state, elapsedSec, levels, supported, start, stop, cancel, toggle };
}

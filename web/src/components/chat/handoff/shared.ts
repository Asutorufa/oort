import { useCallback, useEffect, useRef, useState } from "react";
import { errorText } from "../../../api";
import type { HandoffBackend, PacketMode } from "../../../api/handoff";
import { element } from "../../../lib/hostBlocks";

/** Protocol names are the same in every language. */
export const BACKEND: Record<HandoffBackend, string> = { native: "Native", acp: "ACP", codex_app_server: "Codex" };

export const backendName = (b: string | undefined) => BACKEND[b as HandoffBackend] ?? b ?? "";

/** The editable part of a packet; the server puts its own wrapper around what is sent. */
export function packetBody(text: string): string {
  const m = /^\s*<(handoff_(?:context|return))\b[^>]*>\n?([\s\S]*?)\n?<\/\1>\s*$/.exec(text);
  return m ? m[2] : text;
}

const DISTILL_CACHE_CAP = 64;
const distillCache = new Map<string, string>();

function readDistillCache(key: string): string | undefined {
  const hit = distillCache.get(key);
  if (hit !== undefined) {
    // Refresh recency for LRU eviction.
    distillCache.delete(key);
    distillCache.set(key, hit);
  }
  return hit;
}

function writeDistillCache(key: string, body: string): void {
  distillCache.delete(key);
  distillCache.set(key, body);
  while (distillCache.size > DISTILL_CACHE_CAP) {
    const oldest = distillCache.keys().next().value;
    if (oldest === undefined) break;
    distillCache.delete(oldest);
  }
}

export interface PacketPreviewBase {
  mode: PacketMode;
  token_budget: number;
  fallback_reason?: string;
}

export interface Writing<P extends PacketPreviewBase> {
  source: PacketMode;
  preview: P | null;
  loading: boolean;
  distilling: boolean;
  canDistill: boolean;
  error: string | null;
  distillError: string | null;
  fallbackReason: string | null;
  text: string;
  edited: boolean;
  setText: (text: string) => void;
  reset: () => void;
  summarize: (refresh?: boolean) => void;
  useFast: () => void;
}

/**
 * A brief being prepared: loads the zero-token `fast` draft on open (restoring any cached AI
 * summary for the same session state) and only calls the model when the user clicks summarize.
 */
export function usePacket<P extends PacketPreviewBase>(
  load: (mode: PacketMode, refresh?: boolean) => Promise<P>,
  textOf: (preview: P) => string,
  opts: { cacheKey: string; canDistill: boolean; ready?: boolean },
): Writing<P> {
  const { cacheKey, canDistill, ready = true } = opts;
  const cachedInit = canDistill ? readDistillCache(cacheKey) : undefined;
  const [fastPreview, setFastPreview] = useState<P | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [distilledBody, setDistilledBody] = useState<string | undefined>(cachedInit);
  const [source, setSource] = useState<PacketMode>(cachedInit ? "distilled" : "fast");
  const [distilling, setDistilling] = useState(false);
  const [distillError, setDistillError] = useState<string | null>(null);
  const [fallbackReason, setFallbackReason] = useState<string | null>(null);
  const [editedText, setEditedText] = useState<string | undefined>(undefined);

  const loadedFast = useRef(false);
  const mounted = useRef(true);
  const fns = useRef({ load, textOf });
  fns.current = { load, textOf };

  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  useEffect(() => {
    if (!ready || loadedFast.current) return;
    loadedFast.current = true;
    fns.current
      .load("fast")
      .then((preview) => {
        if (!mounted.current) return;
        setFastPreview(preview);
      })
      .catch((e) => {
        loadedFast.current = false;
        if (!mounted.current) return;
        setLoadError(errorText(e));
      });
  }, [ready]);

  const summarize = useCallback(
    (refresh = false) => {
      if (!canDistill || !ready || distilling) return;
      if (!refresh && distilledBody !== undefined && source === "fast") {
        setSource("distilled");
        setEditedText(undefined);
        setDistillError(null);
        setFallbackReason(null);
        return;
      }
      setDistilling(true);
      setDistillError(null);
      setFallbackReason(null);
      fns.current
        .load("distilled", refresh)
        .then((res) => {
          if (res.mode === "distilled") {
            const body = packetBody(fns.current.textOf(res));
            writeDistillCache(cacheKey, body);
            if (!mounted.current) return;
            setDistilledBody(body);
            setSource("distilled");
            setEditedText(undefined);
            setFallbackReason(null);
          } else if (mounted.current) {
            setFallbackReason(res.fallback_reason ?? null);
          }
        })
        .catch((e) => {
          if (!mounted.current) return;
          setDistillError(errorText(e));
        })
        .finally(() => {
          if (mounted.current) setDistilling(false);
        });
    },
    [cacheKey, canDistill, distilling, distilledBody, ready, source],
  );

  const useFast = useCallback(() => {
    setSource("fast");
    setEditedText(undefined);
    setDistillError(null);
  }, []);

  const fastBody = fastPreview ? packetBody(textOf(fastPreview)) : "";
  const baseText = source === "distilled" && distilledBody !== undefined ? distilledBody : fastBody;
  const setText = useCallback((text: string) => setEditedText(text), []);
  const reset = useCallback(() => setEditedText(undefined), []);

  return {
    source,
    preview: fastPreview,
    loading: !fastPreview && !loadError,
    distilling,
    canDistill,
    error: loadError,
    distillError,
    fallbackReason,
    text: editedText ?? baseText,
    edited: editedText !== undefined && editedText !== baseText,
    setText,
    reset,
    summarize,
    useFast,
  };
}

/** Paths listed in a packet's `<changes>`: "- modified src/a.rs (+1 -2)" lines. */
export function changedFiles(body: string): string[] {
  const changes = element(body, "changes")?.text ?? "";
  return [...changes.matchAll(/^- (?!…)\S+ (.+?)(?: \(\+\d+ -\d+\))?$/gm)].map((m) => m[1]);
}

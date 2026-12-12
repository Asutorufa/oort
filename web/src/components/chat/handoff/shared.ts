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

interface Writing<P> {
  mode: PacketMode;
  setMode: (mode: PacketMode) => void;
  preview: P | null;
  loading: boolean;
  error: string | null;
  text: string;
  edited: boolean;
  setText: (text: string) => void;
  reset: () => void;
}

/**
 * A brief being prepared: each mode is asked for once (the distilled one costs a model call), and
 * what the user typed is kept per mode.
 */
export function usePacket<P>(load: (mode: PacketMode) => Promise<P>, textOf: (preview: P) => string, ready = true): Writing<P> {
  const [mode, setMode] = useState<PacketMode>("distilled");
  const [got, setGot] = useState<Partial<Record<PacketMode, { preview?: P; error?: string; text?: string }>>>({});
  const asked = useRef(new Set<PacketMode>());
  const fns = useRef({ load, textOf });
  fns.current = { load, textOf };
  useEffect(() => {
    if (!ready || asked.current.has(mode)) return;
    asked.current.add(mode);
    fns.current
      .load(mode)
      .then((preview) => setGot((g) => ({ ...g, [mode]: { preview } })))
      .catch((e) => {
        // Choosing the mode again retries.
        asked.current.delete(mode);
        setGot((g) => ({ ...g, [mode]: { error: errorText(e) } }));
      });
  }, [mode, ready]);
  const cur = got[mode];
  const original = cur?.preview ? packetBody(textOf(cur.preview)) : "";
  const setText = useCallback((text: string | undefined) => setGot((g) => ({ ...g, [mode]: { ...g[mode], text } })), [mode]);
  return {
    mode,
    setMode,
    preview: cur?.preview ?? null,
    loading: !cur,
    error: cur?.error ?? null,
    text: cur?.text ?? original,
    edited: cur?.text !== undefined && cur.text !== original,
    setText,
    reset: () => setText(undefined),
  };
}

/** Paths listed in a packet's `<changes>`: "- modified src/a.rs (+1 -2)" lines. */
export function changedFiles(body: string): string[] {
  const changes = element(body, "changes")?.text ?? "";
  return [...changes.matchAll(/^- (?!…)\S+ (.+?)(?: \(\+\d+ -\d+\))?$/gm)].map((m) => m[1]);
}

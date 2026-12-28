/**
 * What the app and a chat scene (#309) tell each other with `postMessage`. A scene learns where
 * things are, the colors and what the pointer does, never anything of the conversation. All
 * coordinates are CSS pixels from the top left of the stage, all speeds pixels per second.
 */

import type { Cast } from "./cast";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export type ToScene =
  | {
      type: "layout";
      stage: { w: number; h: number };
      /** The composer. It starts at the bars above it, when there are some. */
      dock: Rect & { radius: number };
      theme: { mode: "light" | "dark"; accent: string; bgCanvas: string; bgElevated: string };
      lang: string;
      /** Only to a bot's own scene. */
      bot?: Cast;
    }
  | { type: "pointer"; x: number; y: number; vx: number; vy: number; down: boolean }
  | { type: "hotspot_click"; id: string; x: number; y: number }
  | { type: "event"; kind: "message_sent" | "turn_done" }
  | { type: "pause"; paused: boolean };

/** A place a scene can be clicked at; the app puts a button there. */
export interface Hotspot extends Rect {
  id: string;
  label: string;
  cursor: "pointer" | "grab";
}

/** Few and small, so that a scene cannot cover the chat with them. */
export const MAX_HOTSPOTS = 4;
export const MAX_HOTSPOT_SIDE = 96;
const MAX_LABEL = 80;

const finite = (v: unknown): v is number => typeof v === "number" && Number.isFinite(v);

/** The usable ones of what a scene asked for, cut to the limits and to the stage. */
export function checkHotspots(items: unknown, stage: { w: number; h: number }): Hotspot[] {
  if (!Array.isArray(items)) return [];
  const out: Hotspot[] = [];
  for (const item of items.slice(0, MAX_HOTSPOTS) as unknown[]) {
    if (typeof item !== "object" || item === null) continue;
    const { id, x, y, w, h, label, cursor } = item as Record<string, unknown>;
    if (typeof id !== "string" || !id || out.some((o) => o.id === id)) continue;
    // A button without a name says nothing to a screen reader.
    if (typeof label !== "string" || !label.trim()) continue;
    if (!finite(x) || !finite(y) || !finite(w) || !finite(h)) continue;
    const left = Math.max(0, x);
    const top = Math.max(0, y);
    const width = Math.min(x + w, stage.w, left + MAX_HOTSPOT_SIDE) - left;
    const height = Math.min(y + h, stage.h, top + MAX_HOTSPOT_SIDE) - top;
    if (width <= 0 || height <= 0) continue;
    out.push({ id, x: left, y: top, w: width, h: height, label: label.trim().slice(0, MAX_LABEL), cursor: cursor === "grab" ? "grab" : "pointer" });
  }
  return out;
}

export interface PointerAt {
  x: number;
  y: number;
  /** `event.timeStamp`, in milliseconds. */
  time: number;
}

/** Longer without a move, and the pointer had stopped. */
const STOPPED_MS = 120;

/** How fast the pointer went from `last` to `at`. */
export function velocity(last: PointerAt | null, at: PointerAt): { vx: number; vy: number } {
  const ms = last ? at.time - last.time : 0;
  if (!last || ms <= 0 || ms > STOPPED_MS) return { vx: 0, vy: 0 };
  return { vx: ((at.x - last.x) / ms) * 1000, vy: ((at.y - last.y) / ms) * 1000 };
}

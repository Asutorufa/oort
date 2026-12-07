import type { ReactNode } from "react";
import type { KeyCombo } from "../../lib/shortcuts";
import { useStickerExcerpt } from "../stickers/store";

export type SubMenu = null | "models" | "presets" | "workspaces";
export type PrefixMode = "all" | "actions" | "search" | "workspaces";

export interface PaletteItem {
  id: string;
  section: string;
  label: string;
  sublabel?: string;
  snippet?: string;
  searchQuery?: string;
  badge?: string;
  meta?: string;
  icon: ReactNode;
  combo?: KeyCombo;
  hasSubmenu?: boolean;
  checked?: boolean;
  starred?: boolean;
  keywords?: string;
  onSelect: () => void | Promise<void>;
}

/** Lightweight fuzzy score: higher is better, `null` means no match. */
export function fuzzyScore(text: string, query: string): number | null {
  const q = query.trim().toLowerCase();
  if (!q) return 0;
  const hay = text.toLowerCase();
  if (hay === q) return 1000;
  if (hay.startsWith(q)) return 800 - hay.length * 0.01;
  const idx = hay.indexOf(q);
  if (idx >= 0) {
    const wordStart = idx === 0 || /[\s/_.-]/.test(hay[idx - 1]);
    return (wordStart ? 600 : 400) - idx * 0.5;
  }
  let qi = 0;
  let score = 100;
  let prev = -1;
  for (let i = 0; i < hay.length && qi < q.length; i++) {
    if (hay[i] === q[qi]) {
      if (prev >= 0) score -= (i - prev - 1) * 1.5;
      if (i === 0 || /[\s/_.-]/.test(hay[i - 1])) score += 8;
      prev = i;
      qi++;
    }
  }
  return qi === q.length ? Math.max(1, score) : null;
}

/** Highlights query terms inside an FTS5 search snippet without raw HTML injection. */
export function HighlightedSnippet({ text: raw, query }: { text: string; query: string }) {
  const text = useStickerExcerpt()(raw);
  const terms = query
    .trim()
    .split(/\s+/)
    .filter((w) => w.length >= 2)
    .map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (terms.length === 0) return <>{text}</>;
  const re = new RegExp(`(${terms.join("|")})`, "gi");
  const parts = text.split(re);
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? (
          <mark key={i} className="cmdk-mark">
            {part}
          </mark>
        ) : (
          <span key={i}>{part}</span>
        ),
      )}
    </>
  );
}

export const MODE_PREFIX: Record<PrefixMode, string> = {
  all: "",
  actions: ">",
  search: "/",
  workspaces: "@",
};
export const MODE_CYCLE: PrefixMode[] = ["all", "actions", "search", "workspaces"];


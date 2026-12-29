/** Named Bots (#256): presets shown as named assistants. Pure, so `node --test` can run it. */

export interface BotLike {
  id: string;
  name: string;
  is_bot?: boolean;
  display_name?: string | null;
  sort_order?: number;
}

export const botName = (p: BotLike) => p.display_name?.trim() || p.name;

/** The roster: bots only, by their order, then name. */
export function sortBots<T extends BotLike>(list: readonly T[]): T[] {
  return list.filter((p) => p.is_bot).sort((a, b) => (a.sort_order ?? 0) - (b.sort_order ?? 0) || botName(a).localeCompare(botName(b)));
}

/** Where a new bot goes: after every other one. */
export const nextSortOrder = (list: readonly BotLike[]) => list.reduce((m, p) => (p.is_bot ? Math.max(m, (p.sort_order ?? 0) + 1) : m), 0);

/** A preset `name` (unique, technical) for a bot made from a template or a display name. */
export function uniqueName(base: string, taken: readonly string[]): string {
  const slug =
    base
      .normalize("NFKD")
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "") || "bot";
  if (!taken.includes(slug)) return slug;
  for (let i = 2; ; i++) if (!taken.includes(`${slug}-${i}`)) return `${slug}-${i}`;
}

/** The first letter shown when a bot has no avatar. */
export const initial = (p: BotLike) => [...botName(p).trim()][0]?.toUpperCase() ?? "?";

/** Dispatched on `window` with a preset id: the new-chat screen switches to that bot. */
export const START_WITH_BOT = "oort:start-with-bot";

/** Dispatched on `window`: the new-chat screen drops its bot and offers `self_config` (save_bot). */
export const DESIGN_BOT = "oort:design-bot";

// Everyday picks the first bot for a new chat; designing a bot in chat asks it not to, once.
let skipAutoBot = false;
export const skipAutoBotOnce = () => {
  skipAutoBot = true;
};
/** True once after `skipAutoBotOnce`. */
export function takeSkipAutoBot(): boolean {
  const skip = skipAutoBot;
  skipAutoBot = false;
  return skip;
}

/**
 * Moves one bot to `to` (0 = first, the default bot) and gives the roster consecutive orders.
 * Returns only the bots whose `sort_order` changes, so a move writes as few presets as it can.
 */
export function reorder<T extends BotLike>(bots: readonly T[], id: string, to: number): { id: string; sort_order: number }[] {
  const list = [...bots];
  const from = list.findIndex((b) => b.id === id);
  if (from < 0) return [];
  const [moved] = list.splice(from, 1);
  list.splice(Math.max(0, Math.min(to, list.length)), 0, moved);
  return list.flatMap((b, i) => ((b.sort_order ?? 0) === i ? [] : [{ id: b.id, sort_order: i }]));
}

/** Tone presets of the Bot editor; the chosen one is the first line of the instructions. */
export const TONES = ["warm", "playful", "professional"] as const;
export type Tone = (typeof TONES)[number];
const TONE_LINES: Record<Tone, string> = {
  warm: "Tone: warm and concise.",
  playful: "Tone: playful and upbeat.",
  professional: "Tone: calm and professional.",
};

export function toneOf(prompt: string): Tone | null {
  const first = prompt.split("\n", 1)[0].trim();
  return TONES.find((t) => TONE_LINES[t] === first) ?? null;
}

/** Sets (or clears) the tone line, keeping the rest of the instructions. */
export function withTone(prompt: string, tone: Tone | null): string {
  const rest = toneOf(prompt) ? prompt.split("\n").slice(1).join("\n").replace(/^\n+/, "") : prompt;
  if (!tone) return rest;
  return rest.trim() ? `${TONE_LINES[tone]}\n${rest}` : TONE_LINES[tone];
}

/** Builtin tool groups a bot can be given in the Bot editor (`workspace` asks for its folders). */
export const BOT_GROUPS = ["memory", "utilities", "core_ux", "subagent", "workspace"] as const;

/** Exactly one primary folder: the first one marked, else the first. */
export function withPrimary<T extends { is_primary: boolean }>(list: T[]): T[] {
  const at = Math.max(0, list.findIndex((f) => f.is_primary));
  return list.map((f, i) => ({ ...f, is_primary: i === at }));
}

/** A bot's folders: `workspace_roots`, else its single `workspace_root` as the primary one. */
export function botFolders(p: { workspace_root: string | null; workspace_roots?: { path: string; alias?: string; is_primary: boolean; read_only: boolean }[] }) {
  if (p.workspace_roots?.length) return p.workspace_roots;
  return p.workspace_root ? [{ path: p.workspace_root, is_primary: true, read_only: false }] : [];
}

/** Built-in Oort mascot sticker pack and default avatar URL. */
export const MASCOT_PACK_ID = "oort-mascot";
export const mascotAvatarUrl = (id: string) => `/api/stickers/${MASCOT_PACK_ID}/${id}/file`;
export const DEFAULT_MASCOT_AVATAR = mascotAvatarUrl("idle");

/** Built-in starter templates (#256); names and bios are localized, instructions ask for the user's language. */
export interface BotTemplate {
  id: "steward" | "research" | "travel" | "writer";
  emoji: string;
  avatar?: { kind: "image"; ref: string };
  groups: string[];
  memory_scope: "global" | "bot_only" | "custom";
  prompt: string;
}

export const BOT_TEMPLATES: readonly BotTemplate[] = [
  {
    id: "steward",
    emoji: "🌿",
    avatar: { kind: "image", ref: DEFAULT_MASCOT_AVATAR },
    groups: ["memory", "utilities", "core_ux"],
    memory_scope: "global",
    prompt:
      "Help me run my day calmly: summarize what matters, keep track of plans and preferences, and suggest the next small step. Remember useful personal details in memory. Always ask before sending, posting or changing anything. Reply in the language I write in.",
  },
  {
    id: "research",
    emoji: "🔎",
    groups: ["memory", "utilities", "core_ux"],
    memory_scope: "custom",
    prompt:
      "You are a careful research assistant. Read sources before answering, compare them, cite where facts come from, and say plainly when something is uncertain. Save reading notes to memory when asked. Reply in the language I write in.",
  },
  {
    id: "travel",
    emoji: "✈️",
    groups: ["memory", "utilities", "core_ux"],
    memory_scope: "custom",
    prompt:
      "Plan trips and errands with me: itineraries, packing lists, bookings to remember and local tips. Keep confirmed plans in memory and double-check dates and times. Reply in the language I write in.",
  },
  {
    id: "writer",
    emoji: "✍️",
    groups: ["memory", "core_ux"],
    memory_scope: "bot_only",
    prompt:
      "Be my daily writing companion: offer a short journal prompt when I ask, help polish drafts while keeping my voice, and keep my writing notes private to you. Reply in the language I write in.",
  },
];

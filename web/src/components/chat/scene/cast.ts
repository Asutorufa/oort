import type { BotLike } from "../../../lib/bots";

/** What a bot's own scene is told about the bot (`layout.bot`). */
export interface Cast {
  name: string;
  /** An emoji or a letter, for when there is no `image`. */
  face: string;
  image?: ImageBitmap;
  /** Always the same for a bot. */
  seed: number;
}

/** The built-in avatar icons (`AVATAR_ICONS`) as emoji: a scene draws text and pictures. */
const ICON_FACES: Record<string, string> = { spark: "✨", bot: "🤖", sun: "☀️", globe: "🌐", brain: "🧠", star: "⭐", mail: "✉️", calendar: "📅", notebook: "📓" };

export type CastBot = BotLike & { avatar_kind?: string | null; avatar_ref?: string | null };

export function castOf(bot: CastBot): Cast {
  const ref = bot.avatar_ref?.trim();
  const name = bot.display_name?.trim() || bot.name;
  const face = (ref && (bot.avatar_kind === "emoji" ? ref : bot.avatar_kind === "icon" ? ICON_FACES[ref] : null)) || ([...name][0]?.toUpperCase() ?? "?");
  // FNV-1a
  let seed = 0x811c9dc5;
  for (const c of bot.id) seed = Math.imul(seed ^ c.charCodeAt(0), 0x01000193) >>> 0;
  return { name, face, seed };
}

const SIZE = 96;

/** The avatar's picture. Null when it has none, or it cannot be read, as from most other sites. */
export async function castImage(bot: CastBot): Promise<ImageBitmap | null> {
  const ref = bot.avatar_kind === "image" ? bot.avatar_ref?.trim() : null;
  if (!ref) return null;
  try {
    const answer = await fetch(ref);
    if (!answer.ok) return null;
    const whole = await createImageBitmap(await answer.blob());
    // The middle square, as the avatar shows it.
    const side = Math.min(whole.width, whole.height);
    return await createImageBitmap(whole, (whole.width - side) / 2, (whole.height - side) / 2, side, side, { resizeWidth: SIZE, resizeHeight: SIZE, resizeQuality: "high" });
  } catch {
    return null;
  }
}

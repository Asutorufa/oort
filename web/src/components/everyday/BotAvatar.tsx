import { useState } from "react";
import type { Preset } from "../../api/types";
import { CalendarIcon, MailIcon, NotebookIcon } from "../../brand/AppIcons";
import { BotIcon, BrainIcon, GlobeIcon, SparkIcon, StarIcon, SunIcon } from "../../brand/Icons";
import { initial } from "../../lib/bots";

/** Built-in avatar icons a bot can pick (`avatar_kind: "icon"`). */
export const AVATAR_ICONS = {
  spark: SparkIcon,
  bot: BotIcon,
  sun: SunIcon,
  globe: GlobeIcon,
  brain: BrainIcon,
  star: StarIcon,
  mail: MailIcon,
  calendar: CalendarIcon,
  notebook: NotebookIcon,
} as const;
export type AvatarIcon = keyof typeof AVATAR_ICONS;

type AvatarBot = Pick<Preset, "id" | "name" | "display_name" | "avatar_kind" | "avatar_ref">;

/** A bot's round avatar: its emoji, icon or image, else its initial. */
export function BotAvatar({ bot, size = 32 }: { bot: AvatarBot; size?: number }) {
  const ref = bot.avatar_ref?.trim();
  const style = { width: size, height: size, fontSize: Math.round(size * 0.5) };
  // A picture that fails to load shows the initial instead of a broken image; a new picture tries again.
  const [failed, setFailed] = useState<string | null>(null);
  if (bot.avatar_kind === "image" && ref && failed !== ref) {
    return <img className="bot-avatar img" src={ref} alt="" style={style} onError={() => setFailed(ref)} />;
  }
  if (bot.avatar_kind === "icon" && ref && ref in AVATAR_ICONS) {
    const Icon = AVATAR_ICONS[ref as AvatarIcon];
    return (
      <span className="bot-avatar" style={style} aria-hidden="true">
        <Icon size={Math.round(size * 0.52)} />
      </span>
    );
  }
  return (
    <span className="bot-avatar" style={style} aria-hidden="true">
      {bot.avatar_kind === "emoji" && ref ? ref : initial(bot)}
    </span>
  );
}

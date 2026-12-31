import { motion } from "motion/react";
import { useState } from "react";
import type { Preset } from "../../api/types";
import { ArrowDownIcon, ArrowUpIcon, StarIcon } from "../../brand/Icons";
import { BotAvatar } from "../../components/everyday/BotAvatar";
import { BotFigure, hasPack } from "../../components/everyday/BotFigure";
import { ShareBundleButton } from "../../components/share/ShareButtons";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { botFolders, botName } from "../../lib/bots";
import { enter, spring, tap } from "../../lib/motion";
import type { RosterData } from "./BotRosterView";
import { chatWith } from "./chatWith";

/**
 * One bot on the roster: face, bio, what it may use, chat and edit. The first card is the default
 * bot (new chats start with it); every card can move up, down or to the front. `layout` lets the
 * cards glide into their new places when the order changes.
 */
export function BotCard({
  bot,
  data,
  index,
  count,
  moving,
  onMove,
}: {
  bot: Preset;
  data: RosterData;
  index: number;
  count: number;
  moving: boolean;
  onMove: (to: number) => void;
}) {
  const t = useT();
  const name = botName(bot);
  // `null` until the first time: a roster at rest asks for no pack.
  const [hovered, setHovered] = useState<boolean | null>(null);
  const primary = index === 0;
  const apps = (bot.allowed_mcp_servers ?? bot.mcp_server_ids).map((sid) => data.servers.find((s) => s.id === sid)?.name).filter(Boolean);
  const channel = data.channels.find((c) => c.chat_policy.default_preset_id === bot.id);
  // A bot with file access: its folder's name, or how many it has.
  const folders = (bot.allowed_tools ?? bot.builtin_groups).includes("workspace") ? botFolders(bot) : [];
  const folderChip =
    folders.length === 1 ? `📁 ${folders[0].path.split(/[\\/]/).filter(Boolean).pop() ?? folders[0].path}` : folders.length > 1 ? `📁 ${t("bots.chipFolders", { n: folders.length })}` : null;
  const chips = [
    apps.length > 0 ? apps.join(" + ") : t("bots.chip.noApps"),
    folderChip,
    t(`bots.memory.${bot.memory_scope ?? "global"}.short` as Key),
    bot.sticker_packs?.length === 0 ? t("bots.chip.noStickers") : null,
  ].filter(Boolean) as string[];
  return (
    <motion.article className={`bot-card ${primary ? "default" : ""}`} layout="position" variants={enter} exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.12 } }} transition={{ layout: spring }} onPointerEnter={(e) => e.pointerType === "mouse" && setHovered(true)} onPointerLeave={() => setHovered((h) => h && false)}>
      <div className="bot-card-top">
        {hovered != null && hasPack(bot) ? <BotFigure bot={bot} clip={hovered ? "idle" : null} size={44} round /> : <BotAvatar bot={bot} size={44} />}
        <div className="bot-card-text">
          <b>{name}</b>
          {bot.bio && <p>{bot.bio}</p>}
        </div>
        {bot.pending_review ? (
          <span className="pill warn">{t("bots.review.pill")}</span>
        ) : primary ? (
          <span className="pill accent" title={t("bots.defaultHint")}>
            <StarIcon size={11} filled />
            {t("bots.default")}
          </span>
        ) : (
          channel && <span className="pill accent">{channel.kind === "telegram" ? "Telegram" : channel.name}</span>
        )}
      </div>
      <div className="bot-chips">
        {chips.map((c) => (
          <span key={c} className="pill">
            {c}
          </span>
        ))}
        {primary && channel && <span className="pill accent">{channel.kind === "telegram" ? "Telegram" : channel.name}</span>}
      </div>
      <div className="bot-card-actions">
        <motion.button type="button" className={`btn grow ${primary ? "primary" : ""}`} whileTap={tap} onClick={() => chatWith(bot)}>
          {t("bots.chatWith", { name })}
        </motion.button>
        <motion.button type="button" className="btn" whileTap={tap} onClick={() => navigate("bots", bot.id)}>
          {t(bot.pending_review ? "bots.review.open" : "bots.edit")}
        </motion.button>
        <ShareBundleButton kind="bot" id={bot.id} name={name} className="btn icon" iconOnly />
      </div>
      {count > 1 && (
        <div className="bot-order" role="group" aria-label={name}>
          {!primary && (
            <motion.button type="button" className="btn ghost small" whileTap={tap} disabled={moving} onClick={() => onMove(0)}>
              <StarIcon size={12} />
              {t("bots.makeDefault")}
            </motion.button>
          )}
          <span className="grow" />
          <motion.button type="button" className="btn ghost icon" whileTap={tap} disabled={moving || index === 0} title={t("bots.moveUp")} aria-label={t("bots.moveUp")} onClick={() => onMove(index - 1)}>
            <ArrowUpIcon size={14} />
          </motion.button>
          <motion.button type="button" className="btn ghost icon" whileTap={tap} disabled={moving || index === count - 1} title={t("bots.moveDown")} aria-label={t("bots.moveDown")} onClick={() => onMove(index + 1)}>
            <ArrowDownIcon size={14} />
          </motion.button>
        </div>
      )}
    </motion.article>
  );
}

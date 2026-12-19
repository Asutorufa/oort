import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, mcpServers, presets, providers } from "../../api";
import { channels as channelsApi, type Channel } from "../../api/notifications";
import type { McpServer, Preset, Provider } from "../../api/types";
import { MenuIcon, PlusIcon, Spinner } from "../../brand/Icons";
import { ErrorBar } from "../../components/common";
import { BotAvatar } from "../../components/everyday/BotAvatar";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { BOT_TEMPLATES, botName, nextSortOrder, sortBots, START_WITH_BOT, uniqueName, type BotTemplate } from "../../lib/bots";
import { updateChatDefaults } from "../../lib/chatDefaults";
import { enter, page, spring, stagger, tap } from "../../lib/motion";
import { BotEditor } from "./BotEditor";

/** Starts a new conversation with the bot (the new-chat screen picks it up). */
export function chatWith(bot: Preset) {
  updateChatDefaults({ presetId: bot.id });
  window.dispatchEvent(new CustomEvent(START_WITH_BOT, { detail: bot.id }));
  navigate("chat", "new");
}

export interface RosterData {
  all: Preset[];
  servers: McpServer[];
  providers: Provider[];
  channels: Channel[];
}

/**
 * My Bots (#256): Named Bots shown like contacts, one-click starter templates, and the editor
 * (`#/bots/<id>`, `#/bots/new`). A bot is a preset with `is_bot`, so Workbench presets and
 * schedules can use it too.
 */
export function BotRosterView({ id, onOpenMenu }: { id: string | null; onOpenMenu?: () => void }) {
  const t = useT();
  const [data, setData] = useState<RosterData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);

  const reload = useCallback(async () => {
    const [all, servers, provs, chans] = await Promise.all([presets.list(), mcpServers.list(), providers.list(), channelsApi.list().catch(() => [] as Channel[])]);
    setData({ all, servers, providers: provs, channels: chans });
  }, []);
  useEffect(() => {
    reload().catch((e) => setError(errorText(e)));
  }, [reload]);

  const bots = useMemo(() => sortBots(data?.all ?? []), [data]);
  const reduced = useReducedMotion() ?? false;
  // Cards animate in once: later reloads (a template added, a bot saved) leave them in place.
  const shown = useRef(false);
  useEffect(() => {
    if (data) shown.current = true;
  }, [data]);
  const cardsIn = !reduced && !shown.current ? "hidden" : false;
  const provider = data?.providers.find((p) => p.is_enabled);

  const addTemplate = async (tpl: BotTemplate) => {
    if (!data) return;
    if (!provider) return setError(t("bots.needProvider"));
    setAdding(tpl.id);
    setError(null);
    try {
      const display = t(`bots.tpl.${tpl.id}.name` as Key);
      await presets.create({
        name: uniqueName(tpl.id, data.all.map((p) => p.name)),
        provider_id: provider.id,
        system_prompt: tpl.prompt,
        builtin_groups: tpl.groups,
        approval_policy: "auto_readonly",
        is_bot: true,
        display_name: display,
        bio: t(`bots.tpl.${tpl.id}.bio` as Key),
        avatar_kind: "emoji",
        avatar_ref: tpl.emoji,
        memory_scope: tpl.memory_scope,
        allowed_tools: tpl.groups,
        allowed_mcp_servers: [],
        mcp_server_ids: [],
        sort_order: nextSortOrder(data.all),
      });
      await reload();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setAdding(null);
    }
  };

  const editing = id === "new" ? null : bots.find((b) => b.id === id);
  const unknown = Boolean(data && id && id !== "new" && !editing);
  // A link to a bot that is gone opens the list instead.
  useEffect(() => {
    if (unknown) navigate("bots");
  }, [unknown]);
  const inEditor = Boolean(data && id && (id === "new" || editing));

  const header = (
    <header className="chat-top">
      <div className="chat-top-left">
        {onOpenMenu && (
          <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")}>
            <MenuIcon size={17} />
          </button>
        )}
      </div>
    </header>
  );

  return (
    <motion.div className="main-view bots-view" variants={page} initial={reduced ? false : "hidden"} animate="shown" exit="exit">
      {header}
      <AnimatePresence mode="wait" initial={false}>
        {!data || (id && !inEditor) ? (
          <motion.div key="loading" className="ev-page" variants={page} initial="hidden" animate="shown" exit="exit">
            {error ? <ErrorBar error={error} onDismiss={() => setError(null)} /> : <p className="ev-empty">{t("common.loading")}</p>}
          </motion.div>
        ) : inEditor ? (
          <motion.div key={`edit:${id}`} className="bots-page" variants={page} initial="hidden" animate="shown" exit="exit">
            <BotEditor
              bot={editing ?? null}
              data={data}
              onSaved={async (saved) => {
                await reload();
                navigate("bots", saved?.id ?? null);
              }}
              onClose={() => navigate("bots")}
            />
          </motion.div>
        ) : (
          <motion.div key="list" className="ev-page" variants={page} initial="hidden" animate="shown" exit="exit">
        <div className="ev-page-head">
          <div>
            <h1>{t("bots.title")}</h1>
            <p>{t("bots.subtitle")}</p>
          </div>
          <motion.button type="button" className="btn primary" whileTap={tap} onClick={() => navigate("bots", "new")}>
            <PlusIcon size={14} />
            {t("bots.new")}
          </motion.button>
        </div>
        <ErrorBar error={error} onDismiss={() => setError(null)} />

        {bots.length === 0 && <p className="ev-empty">{t("bots.empty")}</p>}
        <motion.section className="bots-grid" variants={stagger} initial={cardsIn} animate="shown">
          <AnimatePresence initial={false}>
            {bots.map((b, i) => (
              <BotCard key={b.id} bot={b} data={data} primary={i === 0} />
            ))}
          </AnimatePresence>
        </motion.section>

        <section className="bots-templates">
          <div className="bots-templates-head">
            <h4>{t("bots.templates")}</h4>
            <span className="muted">{t("bots.templatesLangs")}</span>
          </div>
          <motion.div className="bots-templates-grid" variants={stagger} initial={cardsIn} animate="shown">
            {BOT_TEMPLATES.map((tpl) => (
              <motion.article key={tpl.id} className="bot-template" variants={enter}>
                <span className="bot-template-emoji" aria-hidden="true">
                  {tpl.emoji}
                </span>
                <b>{t(`bots.tpl.${tpl.id}.name` as Key)}</b>
                <p>{t(`bots.tpl.${tpl.id}.bio` as Key)}</p>
                <motion.button type="button" className="btn small" whileTap={tap} disabled={adding !== null} onClick={() => void addTemplate(tpl)}>
                  {adding === tpl.id && <Spinner size={12} />}
                  {t(adding === tpl.id ? "bots.adding" : "bots.addTemplate")}
                </motion.button>
              </motion.article>
            ))}
          </motion.div>
        </section>
          </motion.div>
        )}
      </AnimatePresence>
    </motion.div>
  );
}

function BotCard({ bot, data, primary }: { bot: Preset; data: RosterData; primary: boolean }) {
  const t = useT();
  const name = botName(bot);
  const apps = (bot.allowed_mcp_servers ?? bot.mcp_server_ids).map((sid) => data?.servers.find((s) => s.id === sid)?.name).filter(Boolean);
  const channel = data?.channels.find((c) => c.chat_policy.default_preset_id === bot.id);
  const chips = [
    apps.length > 0 ? apps.join(" + ") : t("bots.chip.noApps"),
    t(`bots.memory.${bot.memory_scope ?? "global"}.short` as Key),
    bot.sticker_packs?.length === 0 ? t("bots.chip.noStickers") : null,
  ].filter(Boolean) as string[];
  return (
    <motion.article className="bot-card" layout="position" variants={enter} exit={{ opacity: 0, scale: 0.98, transition: { duration: 0.12 } }} transition={{ layout: spring }}>
      <div className="bot-card-top">
        <BotAvatar bot={bot} size={44} />
        <div className="bot-card-text">
          <b>{name}</b>
          {bot.bio && <p>{bot.bio}</p>}
        </div>
        {bot.pending_review ? (
          <span className="pill warn">{t("bots.review.pill")}</span>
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
      </div>
      <div className="bot-card-actions">
        <motion.button type="button" className={`btn grow ${primary ? "primary" : ""}`} whileTap={tap} onClick={() => chatWith(bot)}>
          {t("bots.chatWith", { name })}
        </motion.button>
        <motion.button type="button" className="btn" whileTap={tap} onClick={() => navigate("bots", bot.id)}>
          {t(bot.pending_review ? "bots.review.open" : "bots.edit")}
        </motion.button>
      </div>
    </motion.article>
  );
}

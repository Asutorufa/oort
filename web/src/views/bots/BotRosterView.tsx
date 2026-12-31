import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, mcpServers, presets, providers } from "../../api";
import { channels as channelsApi, type Channel } from "../../api/notifications";
import type { McpServer, Preset, Provider } from "../../api/types";
import { MenuIcon, PlusIcon, SparkIcon, Spinner } from "../../brand/Icons";
import { ErrorBar } from "../../components/common";
import { BotAvatar } from "../../components/everyday/BotAvatar";
import { onImported } from "../../components/share/events";
import { ImportShareButton } from "../../components/share/ShareButtons";
import { href, navigate } from "../../hooks/useHashRoute";
import { usePaneSlide } from "../../hooks/usePaneSlide";
import { useT, type Key } from "../../i18n";
import { BOT_TEMPLATES, nextSortOrder, reorder, sortBots, uniqueName, type BotTemplate } from "../../lib/bots";
import { enter, stagger, tap } from "../../lib/motion";
import { BotCard } from "./BotCard";
import { BotEditor } from "./BotEditor";
import { designBotInChat } from "./chatWith";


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
export function BotRosterView({ id: picked, onOpenMenu }: { id: string | null; onOpenMenu?: () => void }) {
  const t = useT();
  const [data, setData] = useState<RosterData | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [adding, setAdding] = useState<string | null>(null);
  const [moving, setMoving] = useState(false);

  const reload = useCallback(async () => {
    const [all, servers, provs, chans] = await Promise.all([presets.list(), mcpServers.list(), providers.list(), channelsApi.list().catch(() => [] as Channel[])]);
    setData({ all, servers, providers: provs, channels: chans });
  }, []);
  useEffect(() => {
    reload().catch((e) => setError(errorText(e)));
  }, [reload]);
  useEffect(() => onImported(() => reload().catch((e) => setError(errorText(e)))), [reload]);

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
        avatar_kind: tpl.avatar?.kind ?? "emoji",
        avatar_ref: tpl.avatar?.ref ?? tpl.emoji,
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

  /** Moves a bot (0: the default one) and saves the orders that changed. */
  const move = async (botId: string, to: number) => {
    setMoving(true);
    setError(null);
    try {
      for (const u of reorder(bots, botId, to)) await presets.update(u.id, { sort_order: u.sort_order });
    } catch (e) {
      setError(errorText(e));
    } finally {
      await reload().catch(() => undefined);
      setMoving(false);
    }
  };

  const isBot = (x: string | null) => x === "new" || bots.some((b) => b.id === x);
  const pane = useRef<HTMLDivElement>(null);
  // The editor stands to the right of the roster: it comes in from there, and goes back there.
  const id = usePaneSlide(picked, String, (from, to) => {
    // A new bot that was just saved stays where it is, and there is nothing to show of one that is gone.
    if (!data || (from === "new" && to) || (to && !isBot(to)) || (from && !inEditor)) return null;
    return { pane: () => pane.current, side: () => (to ? "right" : "left") };
  });
  const found = bots.find((b) => b.id === id);
  // One that was just deleted is drawn until its editor has left.
  const opened = useRef<Preset | undefined>(undefined);
  useEffect(() => {
    if (found || !id) opened.current = found;
  }, [found, id]);
  const editing = id === "new" ? null : (found ?? (id && opened.current?.id === id ? opened.current : undefined));
  const unknown = Boolean(data && id && id !== "new" && !found);
  // A link to a bot that is gone opens the list instead.
  useEffect(() => {
    // Not while sliding out: the route has moved on by then.
    if (unknown && window.location.hash === href("bots", id)) navigate("bots");
  }, [unknown, id]);
  const inEditor = Boolean(data && id && (id === "new" || editing));

  // Back from the editor the roster is where it was left.
  const scrolled = useRef(0);
  const roster = useCallback((el: HTMLDivElement | null) => {
    if (el) el.scrollTop = scrolled.current;
  }, []);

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
    <div className="main-view bots-view">
      {header}
      <div ref={pane} className="bots-page">
        {!data || (id && !inEditor) ? (
          <div className="ev-page">
            {error ? <ErrorBar error={error} onDismiss={() => setError(null)} /> : <p className="ev-empty">{t("common.loading")}</p>}
          </div>
        ) : inEditor ? (
          <BotEditor
            key={id}
            bot={editing ?? null}
            data={data}
            onSaved={async (saved) => {
              await reload();
              navigate("bots", saved?.id ?? null);
            }}
            onRefresh={reload}
            onClose={() => navigate("bots")}
          />
        ) : (
          <div ref={roster} className="ev-page" onScroll={(e) => (scrolled.current = e.currentTarget.scrollTop)}>
            <div className="ev-page-head">
              <div>
                <h1>{t("bots.title")}</h1>
                <p>{t("bots.subtitle")}</p>
              </div>
              <div className="bots-head-actions">
                <ImportShareButton className="btn" />
                <motion.button type="button" className="btn primary" whileTap={tap} onClick={() => navigate("bots", "new")}>
                  <PlusIcon size={14} />
                  {t("bots.new")}
                </motion.button>
              </div>
            </div>
            <ErrorBar error={error} onDismiss={() => setError(null)} />

            {bots.length === 0 && <p className="ev-empty">{t("bots.empty")}</p>}
            <motion.section className="bots-grid" variants={stagger} initial={cardsIn} animate="shown">
              <AnimatePresence initial={false}>
                {bots.map((b, i) => (
                  <BotCard key={b.id} bot={b} data={data} index={i} count={bots.length} moving={moving} onMove={(to) => void move(b.id, to)} />
                ))}
              </AnimatePresence>
            </motion.section>

            <motion.section className="bot-design" variants={enter} initial={cardsIn} animate="shown">
              <span className="bot-design-icon" aria-hidden="true">
                <SparkIcon size={18} />
              </span>
              <div className="grow">
                <b>{t("bots.design.title")}</b>
                <p>{t("bots.design.body")}</p>
              </div>
              <motion.button type="button" className="btn" whileTap={tap} onClick={() => designBotInChat(t("bots.design.draft"))}>
                {t("bots.design.button")}
              </motion.button>
            </motion.section>

            <section className="bots-templates">
              <div className="bots-templates-head">
                <h4>{t("bots.templates")}</h4>
                <span className="muted">{t("bots.templatesLangs")}</span>
              </div>
              <motion.div className="bots-templates-grid" variants={stagger} initial={cardsIn} animate="shown">
                {BOT_TEMPLATES.map((tpl) => (
                  <motion.article key={tpl.id} className="bot-template" variants={enter}>
                    {tpl.avatar ? (
                      <BotAvatar bot={{ id: tpl.id, name: tpl.id, avatar_kind: tpl.avatar.kind, avatar_ref: tpl.avatar.ref }} size={36} />
                    ) : (
                      <span className="bot-template-emoji" aria-hidden="true">
                        {tpl.emoji}
                      </span>
                    )}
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
          </div>
        )}
      </div>
    </div>
  );
}


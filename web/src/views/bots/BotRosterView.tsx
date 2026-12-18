import { useCallback, useEffect, useMemo, useState } from "react";
import { errorText, mcpServers, presets, providers } from "../../api";
import { channels as channelsApi, type Channel } from "../../api/notifications";
import type { McpServer, Preset, Provider } from "../../api/types";
import { MenuIcon, PlusIcon } from "../../brand/Icons";
import { ErrorBar } from "../../components/common";
import { BotAvatar } from "../../components/everyday/BotAvatar";
import { EverydayHeaderControls } from "../../components/everyday/ModeSwitch";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { BOT_TEMPLATES, botName, nextSortOrder, sortBots, START_WITH_BOT, uniqueName, type BotTemplate } from "../../lib/bots";
import { updateChatDefaults } from "../../lib/chatDefaults";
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
  if (data && id && (id === "new" || editing)) {
    return (
      <div className="main-view bots-view">
        <BotEditor
          key={id}
          bot={editing ?? null}
          data={data}
          onSaved={async (saved) => {
            await reload();
            navigate("bots", saved?.id ?? null);
          }}
          onClose={() => navigate("bots")}
        />
      </div>
    );
  }

  return (
    <div className="main-view bots-view">
      <header className="chat-top">
        <div className="chat-top-left">
          {onOpenMenu && (
            <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")}>
              <MenuIcon size={17} />
            </button>
          )}
        </div>
        <div className="chat-top-right">
          <EverydayHeaderControls compact={!!onOpenMenu} />
        </div>
      </header>
      <div className="ev-page">
        <div className="ev-page-head">
          <div>
            <h1>{t("bots.title")}</h1>
            <p>{t("bots.subtitle")}</p>
          </div>
          <button type="button" className="btn primary" onClick={() => navigate("bots", "new")} disabled={!data}>
            <PlusIcon size={14} />
            {t("bots.new")}
          </button>
        </div>
        <ErrorBar error={error} onDismiss={() => setError(null)} />

        {data && bots.length === 0 && <p className="ev-empty">{t("bots.empty")}</p>}
        <section className="bots-grid">
          {bots.map((b, i) => (
            <BotCard key={b.id} bot={b} data={data} primary={i === 0} />
          ))}
        </section>

        <section className="bots-templates">
          <div className="bots-templates-head">
            <h4>{t("bots.templates")}</h4>
            <span className="muted">{t("bots.templatesLangs")}</span>
          </div>
          <div className="bots-templates-grid">
            {BOT_TEMPLATES.map((tpl) => (
              <article key={tpl.id} className="bot-template">
                <span className="bot-template-emoji" aria-hidden="true">
                  {tpl.emoji}
                </span>
                <b>{t(`bots.tpl.${tpl.id}.name` as Key)}</b>
                <p>{t(`bots.tpl.${tpl.id}.bio` as Key)}</p>
                <button type="button" className="btn small" disabled={!data || adding !== null} onClick={() => void addTemplate(tpl)}>
                  {t(adding === tpl.id ? "bots.adding" : "bots.addTemplate")}
                </button>
              </article>
            ))}
          </div>
        </section>
      </div>
    </div>
  );
}

function BotCard({ bot, data, primary }: { bot: Preset; data: RosterData | null; primary: boolean }) {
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
    <article className="bot-card">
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
        <button type="button" className={`btn grow ${primary ? "primary" : ""}`} onClick={() => chatWith(bot)}>
          {t("bots.chatWith", { name })}
        </button>
        <button type="button" className="btn" onClick={() => navigate("bots", bot.id)}>
          {t(bot.pending_review ? "bots.review.open" : "bots.edit")}
        </button>
      </div>
    </article>
  );
}

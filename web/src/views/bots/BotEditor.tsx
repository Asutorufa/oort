import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useState } from "react";
import { errorText, presets } from "../../api";
import { channels as channelsApi } from "../../api/notifications";
import { stickers as stickersApi, type StickerPack } from "../../api/stickers";
import type { BotProposal, MemoryScope, Preset, PresetInput, WorkspaceRootSpec } from "../../api/types";
import { ArrowLeftIcon, ChatBubbleIcon, CheckIcon } from "../../brand/Icons";
import { parseBotScene } from "../../components/chat/scene/scenes";
import { ConfirmModal, ErrorBar } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { Select, Switch } from "../../components/ui";
import { useT, type Key } from "../../i18n";
import { portableAvatar } from "../../lib/avatarImage";
import { usesPack } from "../../lib/avatarPack";
import { modelList } from "../../lib/modelList";
import { collapse, instantCollapse, tap } from "../../lib/motion";
import { BOT_GROUPS, DEFAULT_MASCOT_AVATAR, botFolders, botName, withPrimary, nextSortOrder, toneOf, TONES, uniqueName, withTone } from "../../lib/bots";
import { THEMES } from "../../theme/ThemeProvider";
import { BotAvatarPack } from "./BotAvatarPack";
import { BotAvatarPicker, EMOJIS } from "./BotAvatarPicker";
import { BotLook, type Look } from "./BotLook";
import { BotFolders } from "./BotFolders";
import { BotOutreach } from "./BotOutreach";
import type { RosterData } from "./BotRosterView";
import { chatWith } from "./chatWith";

const SCOPES: MemoryScope[] = ["global", "custom", "bot_only"];

interface Form {
  display_name: string;
  bio: string;
  avatar_kind: "emoji" | "icon" | "image";
  avatar_ref: string;
  system_prompt: string;
  provider_id: string;
  /** Empty: the provider's default model. */
  model: string;
  apps: string[];
  /** Every group the bot has, including ones the editor does not show (kept on save). */
  tools: string[];
  /** Folders of the `workspace` group. */
  folders: WorkspaceRootSpec[];
  memory_scope: MemoryScope;
  /** `null`: every pack switched on for the AI; `[]`: no stickers. */
  sticker_packs: string[] | null;
  look: Look;
  channel_id: string;
}

const themeOf = (v: string | null | undefined) => THEMES.find((x) => x.id === v)?.id ?? null;

/** The avatar fields of the form for a saved bot. */
const avatarOf = (bot: Preset): Pick<Form, "avatar_kind" | "avatar_ref"> => ({
  avatar_kind: bot.avatar_kind === "icon" || bot.avatar_kind === "image" ? bot.avatar_kind : "emoji",
  avatar_ref: bot.avatar_ref ?? EMOJIS[0],
});

function initialForm(bot: Preset | null, data: RosterData): Form {
  const bound = bot ? data.channels.find((c) => c.chat_policy.default_preset_id === bot.id) : undefined;
  return {
    display_name: bot ? botName(bot) : "",
    bio: bot?.bio ?? "",
    ...(bot ? avatarOf(bot) : { avatar_kind: "image", avatar_ref: DEFAULT_MASCOT_AVATAR }),
    system_prompt: bot?.system_prompt ?? "",
    provider_id: bot?.provider_id ?? data.providers.find((p) => p.is_enabled)?.id ?? "",
    model: bot?.model ?? "",
    apps: bot ? (bot.allowed_mcp_servers ?? bot.mcp_server_ids) : [],
    tools: bot ? [...(bot.allowed_tools ?? bot.builtin_groups)] : ["memory", "utilities", "core_ux"],
    folders: bot ? botFolders(bot) : [],
    memory_scope: bot?.memory_scope ?? "global",
    sticker_packs: bot?.sticker_packs ?? null,
    look: { accent: themeOf(bot?.accent), chat_scene: parseBotScene(bot?.chat_scene), scene_html: bot?.scene_html ?? null },
    channel_id: bound?.id ?? "",
  };
}

/** A staged `save_bot` proposal laid over the form (MCP server names back to ids). */
function withProposal(f: Form, p: BotProposal, data: RosterData): Form {
  const ids = p.allowed_mcp_servers?.map((n) => data.servers.find((s) => s.name === n || s.id === n)?.id).filter((x): x is string => !!x);
  return {
    ...f,
    display_name: p.display_name ?? f.display_name,
    bio: p.bio ?? f.bio,
    avatar_kind: p.avatar_kind === "icon" ? "icon" : p.avatar_kind === "emoji" ? "emoji" : f.avatar_kind,
    avatar_ref: p.avatar_ref ?? f.avatar_ref,
    system_prompt: p.system_prompt ?? f.system_prompt,
    sticker_packs: p.sticker_pack_ids !== undefined ? p.sticker_pack_ids : f.sticker_packs,
    look: {
      accent: p.accent !== undefined ? themeOf(p.accent) : f.look.accent,
      chat_scene: p.chat_scene !== undefined ? parseBotScene(p.chat_scene) : f.look.chat_scene,
      scene_html: p.scene_html !== undefined ? p.scene_html : f.look.scene_html,
    },
    memory_scope: p.memory_scope ?? f.memory_scope,
    tools: p.allowed_tools ?? f.tools,
    apps: ids ?? f.apps,
  };
}

/**
 * The Bot editor (#256): identity, personality, sticker pack, the look of its chats, the apps and tools it may use
 * (a hard cap the server enforces on every session of the bot) and its memory access.
 */
export function BotEditor({ bot, data, onSaved, onRefresh, onClose }: { bot: Preset | null; data: RosterData; onSaved: (p: Preset | null) => Promise<void>; onRefresh: () => Promise<void>; onClose: () => void }) {
  const t = useT();
  const toast = useToast();
  const reduced = useReducedMotion() ?? false;
  const [form, setForm] = useState<Form>(() => initialForm(bot, data));
  const [packs, setPacks] = useState<StickerPack[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  // Leaving with unsaved edits asks first; `leaving` is where to go once confirmed.
  const [baseline, setBaseline] = useState(() => JSON.stringify(initialForm(bot, data)));
  const dirty = JSON.stringify(form) !== baseline;
  const [leaving, setLeaving] = useState<(() => void) | null>(null);
  const guard = (go: () => void) => (dirty ? setLeaving(() => go) : go());
  const proposal = bot?.pending_review ?? null;
  // The proposal is laid over the form for review; saving then settles it.
  const [reviewing, setReviewing] = useState(false);
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const toggle = (k: "apps" | "tools", id: string, on: boolean) => setForm((f) => ({ ...f, [k]: on ? [...f[k], id] : f[k].filter((x) => x !== id) }));

  useEffect(() => {
    stickersApi
      .catalog()
      .then((c) => setPacks(c.packs.filter((p) => p.enabled && p.available)))
      .catch(() => setPacks([]));
  }, []);

  const tone = toneOf(form.system_prompt);
  const servers = data.servers.filter((s) => s.is_enabled || form.apps.includes(s.id));
  const imChannels = data.channels.filter((c) => c.mode === "bidirectional");
  /** A channel already opening chats with another bot says so: picking it moves it here. */
  const channelNote = (c: (typeof imChannels)[number]) => {
    const owner = c.chat_policy.default_preset_id;
    const other = owner && owner !== bot?.id ? data.all.find((p) => p.id === owner) : undefined;
    return other ? `${c.kind} · ${t("bots.bindingTaken", { name: botName(other) })}` : c.kind;
  };

  const save = async () => {
    if (!form.display_name.trim()) return setError(t("bots.err.name"));
    if (!form.provider_id) return setError(t("bots.needProvider"));
    if (form.tools.includes("workspace") && !form.folders.some((f) => f.path.trim())) return setError(t("bots.err.folders"));
    setBusy(true);
    setError(null);
    const body: PresetInput = {
      ...bodyOf(form),
      ...(reviewing ? { pending_review: null } : {}),
    };
    try {
      const saved = bot
        ? await presets.update(bot.id, body)
        : await presets.create({
            ...body,
            name: uniqueName(form.display_name, data.all.map((p) => p.name)),
            approval_policy: "auto_readonly",
            sort_order: nextSortOrder(data.all),
          });
      await bindChannel(saved.id);
      // An edited bot stays on its own route, so this editor lives on: settle the review too.
      setReviewing(false);
      setBaseline(JSON.stringify(form));
      await onSaved(saved);
      toast(t("bots.saved", { name: botName(saved) }));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  /** A new bot with this one's settings (as shown), opened in the editor. */
  const duplicate = async () => {
    if (!bot) return;
    setBusy(true);
    setError(null);
    try {
      const display = t("bots.copyName", { name: form.display_name.trim() || botName(bot) });
      // The pack stays with this bot: the copy gets its still picture.
      const avatar = usesPack(bot.id, form.avatar_kind, form.avatar_ref) ? { avatar_ref: await portableAvatar(form.avatar_ref) } : {};
      const copy = await presets.create({
        ...bodyOf(form),
        ...avatar,
        display_name: display,
        name: uniqueName(display, data.all.map((p) => p.name)),
        approval_policy: bot.approval_policy,
        sort_order: nextSortOrder(data.all),
      });
      setBaseline(JSON.stringify(form));
      await onSaved(copy);
      toast(t("bots.duplicated", { name: botName(bot) }));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };

  /** IM channels (#98) open chats with their `default_preset_id`: point the chosen one here. */
  const bindChannel = async (botId: string) => {
    for (const c of data.channels) {
      const bound = c.chat_policy.default_preset_id === botId;
      const want = c.id === form.channel_id;
      if (bound === want) continue;
      await channelsApi.patch(c.id, { chat_policy: { ...c.chat_policy, default_preset_id: want ? botId : undefined } });
    }
  };

  /**
   * The avatar pack is saved on its own: only the avatar follows it here, and other edits stay
   * unsaved. An avatar picked meanwhile stays too, unless the change was to use the pack.
   */
  const packChanged = async (saved: Preset, activated: boolean) => {
    const avatar = avatarOf(saved);
    setForm((f) => (activated || usesPack(saved.id, f.avatar_kind, f.avatar_ref) ? { ...f, ...avatar } : f));
    setBaseline((b) => JSON.stringify({ ...(JSON.parse(b) as Form), ...avatar }));
    await onRefresh();
  };

  const discardProposal = async () => {
    if (!bot) return;
    try {
      await presets.update(bot.id, { pending_review: null });
      // Drop what the proposal laid over the form, back to the saved bot.
      setReviewing(false);
      const fresh = initialForm(bot, data);
      setForm(fresh);
      setBaseline(JSON.stringify(fresh));
      await onSaved(bot);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const remove = async () => {
    if (!bot) return;
    try {
      await presets.remove(bot.id);
      setConfirmDelete(false);
      await onSaved(null);
    } catch (e) {
      setError(errorText(e));
      setConfirmDelete(false);
    }
  };

  return (
    <div className="ev-page bot-editor">
      <div className="ev-page-head">
        <button type="button" className="btn icon" onClick={() => guard(onClose)} aria-label={t("bots.back")} title={t("bots.back")}>
          <ArrowLeftIcon size={16} />
        </button>
        <div className="grow">
          <h1>{t(bot ? "bots.editTitle" : "bots.newTitle")}</h1>
          <p>{t("bots.editSubtitle", { name: form.display_name || t("bots.thisBot") })}</p>
        </div>
        <div className="ev-page-actions">
          {bot && (
            <button type="button" className="btn ghost danger-outline" onClick={() => setConfirmDelete(true)}>
              {t("common.delete")}
            </button>
          )}
          {bot && (
            <motion.button type="button" className="btn ghost" whileTap={tap} disabled={busy} onClick={() => void duplicate()}>
              {t("bots.duplicate")}
            </motion.button>
          )}
          <button type="button" className="btn" onClick={() => guard(onClose)}>
            {t("common.cancel")}
          </button>
          {bot && (
            <motion.button type="button" className="btn" whileTap={tap} onClick={() => guard(() => chatWith(bot))}>
              <ChatBubbleIcon size={14} />
              {t("bots.chatNow")}
            </motion.button>
          )}
          <motion.button type="button" className="btn primary" whileTap={tap} disabled={busy} onClick={() => void save()}>
            {t("bots.save")}
          </motion.button>
        </div>
      </div>
      <ErrorBar error={error} onDismiss={() => setError(null)} />
      <AnimatePresence initial={false}>
      {proposal && (
        <motion.div key="proposal" className="app-note bot-proposal" role="note" variants={reduced ? instantCollapse : collapse} initial="closed" animate="open" exit="closed">
          <span className="grow">{t(reviewing ? "bots.review.applied" : "bots.review.banner")}</span>
          {!reviewing && (
            <button
              type="button"
              className="btn small primary"
              onClick={() => {
                setForm((f) => withProposal(f, proposal, data));
                setReviewing(true);
              }}
            >
              {t("bots.review.show")}
            </button>
          )}
          <button type="button" className="btn small" onClick={() => void discardProposal()}>
            {t("bots.review.discard")}
          </button>
        </motion.div>
      )}
      </AnimatePresence>

      <div className="bot-editor-grid">
        <div className="bot-editor-col">
          <section className="ev-card">
            <h4>{t("bots.identity")}</h4>
            <BotAvatarPicker
              id={bot?.id ?? "new"}
              name={form.display_name}
              value={{ kind: form.avatar_kind, ref: form.avatar_ref }}
              onChange={(a) => setForm((f) => ({ ...f, avatar_kind: a.kind, avatar_ref: a.ref }))}
            />
            <BotAvatarPack bot={bot} inUse={!!bot && usesPack(bot.id, form.avatar_kind, form.avatar_ref)} onChanged={packChanged} />
            <label className="ev-field">
              <span>{t("bots.name")}</span>
              <input value={form.display_name} placeholder={t("bots.namePlaceholder")} onChange={(e) => set("display_name", e.target.value)} />
            </label>
            <label className="ev-field">
              <span>{t("bots.bio")}</span>
              <input value={form.bio} placeholder={t("bots.bioPlaceholder")} onChange={(e) => set("bio", e.target.value)} />
            </label>
          </section>

          <section className="ev-card">
            <div className="ev-card-head">
              <h4>{t("bots.personality")}</h4>
              <div className="bot-tones">
                {TONES.map((x) => (
                  <motion.button whileTap={tap} key={x} type="button" className={`toggle-chip ${tone === x ? "on" : ""}`} aria-pressed={tone === x} onClick={() => set("system_prompt", withTone(form.system_prompt, tone === x ? null : x))}>
                    {t(`bots.tone.${x}` as Key)}
                  </motion.button>
                ))}
              </div>
            </div>
            <textarea rows={6} aria-label={t("bots.instructions")} placeholder={t("bots.instructionsPlaceholder")} value={form.system_prompt} onChange={(e) => set("system_prompt", e.target.value)} />
          </section>

          <section className="ev-card">
            <h4>{t("bots.stickers")}</h4>
            <div className="bot-chips">
              <motion.button whileTap={tap} type="button" className={`toggle-chip ${form.sticker_packs === null ? "on" : ""}`} onClick={() => set("sticker_packs", null)}>
                {t("bots.stickersAll")}
              </motion.button>
              {packs.map((p) => {
                const on = form.sticker_packs?.includes(p.id) ?? false;
                return (
                  <motion.button whileTap={tap} key={p.id} type="button" className={`toggle-chip ${on ? "on" : ""}`} aria-pressed={on} onClick={() => set("sticker_packs", on ? (form.sticker_packs ?? []).filter((x) => x !== p.id) : [...(form.sticker_packs ?? []), p.id])}>
                    {p.name}
                  </motion.button>
                );
              })}
              <motion.button whileTap={tap} type="button" className={`toggle-chip ${form.sticker_packs?.length === 0 ? "on" : ""}`} onClick={() => set("sticker_packs", [])}>
                {t("bots.stickersOff")}
              </motion.button>
            </div>
          </section>

          <BotLook value={form.look} onChange={(look) => set("look", look)} />

          <section className="ev-card">
            <h4>{t("bots.model")}</h4>
            <Select<string>
              ariaLabel={t("bots.model")}
              value={form.provider_id}
              onChange={(v) => setForm((f) => ({ ...f, provider_id: v, model: v === f.provider_id ? f.model : "" }))}
              options={data.providers.map((p) => ({ value: p.id, label: p.name, tag: p.default_model || undefined }))}
            />
            <ModelChoice providerId={form.provider_id} defaultModel={data.providers.find((p) => p.id === form.provider_id)?.default_model ?? ""} value={form.model} onChange={(v) => set("model", v)} />
          </section>
        </div>

        <div className="bot-editor-col">
          <section className="ev-card">
            <h4>{t("bots.allowed")}</h4>
            <p className="muted">{t("bots.allowedHint", { name: form.display_name || t("bots.thisBot") })}</p>
            <div className="bot-switches">
              {servers.map((s) => (
                <Switch key={s.id} size="sm" label={s.name} checked={form.apps.includes(s.id)} onChange={(v) => toggle("apps", s.id, v)} />
              ))}
              {BOT_GROUPS.map((g) => (
                <Switch key={g} size="sm" label={t(`groups.${g}` as Key)} description={t(g === "workspace" ? "bots.workspaceHint" : (`groups.${g}.hint` as Key))} checked={form.tools.includes(g)} onChange={(v) => toggle("tools", g, v)} />
              ))}
              <BotFolders open={form.tools.includes("workspace")} folders={form.folders} onChange={(folders) => set("folders", folders)} />
            </div>
            {servers.length === 0 && (
              <a className="ev-link" href="#/apps">
                {t("bots.connectApps")}
              </a>
            )}
          </section>

          <section className="ev-card">
            <h4>{t("bots.memory")}</h4>
            <div className="bot-scopes" role="radiogroup" aria-label={t("bots.memory")}>
              {SCOPES.map((s) => (
                <button key={s} type="button" role="radio" aria-checked={form.memory_scope === s} className={`bot-scope ${form.memory_scope === s ? "on" : ""}`} onClick={() => set("memory_scope", s)}>
                  <b>
                    {form.memory_scope === s && <CheckIcon size={13} />}
                    {t(`bots.memory.${s}` as Key)}
                  </b>
                  <span>{t(`bots.memory.${s}.hint` as Key)}</span>
                </button>
              ))}
            </div>
            {form.memory_scope === "custom" && (
              <a className="ev-link" href="#/memories">
                {t("bots.memory.customLink")}
              </a>
            )}
          </section>

          <section className="ev-card">
            <h4>{t("bots.binding")}</h4>
            {imChannels.length > 0 ? (
              <Select<string>
                ariaLabel={t("bots.binding")}
                value={form.channel_id}
                onChange={(v) => set("channel_id", v)}
                options={[{ value: "", label: t("bots.bindingNone") }, ...imChannels.map((c) => ({ value: c.id, label: c.name, tag: channelNote(c) }))]}
              />
            ) : (
              <a className="ev-link" href="#/notifications">
                {t("bots.bindingSetUp")}
              </a>
            )}
            <p className="muted">{t("bots.bindingHint")}</p>
          </section>

          {bot && <BotOutreach key={bot.id} bot={bot} />}
        </div>
      </div>
      <AnimatePresence>
      {leaving && (
        <ConfirmModal
          key="leave"
          title={t("bots.unsaved.title")}
          body={t("bots.unsaved.body")}
          confirmLabel={t("bots.unsaved.discard")}
          cancelLabel={t("bots.unsaved.keep")}
          onConfirm={() => {
            const go = leaving;
            setLeaving(null);
            go();
          }}
          onClose={() => setLeaving(null)}
        />
      )}
      {confirmDelete && bot && (
        <ConfirmModal
          key="delete"
          title={t("bots.deleteTitle", { name: botName(bot) })}
          body={t("bots.deleteBody")}
          confirmLabel={t("common.delete")}
          cancelLabel={t("common.cancel")}
          onConfirm={() => void remove()}
          onClose={() => setConfirmDelete(false)}
        />
      )}
      </AnimatePresence>
    </div>
  );
}

/** The bot's model: the provider's default (empty) or one of the models it lists. */
function ModelChoice({ providerId, defaultModel, value, onChange }: { providerId: string; defaultModel: string; value: string; onChange: (m: string) => void }) {
  const t = useT();
  const [models, setModels] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    setModels([]);
    if (providerId) modelList(providerId).then((m) => live && setModels(m), () => {});
    return () => {
      live = false;
    };
  }, [providerId]);
  if (!providerId) return null;
  const ids = [...new Set([value, ...models].filter((m) => m && m !== defaultModel))];
  return (
    <Select<string>
      ariaLabel={t("bots.modelName")}
      value={value}
      onChange={onChange}
      options={[{ value: "", label: t("bots.modelDefault"), tag: defaultModel || undefined }, ...ids.map((m) => ({ value: m, label: m }))]}
    />
  );
}

/** What a save sends for the form: the bot's binding and cap are the same lists. */
function bodyOf(form: Form): PresetInput {
  return {
    is_bot: true,
    display_name: form.display_name.trim(),
    bio: form.bio.trim(),
    avatar_kind: form.avatar_kind,
    avatar_ref: form.avatar_ref,
    system_prompt: form.system_prompt,
    provider_id: form.provider_id,
    model: form.model,
    mcp_server_ids: form.apps,
    allowed_mcp_servers: form.apps,
    builtin_groups: form.tools,
    allowed_tools: form.tools,
    // Blank rows are dropped; the server keeps `workspace_root` on the primary folder.
    workspace_roots: withPrimary(form.folders.filter((f) => f.path.trim()).map((f) => ({ ...f, path: f.path.trim() }))),
    memory_scope: form.memory_scope,
    sticker_packs: form.sticker_packs,
    ...form.look,
  };
}

/**
 * Settings → Notifications & Channels (#98): the built-in Web Notification Center and loopback
 * bridge, and the channels of plugins (`[[channels]]`), all edited from their kind's schema.
 */
import { AnimatePresence } from "motion/react";
import { useEffect, useRef, useState } from "react";
import { channels as api, WEB_CHANNEL, type Channel, type ChannelKind } from "../../api/notifications";
import { PlusIcon } from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { HeaderActions, ItemHighlight, SettingsLoading, useCollapsedList } from "../../components/settings/MasterDetail";
import { EntityPicker, Popover } from "../../components/ui";
import { href, navigate, replace } from "../../hooks/useHashRoute";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { ChannelEditor, isPluginKind } from "./ChannelEditor";

/** How often a plugin channel's process status is read again. */
const RUNTIME_POLL_MS = 2500;

/** `Add channel`: the kinds that can be added (loopback and active plugins' kinds). */
function AddChannel({ kinds, onPick }: { kinds: ChannelKind[]; onPick: (k: ChannelKind) => void }) {
  const t = useT();
  const { isPhone } = useViewport();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const choices = kinds.filter((k) => k.available && k.kind !== WEB_CHANNEL);
  return (
    <>
      <button ref={anchor} type="button" className="head-action primary-action" aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <PlusIcon size={14} />
        {isPhone ? t("ch.addShort") : t("ch.add")}
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} align="end" className="menu-pop" role="menu">
        <div className="menu-list">
          {choices.map((k) => (
            <button
              key={k.kind}
              type="button"
              role="menuitem"
              className="menu-item ch-kind-item"
              onClick={() => {
                setOpen(false);
                onPick(k);
              }}
            >
              <span className="menu-item-label">{k.name}</span>
              <span className="ch-meta mono">{k.source === "builtin" ? k.kind : `${k.kind} · ${k.source}`}</span>
            </button>
          ))}
        </div>
      </Popover>
    </>
  );
}

export function NotificationsView({ selected }: { selected: string | null }) {
  const t = useT();
  const toast = useToast();
  const collapsed = useCollapsedList();
  const [list, setList] = useState<Channel[] | null>(null);
  const [kinds, setKinds] = useState<ChannelKind[]>([]);
  const [deleting, setDeleting] = useState<Channel | null>(null);

  useEffect(() => {
    Promise.all([api.list(), api.kinds()]).then(
      ([l, k]) => {
        setList(l);
        setKinds(k);
      },
      (e) => toast(e instanceof Error ? e.message : String(e), "error"),
    );
  }, [toast]);

  const current = selected ?? WEB_CHANNEL;
  const channel = list?.find((c) => c.id === current);
  useEffect(() => {
    // Not while sliding out: the route has moved on by then.
    if (list && !channel && window.location.hash === href("notifications", selected)) replace("notifications", WEB_CHANNEL);
  }, [list, channel, selected]);

  // A plugin channel's process changes on its own: starting, backing off, healthy.
  const watching = channel && isPluginKind(channel.kind) && channel.enabled ? channel.id : null;
  useEffect(() => {
    if (!watching) return;
    const timer = window.setInterval(() => {
      if (document.hidden) return;
      api.get(watching).then(
        (c) => setList((l) => l?.map((x) => (x.id === c.id ? c : x)) ?? null),
        () => {},
      );
    }, RUNTIME_POLL_MS);
    return () => window.clearInterval(timer);
  }, [watching]);

  const add = async (kind: ChannelKind) => {
    try {
      const c = await api.create({ kind: kind.kind, name: kind.name });
      setList((l) => [...(l ?? []), c]);
      navigate("notifications", c.id);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    }
  };
  const remove = async (c: Channel) => {
    try {
      await api.remove(c.id);
      setList((l) => l?.filter((x) => x.id !== c.id) ?? null);
      navigate("notifications", WEB_CHANNEL);
    } catch (e) {
      toast(e instanceof Error ? e.message : String(e), "error");
    }
  };
  const saved = (c: Channel) => setList((l) => l?.map((x) => (x.id === c.id ? c : x)) ?? null);

  if (!list) return <SettingsLoading />;
  const entry = (c: Channel) => {
    const web = c.id === WEB_CHANNEL;
    const plugin = isPluginKind(c.kind);
    const usable = !plugin || kinds.some((k) => k.kind === c.kind && k.available);
    return {
      id: c.id,
      name: web ? t("ch.web") : c.name,
      sub: web ? t("ch.webSub") : plugin ? `[[channels]] · ${c.mode}` : t("ch.loopbackSub"),
      on: c.enabled && usable && (!plugin || c.health === "healthy"),
      warn: c.enabled && plugin && c.health !== "healthy",
      plugin,
    };
  };
  const entries = list.map(entry);
  const builtin = entries.filter((e) => !e.plugin);
  const plugins = entries.filter((e) => e.plugin);
  const tone = (e: (typeof entries)[number]) => (e.on ? "on" : e.warn ? "warn" : "");
  const item = (e: (typeof entries)[number]) => (
    <button
      key={e.id}
      type="button"
      className={`ch-item ${e.id === current ? "on" : ""} ${e.plugin ? "plugin" : ""}`}
      aria-current={e.id === current ? "page" : undefined}
      onClick={() => navigate("notifications", e.id)}
    >
      {e.id === current && <ItemHighlight />}
      <span className="ch-item-main">
        <span className="ch-item-name">{e.name}</span>
        <span className="ch-item-sub mono">{e.sub}</span>
      </span>
      <span className={`ch-dot ${tone(e)}`} aria-label={e.on ? t("ch.enabled") : t("ch.paused")} />
    </button>
  );

  return (
    <>
      <HeaderActions>
        <AddChannel kinds={kinds} onPick={(k) => void add(k)} />
      </HeaderActions>
      <div className="ch-page">
        {collapsed ? (
          <EntityPicker
            label={t("settings.notifications.title")}
            value={current}
            onPick={(id) => navigate("notifications", id)}
            items={[...builtin, ...plugins].map((e) => ({
              value: e.id,
              label: e.name,
              description: e.sub,
              icon: <span className={`ch-dot ${tone(e)}`} />,
              tag: e.on ? undefined : t("ch.paused"),
              group: t(e.plugin ? "ch.pluginSection" : "ch.builtinSection"),
            }))}
          />
        ) : (
          <nav className="ch-list" aria-label={t("settings.notifications.title")}>
            <span className="ch-list-head">{t("ch.builtinSection")}</span>
            {builtin.map(item)}
            <span className="ch-list-head">{t("ch.pluginSection")}</span>
            {plugins.length ? plugins.map(item) : <p className="ch-list-empty">{t("ch.noPluginChannels")}</p>}
          </nav>
        )}
        <div data-pane="">
          {channel && <ChannelEditor key={current} channel={channel} kind={kinds.find((k) => k.kind === channel.kind && k.available)} onSaved={saved} onDelete={() => setDeleting(channel)} />}
        </div>
      </div>
      <AnimatePresence>
        {deleting && (
          <ConfirmModal
            title={t("ch.delete")}
            body={<p>{t("ch.deleteConfirm", { name: deleting.name })}</p>}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            onConfirm={() => {
              void remove(deleting);
              setDeleting(null);
            }}
            onClose={() => setDeleting(null)}
          />
        )}
      </AnimatePresence>
    </>
  );
}

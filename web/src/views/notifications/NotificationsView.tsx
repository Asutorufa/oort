/**
 * Settings → Notifications & Channels (#98): the built-in Web Notification Center, the channels
 * added from the registry's kinds, and the `[[channels]]` slots plugins declare.
 */
import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useMemo, useState } from "react";
import { channels as api, WEB_CHANNEL, type Channel, type ChannelKind } from "../../api/notifications";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { AddButton, HeaderActions, SettingsLoading } from "../../components/settings/MasterDetail";
import { navigate, replace } from "../../hooks/useHashRoute";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { ChannelEditor } from "./ChannelEditor";

const SLOT = "slot";

export function NotificationsView({ selected }: { selected: string | null }) {
  const t = useT();
  const toast = useToast();
  const reduced = useReducedMotion();
  const { isPhone } = useViewport();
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

  const slots = useMemo(() => kinds.filter((k) => k.source.startsWith("plugin:") && !k.available), [kinds]);
  const current = selected ?? WEB_CHANNEL;
  const channel = list?.find((c) => c.id === current);
  const slot = current.startsWith(`${SLOT}:`) ? slots.find((k) => `${SLOT}:${k.kind}` === current) : current === SLOT ? null : undefined;
  useEffect(() => {
    if (list && !channel && slot === undefined) replace("notifications", WEB_CHANNEL);
  }, [list, channel, slot]);

  const add = async () => {
    const kind = kinds.find((k) => k.available && k.kind !== WEB_CHANNEL);
    if (!kind) return;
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
  const entries = [
    ...list.map((c) => ({
      id: c.id,
      name: c.id === WEB_CHANNEL ? t("ch.web") : c.name,
      chip: c.id === WEB_CHANNEL ? t("ch.webInbox") : c.name,
      sub: c.id === WEB_CHANNEL ? t("ch.webSub") : `${c.kind} · ${c.mode}`,
      on: c.enabled && (c.id === WEB_CHANNEL || kinds.some((k) => k.kind === c.kind && k.available)),
      slot: false,
    })),
    ...(slots.length
      ? slots.map((k) => ({ id: `${SLOT}:${k.kind}`, name: k.name, chip: k.name, sub: `[[channels]] · ${k.source}`, on: false, slot: true }))
      : [{ id: SLOT, name: t("ch.slot"), chip: t("ch.slotShort"), sub: t("ch.slotSub"), on: false, slot: true }]),
  ];

  return (
    <>
      <HeaderActions>
        <AddButton label={isPhone ? t("ch.addShort") : t("ch.add")} onClick={() => void add()} />
      </HeaderActions>
      <div className="ch-page">
        <nav className="ch-list" aria-label={t("settings.notifications.title")}>
          {entries.map((e) => (
            <button
              key={e.id}
              type="button"
              className={`ch-item ${e.id === current ? "on" : ""} ${e.slot ? "slot" : ""}`}
              aria-current={e.id === current ? "page" : undefined}
              onClick={() => navigate("notifications", e.id)}
            >
              <span className="ch-item-main">
                <span className="ch-item-name">{e.name}</span>
                <span className="ch-item-sub mono">{e.sub}</span>
              </span>
              <span className={`ch-dot ${e.on ? "on" : ""}`} aria-label={e.on ? t("ch.enabled") : t("ch.paused")} />
            </button>
          ))}
        </nav>
        <div className="ch-chips" role="tablist">
          {entries.map((e) => (
            <button key={e.id} type="button" role="tab" aria-selected={e.id === current} className={`${e.id === current ? "on" : ""} ${e.slot ? "slot" : ""}`} onClick={() => navigate("notifications", e.id)}>
              {e.chip}
            </button>
          ))}
        </div>
        <AnimatePresence mode="wait" initial={false}>
          <motion.div
            key={current}
            initial={reduced ? false : { opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={reduced ? { opacity: 0, transition: { duration: 0 } } : { opacity: 0, y: -2, transition: { duration: 0.1 } }}
            transition={{ duration: 0.16, ease: [0.2, 0, 0, 1] }}
          >
            {channel ? (
              <ChannelEditor channel={channel} kind={kinds.find((k) => k.kind === channel.kind)} onSaved={saved} onDelete={() => setDeleting(channel)} />
            ) : (
              <div className="ch-editor">
                <div className="ch-editor-head">
                  <div>
                    <div className="ch-editor-title">
                      <h2>{slot ? slot.name : t("ch.slot")}</h2>
                      <span className="ch-pill neutral mono">{slot ? t("ch.kindPill", { kind: slot.kind }) : "[[channels]]"}</span>
                    </div>
                    <p className="ch-sub mono">
                      {slot
                        ? t("ch.slotDeclared", {
                            source: slot.source,
                            caps: Object.entries(slot.capabilities).filter(([, on]) => on).map(([c]) => c).join(", "),
                          })
                        : t("ch.slotSub")}
                    </p>
                  </div>
                </div>
                <section className="ch-card">
                  <p className="ch-slot-help">{t("ch.slotHelp")}</p>
                </section>
              </div>
            )}
          </motion.div>
        </AnimatePresence>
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

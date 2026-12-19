import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useState } from "react";
import { errorText, mcpServers } from "../../api";
import { plugins as pluginsApi, type Plugin } from "../../api/plugins";
import type { McpServer } from "../../api/types";
import { PuzzleIcon, ServerIcon, Spinner } from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { enter, spring, tap } from "../../lib/motion";

type Item = { kind: "plugin"; plugin: Plugin } | { kind: "server"; server: McpServer };
const keyOf = (i: Item) => (i.kind === "plugin" ? `p:${i.plugin.id}` : `s:${i.server.id}`);
const nameOf = (i: Item) => (i.kind === "plugin" ? i.plugin.name : i.server.name);

/**
 * Apps added outside the built-in cards (#255): installed community connectors (plugins) and
 * other MCP servers. Each can be turned on or off, opened in its settings page or removed; a new
 * one animates in as soon as the list reloads.
 */
export function InstalledApps({ plugins, servers, onChanged }: { plugins: Plugin[]; servers: McpServer[]; onChanged: () => Promise<void> }) {
  const t = useT();
  const toast = useToast();
  const reduced = useReducedMotion() ?? false;
  const [busy, setBusy] = useState<string | null>(null);
  const [removing, setRemoving] = useState<Item | null>(null);
  const items: Item[] = [...plugins.map((plugin) => ({ kind: "plugin" as const, plugin })), ...servers.map((server) => ({ kind: "server" as const, server }))];
  if (items.length === 0) return null;

  const run = async (item: Item, work: () => Promise<unknown>, done?: string) => {
    setBusy(keyOf(item));
    try {
      await work();
      if (done) toast(done);
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
      await onChanged().catch(() => undefined);
    }
  };
  const toggle = (item: Item) =>
    item.kind === "plugin"
      ? run(item, () => (item.plugin.enabled ? pluginsApi.disable(item.plugin.id) : pluginsApi.enable(item.plugin.id, item.plugin.digest)))
      : run(item, () => mcpServers.update(item.server.id, { is_enabled: !item.server.is_enabled }));
  const remove = (item: Item) =>
    run(item, () => (item.kind === "plugin" ? pluginsApi.remove(item.plugin.id) : mcpServers.remove(item.server.id)), t("apps.installed.removed", { name: nameOf(item) }));

  return (
    <section className="apps-installed">
      <h4>{t("apps.installed.title")}</h4>
      <div className="apps-grid">
        <AnimatePresence initial={false}>
          {items.map((item) => {
            const key = keyOf(item);
            const on = item.kind === "plugin" ? item.plugin.enabled : item.server.is_enabled;
            const review = item.kind === "plugin" && item.plugin.needs_review;
            const detail = item.kind === "plugin" ? item.plugin.description || item.plugin.source_url || item.plugin.short_dir : item.server.url || [item.server.command, ...item.server.args].filter(Boolean).join(" ");
            return (
              <motion.article
                key={key}
                className={`app-card ${on ? "on" : ""}`}
                layout="position"
                variants={enter}
                initial={reduced ? false : "hidden"}
                animate="shown"
                exit={reduced ? undefined : { opacity: 0, scale: 0.98, transition: { duration: 0.12 } }}
                transition={{ layout: spring }}
              >
                <div className="app-card-top">
                  <span className="app-icon">{item.kind === "plugin" ? <PuzzleIcon size={18} /> : <ServerIcon size={18} />}</span>
                  <span className={`pill ${review ? "warn" : on ? "accent" : ""}`}>{t(review ? "apps.installed.review" : on ? "apps.installed.on" : "apps.installed.off")}</span>
                </div>
                <h2>{nameOf(item)}</h2>
                <p className="app-kind">{t(item.kind === "plugin" ? "apps.installed.plugin" : "apps.installed.server")}</p>
                {detail && <p className={item.kind === "server" ? "app-detail mono" : ""}>{detail}</p>}
                <div className="app-card-actions">
                  <motion.button type="button" className="btn grow" whileTap={tap} onClick={() => (item.kind === "plugin" ? navigate("plugins", item.plugin.id) : navigate("mcp", item.server.id))}>
                    {t("apps.installed.settings")}
                  </motion.button>
                  {!review && (
                    <motion.button type="button" className="btn" whileTap={tap} disabled={busy === key} onClick={() => void toggle(item)}>
                      {busy === key && <Spinner size={13} />}
                      {t(on ? "apps.installed.turnOff" : "apps.installed.turnOn")}
                    </motion.button>
                  )}
                  <motion.button type="button" className="btn ghost" whileTap={tap} disabled={busy === key} onClick={() => setRemoving(item)}>
                    {t("apps.installed.remove")}
                  </motion.button>
                </div>
              </motion.article>
            );
          })}
        </AnimatePresence>
      </div>
      <AnimatePresence>
        {removing && (
          <ConfirmModal
            key="remove"
            title={t("apps.installed.removeTitle", { name: nameOf(removing) })}
            body={t("apps.installed.removeBody")}
            confirmLabel={t("apps.installed.remove")}
            cancelLabel={t("common.cancel")}
            onConfirm={() => {
              const item = removing;
              setRemoving(null);
              void remove(item);
            }}
            onClose={() => setRemoving(null)}
          />
        )}
      </AnimatePresence>
    </section>
  );
}

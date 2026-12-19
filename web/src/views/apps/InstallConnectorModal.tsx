import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useState } from "react";
import { collapse, instantCollapse } from "../../lib/motion";
import { errorText } from "../../api";
import { plugins, type Plugin } from "../../api/plugins";
import { CheckIcon, PuzzleIcon, ShieldIcon } from "../../brand/Icons";
import { ErrorBar, Modal } from "../../components/common";
import { useT, type T } from "../../i18n";

/** Plain-language lines for what an installed plugin would add (#255, #249). */
function permissions(p: Plugin, t: T): string[] {
  const out = [
    ...p.mcp_servers.map((s) => t("apps.install.perm.mcp", { name: s.name })),
    ...p.skills.map((s) => t("apps.install.perm.skill", { name: s })),
    ...p.channels.map((c) => t("apps.install.perm.channel", { kind: c.kind })),
    ...p.hooks.map((h) => t("apps.install.perm.hook", { events: h.events.join(", ") })),
    ...p.triggers.map((x) => t("apps.install.perm.trigger", { kind: x.kind })),
  ];
  return out.length > 0 ? out : [t("apps.install.perm.none")];
}

/**
 * Install a community connector from a Git link: the plugin is cloned switched off, its
 * capabilities are shown, and only "Install & Connect" switches it on (with the reviewed digest).
 * Cancelling after the review removes it again.
 */
export function InstallConnectorModal({ onClose, onInstalled }: { onClose: () => void; onInstalled: () => void }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  const [url, setUrl] = useState("");
  const [plugin, setPlugin] = useState<Plugin | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const act = async (work: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  const review = () => act(async () => setPlugin(await plugins.install(url.trim())));
  const confirm = () =>
    act(async () => {
      if (!plugin) return;
      await plugins.enable(plugin.id, plugin.digest);
      onInstalled();
      onClose();
    });
  const cancel = () => {
    // A reviewed-but-declined plugin does not stay behind.
    if (plugin) void plugins.remove(plugin.id).catch(() => undefined);
    onClose();
  };

  return (
    <Modal title={t("apps.install.title")} subtitle={t("apps.install.subtitle")} onClose={cancel}>
      <form
        className="app-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (!plugin && url.trim()) void review();
        }}
      >
        <label>
          <span>{t("apps.install.link")}</span>
          <span className="app-link-row">
            <input type="url" className="mono" value={url} placeholder="https://github.com/…" readOnly={!!plugin} onChange={(e) => setUrl(e.target.value)} autoFocus />
            {!plugin && (
              <button type="submit" className="btn" disabled={busy || !url.trim()}>
                {t(busy ? "apps.install.reviewing" : "apps.install.review")}
              </button>
            )}
          </span>
        </label>
        <ErrorBar error={error} onDismiss={() => setError(null)} />
        <AnimatePresence initial={false}>
        {plugin && (
          <motion.div key="card" className="app-install-card" variants={reduced ? instantCollapse : collapse} initial="closed" animate="open" exit="closed">
            <div className="app-install-head">
              <span className="app-icon">
                <PuzzleIcon size={18} />
              </span>
              <div>
                <b>{plugin.name}</b>
                <p>{t("apps.install.by", { source: plugin.source_url ?? plugin.short_dir, version: plugin.version })}</p>
              </div>
              <span className="pill">{t("apps.install.community")}</span>
            </div>
            {plugin.description && <p className="app-install-desc">{plugin.description}</p>}
            <h4>{t("apps.install.perms")}</h4>
            <ul className="app-install-perms">
              {permissions(plugin, t).map((line) => (
                <li key={line}>
                  <CheckIcon size={13} />
                  {line}
                </li>
              ))}
            </ul>
          </motion.div>
        )}
        </AnimatePresence>
        <p className="app-note">
          <ShieldIcon size={14} />
          {t("apps.install.safety")}
        </p>
        <div className="modal-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost" onClick={cancel}>
            {t("common.cancel")}
          </button>
          <button type="button" className="btn primary" disabled={!plugin || busy} onClick={() => void confirm()}>
            {t("apps.install.confirm")}
          </button>
        </div>
      </form>
    </Modal>
  );
}

import { AnimatePresence } from "motion/react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { errorText, mcpServers } from "../../api";
import { channels as channelsApi, type Channel } from "../../api/notifications";
import type { McpServer } from "../../api/types";
import { LinkIcon } from "../../brand/AppIcons";
import { MenuIcon } from "../../brand/Icons";
import { useToast } from "../../components/common/Toast";
import { EverydayHeaderControls } from "../../components/everyday/ModeSwitch";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { CONNECTORS, connectNeeds, connectedCount, connectorStatus, serverInput, type ConnectInput, type Connector, type ConnectorStatus } from "../../lib/connectors";
import { ConnectFormModal, ConnectorDetailsModal } from "./ConnectorModals";
import { ConnectorIcon } from "./ConnectorIcon";
import { InstallConnectorModal } from "./InstallConnectorModal";
import { authorizeInPopup } from "./oauthPopup";

/**
 * Connect My Apps (#255): everyday apps as one-click cards. Each card creates or removes an
 * ordinary MCP server (or opens the IM channel settings), so approvals, sandboxing and plugin
 * review apply exactly as they do in Workbench.
 */
export function ConnectAppsView({ id, onOpenMenu }: { id: string | null; onOpenMenu?: () => void }) {
  const t = useT();
  const toast = useToast();
  const [servers, setServers] = useState<McpServer[] | null>(null);
  const [channels, setChannels] = useState<Channel[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [form, setForm] = useState<Connector | null>(null);
  const [installing, setInstalling] = useState(false);

  const reload = useCallback(async () => {
    const [s, c] = await Promise.all([mcpServers.list(), channelsApi.list().catch(() => [] as Channel[])]);
    setServers(s);
    setChannels(c);
  }, []);
  useEffect(() => {
    reload().catch((e) => toast(errorText(e), "error"));
  }, [reload, toast]);

  const statuses = useMemo(() => new Map(CONNECTORS.map((c) => [c.id, connectorStatus(c, servers ?? [], channels)])), [servers, channels]);
  const count = connectedCount([...statuses.values()]);
  const details = CONNECTORS.find((c) => c.id === id) ?? null;
  const name = (c: Connector) => t(`apps.${c.id}.name` as Key);

  const run = async (c: Connector, work: () => Promise<void>) => {
    setBusy(c.id);
    try {
      await work();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setBusy(null);
      await reload().catch(() => undefined);
    }
  };

  const connect = (c: Connector, input: ConnectInput = {}) =>
    run(c, async () => {
      const made = serverInput(c, input);
      if (!made.ok) throw new Error(t(made.error as Key));
      const existing = servers?.find((s) => s.name === c.serverName);
      const server = existing ? await mcpServers.update(existing.id, made.body) : await mcpServers.create(made.body);
      if (made.oauth) await authorizeInPopup(server.id);
      setForm(null);
      toast(t("apps.connectedToast", { name: name(c) }));
    });

  const start = (c: Connector, status: ConnectorStatus) => {
    if (c.setup.type === "channel") return navigate("notifications");
    if (status.state === "needs_auth") return run(c, () => authorizeInPopup(status.serverId));
    if (status.state === "paused") return run(c, async () => void (await mcpServers.update(status.serverId, { is_enabled: true })));
    const needs = connectNeeds(c);
    if (needs.url || needs.folder || needs.token) return setForm(c);
    void connect(c);
  };

  const disconnect = (c: Connector, status: ConnectorStatus) => {
    if (status.state === "disconnected") return;
    if (c.setup.type === "channel") return navigate("notifications");
    void run(c, async () => {
      await mcpServers.remove(status.serverId);
      if (id) navigate("apps");
      toast(t("apps.disconnectedToast", { name: name(c) }));
    });
  };

  return (
    <div className="main-view apps-view">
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
            <h1>{t("apps.title")}</h1>
            <p>{t("apps.subtitle")}</p>
          </div>
          <span className="pill accent">{t("apps.count", { count })}</span>
        </div>

        <section className="apps-grid" aria-busy={servers === null}>
          {CONNECTORS.map((c) => {
            const status = statuses.get(c.id) ?? { state: "disconnected" as const };
            const on = status.state === "connected";
            const channel = c.setup.type === "channel";
            return (
              <article key={c.id} className={`app-card ${on ? "on" : ""}`}>
                <div className="app-card-top">
                  <span className="app-icon">
                    <ConnectorIcon id={c.id} />
                  </span>
                  <StatusPill status={status} />
                </div>
                <h2>{name(c)}</h2>
                <p>{t(`apps.${c.id}.desc` as Key)}</p>
                {status.state === "connected" && status.detail && <p className="app-detail mono">{status.detail}</p>}
                <div className="app-card-actions">
                  {on ? (
                    channel ? (
                      <button type="button" className="btn" onClick={() => navigate("notifications")}>
                        {t("apps.manage")}
                      </button>
                    ) : (
                      <>
                        <button type="button" className="btn grow" onClick={() => navigate("apps", c.id)}>
                          {t("apps.details")}
                        </button>
                        <button type="button" className="btn ghost" disabled={busy === c.id} onClick={() => disconnect(c, status)}>
                          {t("apps.disconnect")}
                        </button>
                      </>
                    )
                  ) : (
                    <button type="button" className="btn primary grow" disabled={busy === c.id || servers === null} onClick={() => void start(c, status)}>
                      {t(actionLabel(c, status))}
                    </button>
                  )}
                </div>
              </article>
            );
          })}
        </section>

        <section className="apps-community">
          <span className="app-icon small">
            <LinkIcon size={16} />
          </span>
          <div>
            <b>{t("apps.community.title")}</b>
            <p>{t("apps.community.body")}</p>
          </div>
          <button type="button" className="btn" onClick={() => setInstalling(true)}>
            {t("apps.community.button")}
          </button>
        </section>
      </div>

      <AnimatePresence>
        {details && (
          <ConnectorDetailsModal
            key="details"
            connector={details}
            status={statuses.get(details.id) ?? { state: "disconnected" }}
            server={servers?.find((s) => s.name === details.serverName) ?? null}
            busy={busy === details.id}
            onDisconnect={() => disconnect(details, statuses.get(details.id) ?? { state: "disconnected" })}
            onClose={() => navigate("apps")}
          />
        )}
        {form && <ConnectFormModal key="form" connector={form} busy={busy === form.id} onSubmit={(input) => void connect(form, input)} onClose={() => setForm(null)} />}
        {installing && <InstallConnectorModal key="install" onClose={() => setInstalling(false)} onInstalled={() => void reload()} />}
      </AnimatePresence>
    </div>
  );
}

function actionLabel(c: Connector, status: ConnectorStatus): Key {
  if (status.state === "needs_auth") return "apps.signIn";
  if (status.state === "paused") return "apps.turnOn";
  if (c.setup.type === "channel") return "apps.setUp";
  if (connectNeeds(c).folder) return "apps.chooseFolder";
  return "apps.connect";
}

function StatusPill({ status }: { status: ConnectorStatus }) {
  const t = useT();
  switch (status.state) {
    case "connected":
      return <span className="pill accent">{t("apps.status.connected")}</span>;
    case "needs_auth":
      return <span className="pill warn">{t("apps.status.needsAuth")}</span>;
    case "paused":
      return <span className="pill">{t("apps.status.paused")}</span>;
    default:
      return <span className="app-muted">{t("apps.status.notConnected")}</span>;
  }
}

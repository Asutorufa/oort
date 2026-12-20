import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { errorText, mcpServers } from "../../api";
import { channels as channelsApi, type Channel } from "../../api/notifications";
import { plugins as pluginsApi, type Plugin } from "../../api/plugins";
import type { McpServer, McpServerInput } from "../../api/types";
import { LinkIcon } from "../../brand/AppIcons";
import { MenuIcon, Spinner } from "../../brand/Icons";
import { useToast } from "../../components/common/Toast";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { CONNECTORS, connectNeeds, connectedCount, connectorStatus, serverInput, type ConnectInput, type Connector, type ConnectorStatus } from "../../lib/connectors";
import { ConnectFormModal, ConnectorDetailsModal } from "./ConnectorModals";
import { ConnectProgressModal, useLocalConnect } from "./ConnectProgress";
import { ConnectorIcon } from "./ConnectorIcon";
import { InstallConnectorModal } from "./InstallConnectorModal";
import { InstalledApps } from "./InstalledApps";
import { authorizeInPopup } from "./oauthPopup";
import { enter, page, spring, stagger, tap } from "../../lib/motion";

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
  const [installed, setInstalled] = useState<Plugin[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [form, setForm] = useState<Connector | null>(null);
  const [installing, setInstalling] = useState(false);

  const reload = useCallback(async () => {
    const [s, c, p] = await Promise.all([mcpServers.list(), channelsApi.list().catch(() => [] as Channel[]), pluginsApi.list().then((l) => l.plugins).catch(() => [] as Plugin[])]);
    setServers(s);
    setChannels(c);
    setInstalled(p);
  }, []);
  useEffect(() => {
    reload().catch((e) => toast(errorText(e), "error"));
  }, [reload, toast]);

  const statuses = useMemo(() => new Map(CONNECTORS.map((c) => [c.id, connectorStatus(c, servers ?? [], channels)])), [servers, channels]);
  const count = connectedCount([...statuses.values()]);
  // Everything the cards above do not stand for: community connectors and other MCP servers.
  const builtIn = new Set(CONNECTORS.map((c) => c.serverName).filter(Boolean));
  const customServers = (servers ?? []).filter((s) => !builtIn.has(s.name));
  const community = installed.filter((p) => p.source === "git" || p.mcp_servers.length > 0 || p.channels.length > 0);
  const details = CONNECTORS.find((c) => c.id === id) ?? null;
  const name = (c: Connector) => t(`apps.${c.id}.name` as Key);
  const reduced = useReducedMotion() ?? false;
  // Animate the cards in once, when the list first arrives.
  const shown = useRef(false);
  useEffect(() => {
    if (servers) shown.current = true;
  }, [servers]);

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

  const save = async (c: Connector, body: McpServerInput) => {
    const existing = servers?.find((s) => s.name === c.serverName);
    return existing ? await mcpServers.update(existing.id, body) : await mcpServers.create(body);
  };
  // Local cards start once before they are saved: the first start downloads a package (#262).
  const local = useLocalConnect(
    save,
    (c) => {
      void reload().catch(() => undefined);
      toast(t("apps.connectedToast", { name: name(c) }));
    },
    (c, error) => toast(`${name(c)}: ${error}`, "error"),
  );

  const connect = (c: Connector, input: ConnectInput = {}) =>
    run(c, async () => {
      const made = serverInput(c, input);
      if (!made.ok) throw new Error(t(made.error as Key));
      if (c.setup.type === "local") {
        setForm(null);
        void local.start(c, input, made.body);
        return;
      }
      const server = await save(c, made.body);
      if (made.oauth) await authorizeInPopup(server.id);
      setForm(null);
      toast(t("apps.connectedToast", { name: name(c) }));
    });

  const start = (c: Connector, status: ConnectorStatus) => {
    if (c.setup.type === "channel") return navigate("notifications");
    if (status.state === "needs_auth") return run(c, () => authorizeInPopup(status.serverId));
    if (status.state === "paused") return run(c, async () => void (await mcpServers.update(status.serverId, { is_enabled: true })));
    const needs = connectNeeds(c);
    if (needs.url || needs.folder || needs.token || needs.browser) return setForm(c);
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
    <motion.div className="main-view apps-view" variants={page} initial={reduced ? false : "hidden"} animate="shown" exit="exit">
      <header className="chat-top">
        <div className="chat-top-left">
          {onOpenMenu && (
            <button type="button" className="insp-icon mobile-menu-btn" onClick={onOpenMenu} aria-label={t("sidebar.openMenu")}>
              <MenuIcon size={17} />
            </button>
          )}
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

        <motion.section className="apps-grid" aria-busy={servers === null} variants={stagger} initial={!reduced && !shown.current ? "hidden" : false} animate="shown">
          {CONNECTORS.map((c) => {
            const status = statuses.get(c.id) ?? { state: "disconnected" as const };
            const on = status.state === "connected";
            const channel = c.setup.type === "channel";
            return (
              <motion.article key={c.id} className={`app-card ${on ? "on" : ""}`} layout="position" variants={enter} transition={{ layout: spring }}>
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
                      <motion.button type="button" className="btn grow" whileTap={tap} onClick={() => navigate("notifications")}>
                        {t("apps.manage")}
                      </motion.button>
                    ) : (
                      <>
                        <motion.button type="button" className="btn grow" whileTap={tap} onClick={() => navigate("apps", c.id)}>
                          {t("apps.details")}
                        </motion.button>
                        <motion.button type="button" className="btn ghost" whileTap={tap} disabled={busy === c.id} onClick={() => disconnect(c, status)}>
                          {busy === c.id && <Spinner size={13} />}
                          {t("apps.disconnect")}
                        </motion.button>
                      </>
                    )
                  ) : (
                    <motion.button type="button" className="btn primary grow" whileTap={tap} disabled={busy === c.id || servers === null} onClick={() => void start(c, status)}>
                      {busy === c.id && <Spinner size={13} />}
                      {t(actionLabel(c, status))}
                    </motion.button>
                  )}
                </div>
              </motion.article>
            );
          })}
        </motion.section>

        <InstalledApps plugins={community} servers={customServers} onChanged={reload} />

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
        {local.progress && <ConnectProgressModal key="progress" progress={local.progress} onClose={local.close} />}
        {installing && <InstallConnectorModal key="install" onClose={() => setInstalling(false)} onInstalled={() => void reload()} />}
      </AnimatePresence>
    </motion.div>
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

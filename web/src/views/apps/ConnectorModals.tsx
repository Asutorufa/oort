import { useState } from "react";
import type { McpServer } from "../../api/types";
import { CheckIcon, InfoIcon, ShieldIcon } from "../../brand/Icons";
import { Modal } from "../../components/common";
import { Collapse, Switch } from "../../components/ui";
import { WorkspacePathPicker } from "../../components/workspace/WorkspacePathPicker";
import { navigate } from "../../hooks/useHashRoute";
import { useT, type Key } from "../../i18n";
import { connectNeeds, type ConnectInput, type Connector, type ConnectorStatus } from "../../lib/connectors";
import { ConnectorIcon } from "./ConnectorIcon";

/** What a connected app lets the assistant do, in plain language (#255). */
export function ConnectorDetailsModal({
  connector: c,
  status,
  server,
  busy,
  onDisconnect,
  onClose,
}: {
  connector: Connector;
  status: ConnectorStatus;
  server: McpServer | null;
  busy: boolean;
  onDisconnect: () => void;
  onClose: () => void;
}) {
  const t = useT();
  const name = t(`apps.${c.id}.name` as Key);
  const account = server?.oauth?.issuer ? t("apps.account", { issuer: server.oauth.issuer }) : server?.url ?? null;
  return (
    <Modal
      title={
        <span className="app-modal-title">
          <span className="app-icon">
            <ConnectorIcon id={c.id} />
          </span>
          {name}
          {status.state === "connected" && <span className="pill accent">{t("apps.status.connected")}</span>}
        </span>
      }
      subtitle={account}
      onClose={onClose}
    >
      <div className="app-modal">
        <h4>{t("apps.can")}</h4>
        <ul className="app-perms">
          {c.permissions.map((p) => (
            <li key={p.key}>
              <span>{t(p.key as Key)}</span>
              {p.ask ? (
                <span className="pill">{t("apps.alwaysAsk")}</span>
              ) : (
                <span className="app-ok">
                  <CheckIcon size={13} />
                  {t("apps.allowed")}
                </span>
              )}
            </li>
          ))}
        </ul>
        <p className="app-note">
          <ShieldIcon size={14} />
          {t("apps.guardrail")}
        </p>
        <h4>{t("apps.tryAsking")}</h4>
        <div className="app-examples">
          {c.examples.map((k) => (
            <span key={k} className="app-example">
              “{t(k as Key)}”
            </span>
          ))}
        </div>
      </div>
      <div className="modal-actions">
        {server && (
          <button type="button" className="btn ghost" onClick={() => navigate("mcp", server.id)}>
            {t("apps.openAdvanced")}
          </button>
        )}
        <span className="spacer" />
        {status.state !== "disconnected" && (
          <button type="button" className="btn danger-outline" disabled={busy} onClick={onDisconnect}>
            {t("apps.disconnectApp", { name })}
          </button>
        )}
        <button type="button" className="btn primary" onClick={onClose}>
          {t("apps.done")}
        </button>
      </div>
    </Modal>
  );
}

/** Guided input for apps that need a link, a token or a folder before they can connect. */
export function ConnectFormModal({ connector: c, busy, onSubmit, onClose }: { connector: Connector; busy: boolean; onSubmit: (input: ConnectInput) => void; onClose: () => void }) {
  const t = useT();
  const needs = connectNeeds(c);
  const [url, setUrl] = useState("");
  const [token, setToken] = useState("");
  const [folder, setFolder] = useState("");
  const [browserUrl, setBrowserUrl] = useState("");
  const [autoConnect, setAutoConnect] = useState(false);
  const name = t(`apps.${c.id}.name` as Key);
  const remoteBrowser = browserUrl.trim() !== "";
  const ready = (!needs.url || url.trim() !== "") && (!needs.folder || folder.trim() !== "");
  return (
    <Modal title={t("apps.form.title", { name })} subtitle={t(`apps.${c.id}.desc` as Key)} onClose={onClose}>
      <form
        className="app-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) onSubmit({ url, token, folder, browserUrl, autoConnect: autoConnect && !remoteBrowser });
        }}
      >
        {(c.id === "gmail" || c.id === "google_calendar") && (
          <p className="app-note app-guide">
            <InfoIcon size={14} />
            <span>{t(`apps.form.guide.${c.id}`)}</span>
          </p>
        )}
        {needs.url && (
          <label>
            <span>{t("apps.form.url")}</span>
            <input type="url" value={url} placeholder="https://" onChange={(e) => setUrl(e.target.value)} autoFocus />
            <small>{t("apps.form.urlHint", { name })}</small>
          </label>
        )}
        {needs.token && (
          <label>
            <span>{t("apps.form.token")}</span>
            <input type="password" value={token} autoComplete="off" onChange={(e) => setToken(e.target.value)} />
            <small>{t("apps.form.tokenHint")}</small>
          </label>
        )}
        {needs.folder && (
          <div className="app-form-field">
            <span>{t("apps.form.folder")}</span>
            <WorkspacePathPicker value={folder} onChange={setFolder} ariaLabel={t("apps.form.folder")} />
            <small>{t("apps.form.folderHint")}</small>
          </div>
        )}
        {needs.browser && (
          <>
            <p className="app-note app-guide">
              <InfoIcon size={14} />
              <span>{t("apps.form.browser.guide")}</span>
            </p>
            <label>
              <span>{t("apps.form.browserUrl")}</span>
              <input type="url" value={browserUrl} placeholder="http://127.0.0.1:9222" onChange={(e) => setBrowserUrl(e.target.value)} />
              <small>{t("apps.form.browserUrlHint")}</small>
            </label>
            <Collapse open={!remoteBrowser}>
              <div className="app-form-switch">
                <span>
                  <span>{t("apps.form.autoConnect")}</span>
                  <small>{autoConnect ? t("apps.form.autoConnectHint") : t("apps.form.headlessHint")}</small>
                </span>
                <Switch checked={autoConnect} onChange={setAutoConnect} ariaLabel={t("apps.form.autoConnect")} />
              </div>
            </Collapse>
          </>
        )}
        <div className="modal-actions">
          <span className="spacer" />
          <button type="button" className="btn ghost" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={!ready || busy}>
            {t("apps.form.submit")}
          </button>
        </div>
      </form>
    </Modal>
  );
}

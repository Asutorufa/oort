/** Settings → ACP agents, Phase 3 (#126): sign-in methods and client capability delegation. */
import { useState } from "react";
import { errorText } from "../../api";
import { acp, type AcpAgent, type AcpOptions, type AcpProbe } from "../../api/acp";
import { FolderIcon, KeyIcon, Spinner } from "../../brand/Icons";
import { useToast } from "../common/Toast";
import { Field, Toggle } from "../forms";
import { useT } from "../../i18n";

/** The agent's `authMethods`, with Authenticate / Logout (`authenticate`, `logout`). */
export function AcpAuthCard({
  agent,
  probe,
  onProbe,
  className = "ssh-card",
}: {
  agent: AcpAgent;
  probe: AcpProbe | null;
  onProbe: (p: AcpProbe) => void;
  className?: string;
}) {
  const t = useT();
  const toast = useToast();
  const methods = probe?.auth_methods ?? [];
  const [method, setMethod] = useState<string | null>(null);
  const [busy, setBusy] = useState<"auth" | "logout" | null>(null);
  const [error, setError] = useState<string | null>(null);
  if (!probe || (methods.length === 0 && !probe.auth_required)) return null;
  // ACP never reports which method the agent is signed in with, so nothing is preselected: a
  // highlighted card would read as "currently signed in with this".
  const chosen = method;
  const authenticate = async () => {
    if (!chosen) return;
    setBusy("auth");
    setError(null);
    try {
      const r = await acp.authenticate(agent.id, chosen);
      if (!r.ok) setError(r.error ?? t("common.error"));
      else {
        setMethod(null);
        toast(t("acp3.auth.done", { name: agent.name }));
        if (r.probe) onProbe(r.probe);
      }
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };
  const logout = async () => {
    setBusy("logout");
    setError(null);
    try {
      const r = await acp.logout(agent.id);
      if (r.ok) {
        setMethod(null);
        toast(t("acp3.auth.loggedOut", { name: agent.name }));
      }
      else setError(r.error ?? t("common.error"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(null);
    }
  };
  return (
    <section className={`${className} ${probe.auth_required ? "is-warn" : ""}`}>
      <div className="acp-section-head">
        <div className="acp-section-title">
          <h2 className="acp3-head">
            <KeyIcon size={14} />
            {t("acp3.auth.title")}
          </h2>
          <p>{probe.auth_required ? t("acp3.auth.required") : t("acp3.auth.signedIn")}</p>
          {methods.length > 0 && <p className="ssh-muted">{t("acp3.auth.pick")}</p>}
        </div>
        <div className="acp-section-actions">
          <button type="button" className="btn small primary" disabled={!!busy || !chosen} onClick={() => void authenticate()}>
            {busy === "auth" ? <Spinner size={12} /> : <KeyIcon size={12} />}
            {t("acp3.auth.authenticate")}
          </button>
          {probe.capabilities.logout && (
            <button type="button" className="btn small" disabled={!!busy} onClick={() => void logout()}>
              {busy === "logout" && <Spinner size={12} />}
              {t("acp3.auth.logout")}
            </button>
          )}
        </div>
      </div>
      {busy === "auth" && <div className="ssh-probe-wait">{t("acp3.auth.waiting")}</div>}
      {methods.length === 0 ? (
        <div className="ssh-muted">{t("acp3.auth.none")}</div>
      ) : (
        <div className="acp3-methods" role="radiogroup" aria-label={t("acp3.auth.methods")}>
          {methods.map((m) => {
            const terminal = m.type === "terminal";
            const on = !terminal && m.id === chosen;
            return (
              <button
                key={m.id}
                type="button"
                role="radio"
                aria-checked={on}
                disabled={terminal}
                className={`acp3-method ${on ? "on" : ""}`}
                onClick={() => setMethod(m.id)}
              >
                <b>{m.name}</b>
                <span className="mono ssh-muted">
                  id: {m.id}
                  {terminal ? ` · ${t("acp3.auth.terminal")}` : ""}
                </span>
                {m.description && <span className="ssh-muted">{m.description}</span>}
              </button>
            );
          })}
        </div>
      )}
      {error && <p className="ssh-diag-msg mono">{error}</p>}
    </section>
  );
}

/** What Oort offers in `initialize` (terminal/*, fs/*) and the SSH reverse tunnel. */
export function AcpClientCapsCard({
  options,
  setOpt,
  ssh,
  probe,
  className = "ssh-card",
}: {
  options: AcpOptions;
  setOpt: <K extends keyof AcpOptions>(k: K, v: AcpOptions[K]) => void;
  ssh: boolean;
  probe: AcpProbe | null;
  className?: string;
}) {
  const t = useT();
  const c = probe?.ok ? probe.capabilities : null;
  const advertised: [string, boolean | undefined][] = c
    ? [
        ["sessionCapabilities.list", c.list],
        ["sessionCapabilities.fork", c.fork],
        ["sessionCapabilities.resume", c.resume],
        ["promptCapabilities.audio", c.audio],
        ["embeddedContext", c.embedded_context],
      ]
    : [];
  return (
    <section className={className}>
      <div className="acp-section-head">
        <div className="acp-section-title">
          <h2>{t("acp3.caps.title")}</h2>
          <p>{t("acp3.caps.sub")}</p>
        </div>
      </div>
      <div className="acp-delegation-grid">
        <div className="acp-toggle-tile">
          <Toggle checked={options.delegate_terminal} onChange={(v) => setOpt("delegate_terminal", v)} label={t("acp3.caps.terminal")} description={t("acp3.caps.terminalHint")} />
        </div>
        <div className="acp-toggle-tile">
          <Toggle checked={options.delegate_fs} onChange={(v) => setOpt("delegate_fs", v)} label={t("acp3.caps.fs")} description={t("acp3.caps.fsHint")} />
        </div>
      </div>
      {ssh && (
        <div className="acp-recessed-panel">
          <Toggle
            checked={options.ssh_reverse_mcp}
            disabled={!options.expose_oort_internal_mcp}
            onChange={(v) => setOpt("ssh_reverse_mcp", v)}
            label={t("acp3.caps.ssh")}
            description={t("acp3.caps.sshHint")}
          />
          {options.ssh_reverse_mcp && (
            <Field label={t("acp3.caps.sshPort")} hint={t("acp3.caps.sshPortHint")}>
              <input
                className="mono"
                inputMode="numeric"
                value={options.ssh_reverse_port ? String(options.ssh_reverse_port) : ""}
                onChange={(e) => {
                  const n = Number(e.target.value.replace(/\D/g, ""));
                  setOpt("ssh_reverse_port", n > 0 && n < 65536 ? n : null);
                }}
              />
            </Field>
          )}
        </div>
      )}
      {advertised.length > 0 && (
        <div className="acp-advertised-row">
          <span className="acp-advertised-label">{t("acp3.caps.advertised")}</span>
          {advertised.map(([name, on]) => (
            <span key={name} className={`acp-cap ${on ? "on" : ""}`}>
              {name}
            </span>
          ))}
        </div>
      )}
    </section>
  );
}

/** "Agent sessions" button for agents that support `session/list`. */
export function AcpSessionsButton({ probe, onOpen }: { probe: AcpProbe | null; onOpen: () => void }) {
  const t = useT();
  if (!probe?.capabilities.list) return null;
  return (
    <button type="button" className="btn small" onClick={onOpen}>
      <FolderIcon size={12} />
      {t("acp3.sessions.open")}
    </button>
  );
}

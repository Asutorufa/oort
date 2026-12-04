/** Chat-side pieces of ACP Phase 3 (#126): the sign-in banner, tool call locations, and the
 * header's Sessions / Fork buttons. */
import { createContext, useContext, useEffect, useState } from "react";
import { errorText } from "../../api";
import { acp, type AcpAgent } from "../../api/acp";
import { BranchIcon, FolderIcon, KeyIcon, PinIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";

/** Opens a workspace file from a tool call location (path, optional line). */
export const ToolLocationContext = createContext<((path: string, line?: number) => void) | null>(null);

interface Location {
  path: string;
  line?: number;
}

/** The files a tool call touches (`acp_locations`), each a link to the workspace viewer. */
export function ToolLocations({ args }: { args: unknown }) {
  const t = useT();
  const open = useContext(ToolLocationContext);
  const locs = (args as { acp_locations?: Location[] } | null)?.acp_locations;
  if (!Array.isArray(locs) || locs.length === 0) return null;
  return (
    <div className="acp3-locations">
      <span className="label">{t("acp3.locations")}</span>
      {locs.map((l, i) => {
        const label = `${l.path}${l.line != null ? `:${l.line}` : ""}`;
        return open ? (
          <button key={i} type="button" className="acp3-loc mono" title={label} onClick={() => open(l.path, l.line)}>
            <PinIcon size={11} />
            {label}
          </button>
        ) : (
          <span key={i} className="acp3-loc mono">
            <PinIcon size={11} />
            {label}
          </span>
        );
      })}
    </div>
  );
}

/** Shown over a failed ACP chat whose agent answered `auth_required`: sign in, then retry. */
export function AcpAuthBanner({ agentId, onRetry }: { agentId: string; onRetry: () => Promise<void> }) {
  const t = useT();
  const [agent, setAgent] = useState<AcpAgent | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    acp.get(agentId).then(setAgent, () => {});
  }, [agentId]);
  const methods = (agent?.probe?.auth_methods ?? []).filter((m) => (m.type ?? "agent") === "agent");
  const signIn = async (methodId: string) => {
    setBusy(true);
    setError(null);
    try {
      const r = await acp.authenticate(agentId, methodId);
      if (r.ok) await onRetry();
      else setError(r.error ?? t("common.error"));
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="acp3-auth-banner" role="alert">
      <KeyIcon size={16} />
      <div className="acp3-auth-text">
        <b>{t("acp3.auth.banner", { name: agent?.name ?? "ACP agent" })}</b>
        <span className="ssh-muted">{error ?? t("acp3.auth.bannerSub")}</span>
        {methods.length > 0 && <span className="mono ssh-muted">authMethods: {methods.map((m) => m.id).join(", ")}</span>}
      </div>
      <span className="spacer" />
      {methods.slice(0, 2).map((m) => (
        <button key={m.id} type="button" className="btn small primary" disabled={busy} onClick={() => void signIn(m.id)}>
          {busy ? <Spinner size={12} /> : <KeyIcon size={12} />}
          {methods.length > 1 ? m.name : t("acp3.auth.authenticate")}
        </button>
      ))}
    </section>
  );
}

/** "session/list" and "Fork (session/fork)" in the chat header. */
export function AcpSessionButtons({ canList, canFork, compact, onList, onFork }: { canList: boolean; canFork: boolean; compact?: boolean; onList: () => void; onFork: () => Promise<void> }) {
  const t = useT();
  const [forking, setForking] = useState(false);
  return (
    <>
      {canList && (
        <button type="button" className="acp3-head-btn" title={t("acp3.sessions.open")} onClick={onList}>
          <FolderIcon size={12} />
          {!compact && <span>session/list</span>}
        </button>
      )}
      {canFork && (
        <button
          type="button"
          className="acp3-head-btn"
          title={t("acp3.forkTitle")}
          disabled={forking}
          onClick={async () => {
            setForking(true);
            try {
              await onFork();
            } finally {
              setForking(false);
            }
          }}
        >
          {forking ? <Spinner size={12} /> : <BranchIcon size={12} />}
          {!compact && <span>{t("acp3.fork")}</span>}
        </button>
      )}
    </>
  );
}

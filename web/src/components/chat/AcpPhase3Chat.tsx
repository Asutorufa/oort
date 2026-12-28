/** Chat-side pieces of ACP Phase 3 (#126): the sign-in banner, tool call locations, and the
 * header's Sessions / Fork buttons. */
import { createContext, useContext, useEffect, useState } from "react";
import { attachmentUrl, errorText } from "../../api";
import { acp, type AcpAgent } from "../../api/acp";
import { HistoryIcon, ImageIcon, KeyIcon, PinIcon, Spinner } from "../../brand/Icons";
import { useT } from "../../i18n";
import type { Delivered } from "../attachments/deliverables";
import { useLightboxGallery } from "./Lightbox";

/** Opens a workspace file from a tool call or Markdown link (path, optional line). Returns false when outside the workspace. */
export const ToolLocationContext = createContext<((path: string, line?: number) => boolean | void) | null>(null);

interface Location {
  path: string;
  line?: number;
}

function matchImageAttachment(path: string, attachments?: Delivered[]): Delivered | undefined {
  if (!attachments || attachments.length === 0) return undefined;
  const images = attachments.filter((f) => f.mime_type.startsWith("image/"));
  if (images.length === 0) return undefined;
  const exact = images.find((f) => f.source_path === path);
  if (exact) return exact;
  const base = path.split(/[/\\]/).pop();
  return base ? images.find((f) => f.filename === base) : undefined;
}

/** The files a tool call touches (`acp_locations`), each a link to the workspace viewer or image lightbox. */
export function ToolLocations({ args, attachments }: { args: unknown; attachments?: Delivered[] }) {
  const t = useT();
  const open = useContext(ToolLocationContext);
  const openLightbox = useLightboxGallery();
  const locs = (args as { acp_locations?: Location[] } | null)?.acp_locations;
  if (!Array.isArray(locs) || locs.length === 0) return null;
  return (
    <div className="acp3-locations">
      <span className="label">{t("acp3.locations")}</span>
      {locs.map((l, i) => {
        const label = `${l.path}${l.line != null ? `:${l.line}` : ""}`;
        const image = matchImageAttachment(l.path, attachments);
        if (image && openLightbox) {
          return (
            <button key={i} type="button" className="acp3-loc mono" title={label} onClick={() => openLightbox(attachmentUrl(image.attachment_id))}>
              <ImageIcon size={11} />
              {label}
            </button>
          );
        }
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
      <div className="acp3-auth-actions">
        {methods.slice(0, 2).map((m) => (
          <button key={m.id} type="button" className="btn small primary" disabled={busy} onClick={() => void signIn(m.id)}>
            {busy ? <Spinner size={12} /> : <KeyIcon size={12} />}
            {methods.length > 1 ? m.name : t("acp3.auth.authenticate")}
          </button>
        ))}
      </div>
    </section>
  );
}

/** `session/list` in the header's context row: discover and import the agent's sessions (#126). */
export function AcpSessionListButton({ onList }: { onList: () => void }) {
  const t = useT();
  return (
    <button type="button" className="ctx-item" title={t("acp3.sessions.open")} onClick={onList}>
      <HistoryIcon size={13} />
      <span>session/list</span>
    </button>
  );
}

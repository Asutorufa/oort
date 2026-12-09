import { useState } from "react";
import type { AcpPermissionOption } from "../../api/acp";
import type { PendingApproval } from "../../api/types";
import { BotIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { DiffView } from "../../widgets/ApprovalDiff";
import { JsonView } from "../common";
import { ToolLocations } from "./AcpPhase3Chat";

/** The fields the ACP runner adds to an approval preview (#118). */
interface AcpPreviewExtra {
  kind: string;
  title?: string | null;
  acp_kind?: string | null;
  acp_options?: AcpPermissionOption[];
  path?: string;
  created?: boolean;
  diff?: string;
  command?: string;
  locations?: { path: string; line?: number }[];
  fs_scope?: string | null;
}

export function acpPreviewOf(p: PendingApproval): AcpPreviewExtra | null {
  const pv = p.preview as AcpPreviewExtra | undefined;
  return pv && Array.isArray(pv.acp_options) ? pv : null;
}

/**
 * An ACP agent's `session/request_permission`: what it wants to do and the agent's own options
 * (Deny / Allow always / Allow once). The decision goes back as an answer naming the option kind.
 */
export function AcpApprovalCard({
  pending,
  agent,
  onAnswer,
}: {
  pending: PendingApproval;
  agent: string;
  onAnswer: (callId: string, content: string) => Promise<void>;
}) {
  const t = useT();
  const pv = acpPreviewOf(pending);
  const [decided, setDecided] = useState<"allowed" | "denied" | null>(null);
  const [busy, setBusy] = useState(false);
  const options = pv?.acp_options ?? [];
  const has = (k: AcpPermissionOption["kind"]) => options.some((o) => o.kind === k);
  const act = async (kind: string, outcome: "allowed" | "denied") => {
    setBusy(true);
    try {
      await onAnswer(pending.call.id, kind);
      setDecided(outcome);
    } catch {
      setBusy(false);
    }
  };
  const off = busy || !!decided;
  const title = pv?.title || pending.call.name;
  return (
    <section className="widget widget-approval" data-pending={decided ? undefined : ""}>
      <header className="widget-head">
        <div className="widget-titles">
          <h4 className="ssh-approval-head">
            <span className="ssh-approval-icon">
              <BotIcon size={15} />
            </span>
            {t("acp.permission.title", { agent })}
          </h4>
          <p className="widget-sub">{t("acp.permission.sub")}</p>
        </div>
        <span className="spacer" />
        <span className={`pill ${decided === "allowed" ? "ok" : decided ? "danger" : "warn"}`} aria-live="polite">
          {t(decided === "allowed" ? "approval.approved" : decided ? "approval.denied" : "approval.pending")}
        </span>
      </header>
      <div className="widget-body">
        <div className="acp-approval-meta">
          {pv?.acp_kind && <span className="pill">{pv.acp_kind}</span>}
          <b>{title}</b>
          <code className="chip mono">{pending.call.id}</code>
        </div>
        {pv?.kind === "diff" && pv.diff != null ? (
          <>
            <div className="diff-meta">
              <code className="chip">{pv.path}</code>
              {pv.created && <span className="pill">{t("approval.newFile")}</span>}
            </div>
            <DiffView diff={pv.diff || t("approval.noChanges")} />
          </>
        ) : pv?.kind === "command" && pv.command ? (
          <div className="cmd-block">
            <pre>{pv.command}</pre>
          </div>
        ) : (
          Object.keys(pending.call.arguments ?? {}).length > 0 && <JsonView value={pending.call.arguments} />
        )}
        <ToolLocations args={{ acp_locations: pv?.locations }} />
      </div>
      <div className="decision">
        {pv?.fs_scope && <span className="acp3-fs-scope mono">{t("acp3.fsScope", { root: pv.fs_scope })}</span>}
        <span className="spacer" />
        <button className="btn" disabled={off} onClick={() => void act(has("reject_once") ? "reject_once" : "reject_always", "denied")}>
          {t("acp.deny")}
        </button>
        {has("allow_always") && (
          <button className="btn" disabled={off} onClick={() => void act("allow_always", "allowed")}>
            {t("acp.allowAlways")}
          </button>
        )}
        <button className="btn primary" disabled={off || !(has("allow_once") || options.length === 0)} onClick={() => void act("allow_once", "allowed")}>
          {t("acp.allowOnce")}
        </button>
      </div>
    </section>
  );
}

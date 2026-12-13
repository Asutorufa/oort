import { useState } from "react";
import type { ApprovalPreview, PendingApproval } from "../../../api/types";
import { ChevronRightIcon, ShieldIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import { Collapse } from "../../ui";
import { DecisionFooter } from "../Decision";

type PluginPreview = Extract<ApprovalPreview, { kind: "plugin" }>;

const SIGN = { added: "+", modified: "~" };

/**
 * Approval of `save_plugin` (#43). Always asked for, whatever the approval mode: a plugin's
 * commands run on this machine, so the new and changed ones come first.
 */
export function SavePluginCard({ pending, preview, onApprove, onDeny }: { pending: PendingApproval; preview: PluginPreview; onApprove: () => Promise<void>; onDeny: (reason: string) => Promise<void> }) {
  const t = useT();
  const [decided, setDecided] = useState<"approved" | "denied" | null>(null);
  const fresh = preview.commands.filter((c) => c.status === "added" || c.status === "changed");
  return (
    <section className="pg-approval" aria-label={t("plug.approvalLabel")} data-pending={decided ? undefined : ""}>
      <header>
        <span className="pg-approval-icon">
          <ShieldIcon size={17} />
        </span>
        <div className="pg-approval-title">
          <div>
            <b>{t("plug.approveTitle", { tool: pending.call.name })}</b>
            <span className="mono pg-ask">ALWAYS_ASK</span>
          </div>
          <p className="mono" title={preview.dir}>
            <span>{preview.dir}/</span> <span>({t("plug.confined")})</span>
          </p>
        </div>
        <span className={`au-pill mono ${decided === "denied" || !preview.valid ? "danger" : ""}`} aria-live="polite">
          {decided ? t(decided === "approved" ? "approval.approved" : "approval.denied") : t(preview.valid ? "plug.schemaValid" : "plug.schemaInvalid")}
        </span>
      </header>
      {preview.error && <p className="au-error mono">{preview.error}</p>}
      {fresh.length > 0 && (
        <div className="pg-commands">
          <div className="pg-commands-head">
            <span>{t(preview.exists ? "plug.commandsChanged" : "plug.commandsAdded")}</span>
            <span className="mono">{t("plug.commandCount", { count: fresh.length })}</span>
          </div>
          {fresh.map((c, i) => (
            <div key={i} className="mono pg-command">
              <b>[[{c.section}]]</b> {c.command}
              {c.note ? ` (${c.note})` : ""}
            </div>
          ))}
        </div>
      )}
      <div className="pg-files">
        {preview.files.map((f) => (
          <FileLine key={f.path} file={f} id={preview.plugin_id} />
        ))}
        {!preview.files.length && <span className="mono au-muted">{t("plug.noChanges")}</span>}
      </div>
      <footer>
        <span className="mono au-muted">{t("plug.reloadNote")}</span>
        <DecisionFooter
          plain
          disabled={!!decided}
          canApprove={preview.valid}
          approveLabel={t("plug.approveReload")}
          onApprove={async () => {
            await onApprove();
            setDecided("approved");
          }}
          onDeny={async (reason) => {
            await onDeny(reason);
            setDecided("denied");
          }}
        />
      </footer>
    </section>
  );
}

/** One file of the plugin; opens to its text, and for a changed file to the text before it. */
function FileLine({ file, id }: { file: PluginPreview["files"][number]; id: string }) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const note = file.path === "oort-plugin.toml" ? `id = "${id}"` : t("plug.lines", { count: file.lines });
  return (
    <div className={`mono pg-file ${file.status}`}>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        <span>
          {SIGN[file.status]} {file.path} ({note})
        </span>
        <ChevronRightIcon size={13} />
      </button>
      <Collapse open={open}>
        {file.old != null && <pre className="pg-old">{file.old}</pre>}
        {file.new != null && <pre>{file.new}</pre>}
      </Collapse>
    </div>
  );
}

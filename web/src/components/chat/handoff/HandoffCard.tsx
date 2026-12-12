import { useContext, useState } from "react";
import { ArrowUpRightIcon, ChevronDown, ShareIcon, UndoIcon } from "../../../brand/Icons";
import { navigate } from "../../../hooks/useHashRoute";
import { useT } from "../../../i18n";
import { element, type HandoffBlock } from "../../../lib/hostBlocks";
import { Collapse } from "../../ui";
import { Markdown } from "../LazyMarkdown";
import { FileChip } from "../plan/PlanStepRow";
import { HandoffPeersContext } from "./context";
import { backendName, changedFiles } from "./shared";

/** A handoff's brief or result inside the conversation (#200), in place of its raw markup. */
export function HandoffCard({ block }: { block: HandoffBlock }) {
  const t = useT();
  const { titles, openFile } = useContext(HandoffPeersContext);
  const returned = block.kind === "return";
  const [open, setOpen] = useState(returned);
  const title = titles.get(block.from) ?? t("common.untitled");
  const changes = element(block.body, "changes");
  const files = changedFiles(block.body);
  const summary = element(block.body, "summary")?.text;
  const checks = element(block.body, "verification")?.text;
  const items = element(block.body, "open_items")?.text;
  const goal = element(block.body, "goal")?.text;
  const structured = returned && summary !== undefined;
  return (
    <section className="ho-card">
      <header>
        <span className="ho-card-icon">{returned ? <UndoIcon size={13} /> : <ShareIcon size={13} />}</span>
        <span className="ho-card-title">{t(returned ? "handoff.returnedFrom" : "handoff.receivedFrom", { child: title, from: title })}</span>
        <span className="plan-pill-s accent mono">{returned ? backendName(block.attrs.backend) : `${backendName(block.attrs.source_backend)} → ${backendName(block.attrs.target_backend)}`}</span>
        {changes?.attrs.additions !== undefined && (
          <span className="plan-pill-s mono">
            <i className="good">+{changes.attrs.additions}</i> <i className="bad-diff">-{changes.attrs.deletions}</i>
          </span>
        )}
        <span className="spacer" />
        <button type="button" className={`plan-fold ${open ? "open" : ""}`} aria-expanded={open} onClick={() => setOpen((o) => !o)}>
          <span>{t(open ? "handoff.hideBrief" : "handoff.showBrief")}</span>
          <ChevronDown size={13} />
        </button>
      </header>
      {!returned && goal && !open && <p className="ho-card-goal">{goal}</p>}
      <Collapse open={open}>
        <div className="ho-card-body">
          {structured ? (
            <>
              <Markdown text={summary} />
              {files.length > 0 && (
                <div className="plan-chips" aria-label={t("handoff.changed")}>
                  {files.map((f) => (
                    <FileChip key={f} path={f} onOpen={openFile} />
                  ))}
                </div>
              )}
              {checks && (
                <div className="ho-card-section">
                  <b>{t("handoff.verification")}</b>
                  <Markdown text={checks} />
                </div>
              )}
              {items && !/^none( reported)?\.?$/i.test(items) && (
                <div className="ho-card-section">
                  <b>{t("handoff.openItems")}</b>
                  <Markdown text={items} />
                </div>
              )}
            </>
          ) : (
            <pre className="ho-card-raw">{block.body}</pre>
          )}
          <button type="button" className="text-btn ho-card-open" onClick={() => navigate("chat", block.from)}>
            {t("handoff.trace")}
            <ArrowUpRightIcon size={12} />
          </button>
        </div>
      </Collapse>
    </section>
  );
}

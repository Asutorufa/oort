import { AnimatePresence } from "motion/react";
import type { KeyboardEvent } from "react";
import type { ApprovalRule } from "../../api/approvalRules";
import { CheckIcon, XIcon } from "../../brand/Icons";
import { Fold } from "../../components/ui";
import { useI18n, useT } from "../../i18n";

function ActionPill({ action }: { action: ApprovalRule["action"] }) {
  const t = useT();
  const allow = action === "allow";
  return (
    <span className={allow ? "approvals-pill-allow" : "approvals-pill-deny"}>
      {allow ? <CheckIcon size={12} /> : <XIcon size={12} />}
      <span>{t(allow ? "approvals.action.allow" : "approvals.action.deny")}</span>
    </span>
  );
}

/** The rules: a table, or cards on phones. A rule opens in the dialog that edits or deletes it. */
export function RuleList({ rules, onOpen }: { rules: ApprovalRule[]; onOpen: (rule: ApprovalRule) => void }) {
  const { t, fmt } = useI18n();
  const opens = (rule: ApprovalRule) => ({
    tabIndex: 0,
    title: t("approvals.editRule"),
    onClick: () => onOpen(rule),
    onKeyDown: (e: KeyboardEvent) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      e.preventDefault();
      onOpen(rule);
    },
  });
  const scope = (rule: ApprovalRule) => t(rule.scope === "workspace" ? "approvals.scope.workspace" : "approvals.scope.global");
  const empty = rules.length === 0 && (
    <Fold key="empty">
      <p className="approvals-none">{t("approvals.noRules")}</p>
    </Fold>
  );

  return (
    <>
      <div className="approvals-table" role="table" aria-label={t("nav.approvals")}>
        <AnimatePresence initial={false}>
          {rules.length > 0 && (
            <Fold key="head">
              <div className="approvals-tr is-head" role="row">
                <span role="columnheader">{t("approvals.scope")}</span>
                <span role="columnheader">{t("approvals.action")}</span>
                <span role="columnheader">{t("approvals.toolName")}</span>
                <span role="columnheader">{t("approvals.pattern")}</span>
                <span role="columnheader">{t("approvals.note")}</span>
              </div>
            </Fold>
          )}
          {rules.map((rule) => (
            <Fold key={rule.id}>
              <div className="approvals-tr" role="row" {...opens(rule)}>
                <span role="cell" className="approvals-scope-cell">
                  {scope(rule)}
                </span>
                <span role="cell">
                  <ActionPill action={rule.action} />
                </span>
                <span role="cell" className="approvals-mono">
                  {rule.tool_name}
                </span>
                <span role="cell" className="approvals-mono">
                  {rule.match_type}: {rule.pattern}
                </span>
                <span role="cell" className="approvals-note-cell">
                  {rule.note || (rule.workspace_root ?? "—")}
                  {rule.hit_count > 0 && (
                    <span className="muted">
                      {" "}
                      · {t("approvals.hits", { count: rule.hit_count })}
                      {rule.last_used_at ? ` · ${fmt.relative(Date.parse(rule.last_used_at))}` : ""}
                    </span>
                  )}
                </span>
              </div>
            </Fold>
          ))}
          {empty}
        </AnimatePresence>
      </div>

      <div className="approvals-mobile-cards">
        <AnimatePresence initial={false}>
          {rules.map((rule) => (
            <Fold key={rule.id}>
              <div className="approvals-mcard" role="button" {...opens(rule)}>
                <div className="approvals-mcard-top">
                  <ActionPill action={rule.action} />
                  <span className="approvals-mcard-meta">{scope(rule)}</span>
                </div>
                <div className="approvals-mcard-pattern">
                  {rule.tool_name} · {rule.match_type}: {rule.pattern}
                </div>
                {rule.note && <div className="approvals-mcard-meta">{rule.note}</div>}
              </div>
            </Fold>
          ))}
          {empty}
        </AnimatePresence>
      </div>
    </>
  );
}

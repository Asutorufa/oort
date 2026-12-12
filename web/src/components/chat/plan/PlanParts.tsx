import { useState } from "react";
import { AlertIcon, CheckIcon, CopyIcon } from "../../../brand/Icons";
import { useT } from "../../../i18n";
import type { ProposedPlan } from "../../../lib/plan";
import { Inline } from "../../../widgets/Inline";
import { copyText } from "../../common";

export function CopyPlanButton({ text }: { text: () => string }) {
  const t = useT();
  const [copied, setCopied] = useState(false);
  return (
    <button
      type="button"
      className="plan-tool icon"
      aria-label={t("plan.copy")}
      title={t("plan.copy")}
      onClick={() => {
        void copyText(text());
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1500);
      }}
    >
      {copied ? <CheckIcon size={14} /> : <CopyIcon size={14} />}
    </button>
  );
}

/** Risks and what is left out, as one strip. */
export function PlanCaveats({ plan }: { plan: ProposedPlan }) {
  const t = useT();
  const risks = plan.risks_and_assumptions ?? [];
  const out = plan.out_of_scope ?? [];
  if (!risks.length && !out.length) return null;
  return (
    <div className="plan-caveats">
      {risks.length > 0 && (
        <div className="plan-risks">
          <AlertIcon size={13} />
          <span>
            <b>{t("plan.risks")}</b> <Inline text={risks.join(" · ")} />
          </span>
        </div>
      )}
      {out.length > 0 && (
        <div className="plan-out">
          <b>{t("plan.outOfScope")}</b> <Inline text={out.join(" · ")} />
        </div>
      )}
    </div>
  );
}

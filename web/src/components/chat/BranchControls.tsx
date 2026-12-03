import { useCallback, useMemo, useRef, useState } from "react";
import type { BranchPoint, Provider, Vendor } from "../../api/types";
import { ChevronDown, ChevronLeftIcon, ChevronRightIcon, RefreshIcon } from "../../brand/Icons";
import { ProviderIcon } from "../../brand/ProviderIcon";
import { useT } from "../../i18n";
import { Popover } from "../ui";

/**
 * Compact inline `< k / N >` branch switcher pill with hover model tooltip (#96).
 */
export function BranchSwitcher({
  point,
  disabled,
  onSwitch,
  compact = false,
}: {
  point: BranchPoint;
  disabled?: boolean;
  onSwitch: (targetSessionId: string, forkPointSeq: number) => Promise<void>;
  compact?: boolean;
}) {
  const t = useT();
  const [busy, setBusy] = useState(false);
  const total = point.branches.length;
  if (total < 2) return null;
  const idx = Math.max(0, Math.min(total - 1, point.active_index));
  const current = point.branches[idx];

  const go = async (nextIdx: number) => {
    if (busy || disabled || nextIdx < 0 || nextIdx >= total || nextIdx === idx) return;
    setBusy(true);
    try {
      await onSwitch(point.branches[nextIdx].session_id, point.fork_point_seq);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`branch-switcher-wrap ${compact ? "compact" : ""}`}>
      {current && (
        <div className="branch-tooltip" role="tooltip">
          <span className="mono">{current.model}</span>
          <span className="branch-tooltip-sub"> · {t("branch.of", { current: idx + 1, total })}</span>
        </div>
      )}
      <div className="branch-switcher">
        <button
          type="button"
          className="branch-step-btn"
          disabled={busy || disabled || idx <= 0}
          aria-label={t("branch.prev")}
          onClick={() => void go(idx - 1)}
        >
          <ChevronLeftIcon size={12} />
        </button>
        <span className="branch-counter">
          {idx + 1} / {total}
        </span>
        <button
          type="button"
          className="branch-step-btn"
          disabled={busy || disabled || idx >= total - 1}
          aria-label={t("branch.next")}
          onClick={() => void go(idx + 1)}
        >
          <ChevronRightIcon size={12} />
        </button>
      </div>
    </div>
  );
}

export interface RegenerateOption {
  providerId?: string;
  providerLabel: string;
  vendor: Vendor | "mock";
  model: string;
  isCurrent: boolean;
}

/**
 * Lightweight ghost split Regenerate button + "Regenerate with..." quick model picker popover (#96).
 */
export function RegenerateSplitButton({
  currentModel,
  currentProviderId,
  currentVendor,
  providers,
  models,
  disabled,
  onRegenerate,
}: {
  currentModel: string;
  currentProviderId?: string;
  currentVendor: Vendor | "mock";
  providers: Provider[];
  models: string[];
  disabled?: boolean;
  onRegenerate: (opts?: { provider?: string; model?: string }) => Promise<void>;
}) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const anchor = useRef<HTMLButtonElement>(null);
  const close = useCallback(() => setOpen(false), []);

  const options = useMemo<RegenerateOption[]>(() => {
    const out: RegenerateOption[] = [];
    const seen = new Set<string>();
    const push = (opt: RegenerateOption) => {
      const key = `${opt.providerId ?? ""}::${opt.model}`;
      if (!opt.model || seen.has(key)) return;
      seen.add(key);
      out.push(opt);
    };

    const curProvider = providers.find((p) => p.id === currentProviderId);
    push({
      providerId: currentProviderId,
      providerLabel: curProvider?.name ?? t("branch.currentModel"),
      vendor: curProvider ? (curProvider.kind === "mock" ? "mock" : curProvider.vendor) : currentVendor,
      model: currentModel,
      isCurrent: true,
    });

    // Other configured providers' default models
    for (const p of providers) {
      if (!p.default_model) continue;
      push({
        providerId: p.id,
        providerLabel: p.name,
        vendor: p.kind === "mock" ? "mock" : p.vendor,
        model: p.default_model,
        isCurrent: p.id === currentProviderId && p.default_model === currentModel,
      });
    }

    // Additional models from the current provider (cap so menu stays crisp)
    for (const m of models.slice(0, 8)) {
      push({
        providerId: currentProviderId,
        providerLabel: curProvider?.name ?? "",
        vendor: curProvider ? (curProvider.kind === "mock" ? "mock" : curProvider.vendor) : currentVendor,
        model: m,
        isCurrent: m === currentModel,
      });
    }
    return out;
  }, [currentModel, currentProviderId, currentVendor, providers, models, t]);

  const run = async (opts?: { provider?: string; model?: string }) => {
    if (busy || disabled) return;
    setOpen(false);
    setBusy(true);
    try {
      await onRegenerate(opts);
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={`regen-split ${open ? "open" : ""}`}>
      <button
        type="button"
        className="regen-main-btn"
        disabled={busy || disabled}
        onClick={() => void run()}
        title={t("branch.regenerate")}
      >
        <RefreshIcon size={12} />
        <span>{t("branch.regenerate")}</span>
      </button>
      <button
        ref={anchor}
        type="button"
        className="regen-caret-btn"
        disabled={busy || disabled}
        aria-label={t("branch.regenerateWithModel")}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <ChevronDown size={11} />
      </button>
      <Popover open={open} anchor={anchor} onClose={close} align="start" className="regen-popover">
        <div className="regen-popover-head">
          <span>{t("branch.regenerateWith")}</span>
          <span className="mono">{t("branch.newBranch")}</span>
        </div>
        <div className="regen-popover-list" role="menu" aria-label={t("branch.regenerateWithModel")}>
          {options.map((opt) => (
            <button
              key={`${opt.providerId ?? "cur"}:${opt.model}`}
              type="button"
              role="menuitem"
              className={`regen-option ${opt.isCurrent ? "current" : ""}`}
              onClick={() =>
                void run(
                  opt.isCurrent
                    ? undefined
                    : {
                        provider: opt.providerId,
                        model: opt.model,
                      },
                )
              }
            >
              <span className="regen-option-left">
                <ProviderIcon vendor={opt.vendor} size={13} />
                <span className="mono regen-option-model">{opt.model}</span>
              </span>
              <span className={`regen-option-tag ${opt.isCurrent ? "accent" : ""}`}>
                {opt.isCurrent ? t("branch.currentModel") : opt.providerLabel}
              </span>
            </button>
          ))}
        </div>
      </Popover>
    </div>
  );
}

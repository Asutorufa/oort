import { motion } from "motion/react";
import { useEffect, type ReactNode } from "react";
import { TrashIcon, XIcon } from "../../brand/Icons";
import { currentLocale, translate } from "../../i18n";
import { backdrop, dialog } from "../../lib/motion";

export type Tone = "ok" | "warn" | "error" | "info" | "muted";

export function Badge({ tone = "muted", children, title }: { tone?: Tone; children: ReactNode; title?: string }) {
  return (
    <span className={`badge ${tone}`} title={title}>
      {children}
    </span>
  );
}

const STATUS_TONE: Record<string, Tone> = {
  idle: "ok",
  running: "info",
  needs_approval: "warn",
  halted: "error",
};

export function StatusBadge({ status }: { status: string }) {
  return <Badge tone={STATUS_TONE[status] ?? "muted"}>{status.replace("_", " ")}</Badge>;
}

export function Dot({ tone, title }: { tone: Tone; title?: string }) {
  return <span className={`dot ${tone}`} title={title} />;
}

export function ErrorBar({ error, onDismiss }: { error: string | null; onDismiss?: () => void }) {
  if (!error) return null;
  return (
    <div className="error-bar" role="alert">
      <span>{error}</span>
      {onDismiss && (
        <button className="ghost" onClick={onDismiss} aria-label={translate(currentLocale(), "common.dismiss")}>
          ✕
        </button>
      )}
    </div>
  );
}

/** Render inside `AnimatePresence` to animate closing. */
export function Modal({
  title,
  subtitle,
  size = "md",
  onClose,
  children,
}: {
  title: ReactNode;
  subtitle?: ReactNode;
  size?: "sm" | "md" | "lg";
  onClose: () => void;
  children: ReactNode;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <motion.div className="modal-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" onMouseDown={onClose}>
      <motion.div className={`modal ${size === "sm" ? "modal-sm" : size === "lg" ? "modal-lg" : ""}`} role="dialog" aria-modal="true" variants={dialog} onMouseDown={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <div className="modal-head-text">
            <h3>{title}</h3>
            {subtitle && <p className="modal-subtitle">{subtitle}</p>}
          </div>
          <button type="button" className="icon-btn modal-close" onClick={onClose} aria-label={translate(currentLocale(), "common.close")}>
            <XIcon size={16} />
          </button>
        </div>
        <div className="modal-body">{children}</div>
      </motion.div>
    </motion.div>
  );
}

/** Calm confirmation dialog with an optional circular danger icon badge. */
export function ConfirmModal({
  title,
  body,
  confirmLabel,
  cancelLabel,
  onConfirm,
  onClose,
  danger = true,
  icon,
}: {
  title: ReactNode;
  body: ReactNode;
  confirmLabel: string;
  cancelLabel: string;
  onConfirm: () => void;
  onClose: () => void;
  danger?: boolean;
  icon?: ReactNode;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <motion.div className="modal-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" onMouseDown={onClose}>
      <motion.div className="modal modal-sm modal-confirm" role="dialog" aria-modal="true" variants={dialog} onMouseDown={(e) => e.stopPropagation()}>
        <div className="modal-confirm-top">
          <div className={`modal-confirm-icon ${danger ? "is-danger" : ""}`}>{icon ?? <TrashIcon size={18} />}</div>
          <button type="button" className="icon-btn modal-close" onClick={onClose} aria-label={translate(currentLocale(), "common.close")}>
            <XIcon size={16} />
          </button>
        </div>
        <div className="modal-confirm-copy">
          <h3>{title}</h3>
          <div className="modal-confirm-body">{body}</div>
        </div>
        <div className="modal-foot">
          <button type="button" className="btn" onClick={onClose}>
            {cancelLabel}
          </button>
          <button type="button" className={`btn ${danger ? "danger" : "primary"}`} onClick={onConfirm}>
            {confirmLabel}
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}

/** Hover/focus action tooltip pill with an optional keyboard shortcut badge. */
export function Tooltip({
  label,
  shortcut,
  icon,
  children,
}: {
  label: ReactNode;
  shortcut?: string;
  icon?: ReactNode;
  children: ReactNode;
}) {
  return (
    <span className="tip-wrap">
      {children}
      <span className="action-tip" role="tooltip">
        {icon && <span className="action-tip-icon">{icon}</span>}
        <span>{label}</span>
        {shortcut && <kbd className="action-tip-kbd">{shortcut}</kbd>}
      </span>
    </span>
  );
}

export function Empty({ children }: { children: ReactNode }) {
  return <div className="empty muted">{children}</div>;
}

export const fmtMs = (ms: number | null | undefined) =>
  ms == null ? "—" : ms < 1000 ? `${ms} ms` : `${(ms / 1000).toFixed(ms < 10000 ? 2 : 1)} s`;
export const pct = (r: number) => `${(r * 100).toFixed(1)}%`;
export const fmtTime = (ms: number) => new Date(ms).toLocaleString();

/** Small JSON block. */
export function JsonView({ value, className }: { value: unknown; className?: string }) {
  return <pre className={`json ${className ?? ""}`}>{JSON.stringify(value, null, 2)}</pre>;
}

/** Copies `text`; the label flips to "copied" briefly. */
export async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    const ta = document.createElement("textarea");
    ta.value = text;
    document.body.appendChild(ta);
    ta.select();
    document.execCommand("copy");
    ta.remove();
  }
}

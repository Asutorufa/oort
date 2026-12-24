import { motion } from "motion/react";
import { useEffect, useRef, useState, type ComponentProps, type ReactNode } from "react";
import { MoreIcon, PlusIcon, XIcon } from "../../brand/Icons";
import { HeaderActions, ItemHighlight } from "../../components/settings/MasterDetail";
import { Popover, Select, Switch } from "../../components/ui";
import { useToast } from "../../components/common/Toast";
import { errorText, presets } from "../../api";
import type { Preset, ToolPolicy } from "../../api/types";
import { useResource } from "../../hooks/useResource";
import { useSlideOnSelect } from "../../hooks/useSlideOnSelect";
import { useViewport } from "../../hooks/useViewport";
import { useT } from "../../i18n";
import { backdrop, dialog } from "../../lib/motion";

/** Shared by Schedules (#53), Triggers (#205) and Plugins (#43): one list, one column of sections. */

export interface AuItem {
  id: string;
  title: string;
  sub: string;
  state: "on" | "off" | "warn";
}

export function AuShell({ items, selected, onSelect, label, children }: { items: AuItem[]; selected: string | null; onSelect: (id: string) => void; label: string; children: ReactNode }) {
  const { isPhone } = useViewport();
  const detail = useSlideOnSelect<HTMLDivElement>(selected);
  if (isPhone)
    return (
      <div className="au au-phone">
        <nav className="au-pills" aria-label={label}>
          {items.map((i) => (
            <button key={i.id} type="button" className={`au-switch-pill ${i.id === selected ? "on" : ""}`} aria-current={i.id === selected || undefined} onClick={() => onSelect(i.id)}>
              {i.id === selected && <ItemHighlight />}
              {i.title}
            </button>
          ))}
        </nav>
        <div ref={detail} className="au-detail">
          {children}
        </div>
      </div>
    );
  return (
    <div className="au">
      <nav className="au-list" aria-label={label}>
        {items.map((i) => (
          <button key={i.id} type="button" className={`au-item ${i.id === selected ? "on" : ""} ${i.state === "off" ? "off" : ""}`} aria-current={i.id === selected || undefined} onClick={() => onSelect(i.id)}>
            {i.id === selected && <ItemHighlight />}
            <span className="au-item-text">
              <span className="au-item-title">{i.title}</span>
              <span className="au-item-sub">{i.sub}</span>
            </span>
            <AuDot state={i.state} />
          </button>
        ))}
      </nav>
      <div ref={detail} className="au-detail">
        {children}
      </div>
    </div>
  );
}

export const AuDot = ({ state }: { state: "on" | "off" | "warn" | "danger" }) => <span className={`au-dot ${state}`} aria-hidden="true" />;

/** The name, what it does, and its controls. On a phone the actions get a row of their own. */
export function AuHead({ title, badge, sub, mono, checked, onToggle, toggleLabel, toggleDisabled, actions, more }: {
  title: string;
  badge?: ReactNode;
  sub: ReactNode;
  mono?: boolean;
  checked: boolean;
  onToggle: (v: boolean) => void;
  toggleLabel: string;
  toggleDisabled?: boolean;
  actions?: ReactNode;
  more: ReactNode;
}) {
  const { isPhone } = useViewport();
  const text = (
    <div className="au-head-text">
      <div className="au-head-title">
        <h2 title={title}>{title}</h2>
        {badge}
      </div>
      <p className={mono ? "mono" : ""}>{sub}</p>
    </div>
  );
  const toggle = <Switch checked={checked} onChange={onToggle} ariaLabel={toggleLabel} disabled={toggleDisabled} className="au-switch" />;
  if (isPhone)
    return (
      <section className="au-section au-summary">
        <div className="au-summary-top">
          {text}
          <div className="au-head-actions">
            {!actions && more}
            {toggle}
          </div>
        </div>
        {actions && (
          <div className="au-summary-actions">
            {actions}
            {more}
          </div>
        )}
      </section>
    );
  return (
    <div className="au-head">
      {text}
      <div className="au-head-actions">
        {toggle}
        {actions}
        {more}
      </div>
    </div>
  );
}

export function AuAction({ icon, label, onClick, disabled }: { icon: ReactNode; label: string; onClick: () => void; disabled?: boolean }) {
  return (
    <button type="button" className="au-action" onClick={onClick} disabled={disabled}>
      {icon}
      <span>{label}</span>
    </button>
  );
}

export interface MenuEntry {
  label: string;
  danger?: boolean;
  onClick: () => void;
}

export function AuMore({ entries }: { entries: MenuEntry[] }) {
  const t = useT();
  const anchor = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <button ref={anchor} type="button" className="au-more" aria-label={t("auto.more")} title={t("auto.more")} aria-haspopup="menu" aria-expanded={open} onClick={() => setOpen((o) => !o)}>
        <MoreIcon size={18} />
      </button>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} align="end" className="menu-pop" role="menu">
        <div className="menu-list">
          {entries.map((e) => (
            <button
              key={e.label}
              type="button"
              role="menuitem"
              className={`menu-item ${e.danger ? "danger-item" : ""}`}
              onClick={() => {
                setOpen(false);
                e.onClick();
              }}
            >
              <span className="menu-item-label">{e.label}</span>
            </button>
          ))}
        </div>
      </Popover>
    </>
  );
}

export function AuSection({ title, note, sub, className = "", children }: { title?: ReactNode; note?: ReactNode; sub?: ReactNode; className?: string; children: ReactNode }) {
  return (
    <section className={`au-section ${className}`}>
      {title && (
        <div className="au-section-head">
          <div>
            <h3>{title}</h3>
            {sub && <p>{sub}</p>}
          </div>
          {note}
        </div>
      )}
      {children}
    </section>
  );
}

export function AuField({ label, note, children }: { label: ReactNode; note?: ReactNode; children: ReactNode }) {
  return (
    <div className="au-field">
      <div className="au-field-head">
        <span className="au-label">{label}</span>
        {note}
      </div>
      {children}
    </div>
  );
}

/** Saves a value; resolves to `false` when that failed, and the box shows the saved one again. */
type Commit<V> = (v: V) => void | Promise<boolean>;

/** A text box that saves when it is left (or on Enter) and takes Escape as "never mind". */
export function CommitInput({ value, onCommit, label, prefix, suffix, mono = true, readOnly, placeholder, inputMode }: {
  value: string;
  onCommit?: Commit<string>;
  label: string;
  prefix?: ReactNode;
  suffix?: ReactNode;
  mono?: boolean;
  readOnly?: boolean;
  placeholder?: string;
  inputMode?: ComponentProps<"input">["inputMode"];
}) {
  const [draft, setDraft] = useDraft(value);
  const skip = useRef(false);
  const commit = async () => {
    const skipped = skip.current;
    skip.current = false;
    if (skipped || draft.trim() === value) return;
    // What was typed since stays.
    if ((await onCommit?.(draft.trim())) === false) setDraft((now) => (now === draft ? value : now));
  };
  return (
    <div className="au-box">
      {prefix && <span className="au-affix mono">{prefix}</span>}
      <input
        type="text"
        className={mono ? "mono" : ""}
        value={draft}
        readOnly={readOnly}
        aria-label={label}
        placeholder={placeholder}
        inputMode={inputMode}
        spellCheck={false}
        onChange={(e) => setDraft(e.target.value)}
        onBlur={() => void commit()}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing) e.currentTarget.blur();
          if (e.key === "Escape" && draft !== value) {
            e.stopPropagation();
            skip.current = true;
            setDraft(value);
            e.currentTarget.blur();
          }
        }}
      />
      {suffix && <span className="au-affix">{suffix}</span>}
    </div>
  );
}

/** Left empty, it goes back to what it was unless it is `clearable`. */
export function CommitText({ value, onCommit, label, mono, clearable }: { value: string; onCommit: (v: string) => void; label: string; mono?: boolean; clearable?: boolean }) {
  const [draft, setDraft] = useDraft(value);
  return (
    <textarea
      rows={2}
      className={`au-text ${mono ? "mono" : ""}`}
      aria-label={label}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onBlur={() => draft.trim() !== value.trim() && (draft.trim() || clearable ? onCommit(draft.trim()) : setDraft(value))}
    />
  );
}

/** What is being typed; starts over when the saved value changes. */
function useDraft(value: string) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  return [draft, setDraft] as const;
}

/** A number box: anything that is no such number goes back to what it was. */
export function NumberInput({ value, min = 1, onCommit, ...rest }: { value: number; min?: number; onCommit: Commit<number>; label: string; suffix?: ReactNode }) {
  // Remounted after a refused value, so the box shows the saved one again.
  const [round, setRound] = useState(0);
  return (
    <CommitInput
      key={round}
      {...rest}
      value={String(value)}
      inputMode="numeric"
      onCommit={(v) => (/^\d+$/.test(v) && Number(v) >= min ? onCommit(Number(v)) : setRound(round + 1))}
    />
  );
}

/** Dollars; empty means no limit. */
export function BudgetInput({ value, onCommit }: { value?: number | null; onCommit: Commit<number | null> }) {
  const t = useT();
  const [round, setRound] = useState(0);
  return (
    <CommitInput
      key={round}
      label={t("auto.maxBudget")}
      prefix="$"
      inputMode="decimal"
      placeholder={t("auto.unlimited")}
      value={value == null ? "" : value.toFixed(2)}
      onCommit={(v) => {
        const n = Number(v.replace(",", "."));
        if (v === "") return onCommit(null);
        if (Number.isFinite(n) && n > 0) return onCommit(n);
        setRound(round + 1);
      }}
    />
  );
}

const ZONES: string[] = (() => {
  try {
    const all = Intl.supportedValuesOf("timeZone");
    return all.includes("UTC") ? all : ["UTC", ...all];
  } catch {
    return ["UTC"];
  }
})();

export function ZoneSelect({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const t = useT();
  const zones = ZONES.includes(value) ? ZONES : [value, ...ZONES];
  return <Select className="mono" value={value} onChange={onChange} ariaLabel={t("sched.zone")} options={zones.map((z) => ({ value: z, label: z }))} />;
}

const POLICIES: ToolPolicy[] = ["none", "read_only", "approval_rules"];

export function PolicySelect({ value, onChange }: { value: ToolPolicy; onChange: (v: ToolPolicy) => void }) {
  const t = useT();
  return (
    <Select
      value={value}
      onChange={onChange}
      ariaLabel={t("auto.toolPolicy")}
      options={POLICIES.map((p) => ({ value: p, label: t(`auto.policy.${p}`), description: t(`auto.policy.${p}.desc`) }))}
    />
  );
}

export const usePresets = () => useResource<Preset[]>(() => presets.list());

export function AuPill({ tone = "accent", mono, children }: { tone?: "accent" | "warn" | "danger" | "plain"; mono?: boolean; children: ReactNode }) {
  return <span className={`au-pill ${tone} ${mono ? "mono" : ""}`}>{children}</span>;
}

/** The page's main button: "New schedule" on a desktop, "New" in the phone's bar. */
export function AuPrimary({ label, short, onClick, children }: { label: string; short: string; onClick: () => void; children?: ReactNode }) {
  const { isPhone } = useViewport();
  return (
    <HeaderActions>
      {!isPhone && children}
      <button type="button" className="head-action primary-action" aria-label={label} onClick={onClick}>
        <PlusIcon size={isPhone ? 14 : 16} />
        {isPhone ? short : label}
      </button>
    </HeaderActions>
  );
}

/** Icon, title, body and a footer bar, as in the "New generic webhook trigger" design. */
export function AuDialog({ icon, title, sub, foot, onClose, onSubmit, submitLabel, busy, disabled, error, children }: {
  icon: ReactNode;
  title: string;
  sub: string;
  foot?: ReactNode;
  onClose: () => void;
  onSubmit: () => void;
  submitLabel: string;
  busy?: boolean;
  disabled?: boolean;
  error?: string | null;
  children: ReactNode;
}) {
  const t = useT();
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <motion.div className="modal-backdrop au-backdrop" variants={backdrop} initial="hidden" animate="shown" exit="exit" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <motion.form
        className="modal au-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        variants={dialog}
        onSubmit={(e) => {
          e.preventDefault();
          if (!busy && !disabled) onSubmit();
        }}
      >
        <header className="au-dialog-head">
          <span className="au-dialog-icon">{icon}</span>
          <div className="au-dialog-title">
            <h2>{title}</h2>
            <p>{sub}</p>
          </div>
          <button type="button" className="icon-btn modal-close" onClick={onClose} aria-label={t("common.close")}>
            <XIcon size={18} />
          </button>
        </header>
        <div className="au-dialog-body">
          {children}
          {error && (
            <p className="au-error" role="alert">
              {error}
            </p>
          )}
        </div>
        <footer className="au-dialog-foot">
          <span className="au-dialog-note mono">{foot}</span>
          <button type="button" className="btn" onClick={onClose}>
            {t("common.cancel")}
          </button>
          <button type="submit" className="btn primary" disabled={busy || disabled}>
            {submitLabel}
          </button>
        </footer>
      </motion.form>
    </motion.div>
  );
}

/** A plain text box of a dialog. */
export function AuInput({ value, onChange, label, mono = true, placeholder, autoFocus, disabled }: { value: string; onChange: (v: string) => void; label: string; mono?: boolean; placeholder?: string; autoFocus?: boolean; disabled?: boolean }) {
  return (
    <div className="au-box">
      <input type="text" className={mono ? "mono" : ""} aria-label={label} value={value} placeholder={placeholder} autoFocus={autoFocus} disabled={disabled} spellCheck={false} autoComplete="off" onChange={(e) => onChange(e.target.value)} />
    </div>
  );
}

/** Runs a change, then reloads; a failure becomes a toast. Resolves to whether it worked. */
export function useChange(reload: () => Promise<void>) {
  const toast = useToast();
  return async (change: () => Promise<unknown>, done?: string) => {
    try {
      await change();
      if (done) toast(done);
      return true;
    } catch (e) {
      toast(errorText(e), "error");
      return false;
    } finally {
      await reload();
    }
  };
}

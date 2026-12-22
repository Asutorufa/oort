import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { createContext, useContext, useId, useRef, useState, type ReactNode } from "react";
import { APPROVAL_POLICIES, type ApprovalPolicy } from "../../api/types";
import { ChevronLeftIcon, ChevronRightIcon, GlobeIcon, SettingsIcon, XIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { fade, foldWidth, tap } from "../../lib/motion";
import { AutoHeight, Popover, Switch } from "../ui";

/** A titled group in the settings popover; new settings go in one of their own. */
export function SettingsSection({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="dock-set">
      <div className="tools-section">{title}</div>
      {children}
    </section>
  );
}

export function SettingsSwitch({ icon, label, description, checked, onChange }: { icon: ReactNode; label: string; description?: string; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="tools-row">
      {icon}
      <Switch checked={checked} onChange={onChange} label={label} description={description} size="sm" />
    </div>
  );
}

/** One of several, each with a line on what it does. */
export function SettingsChoice<T extends string>({ label, value, options, onChange }: {
  label: string;
  value: T;
  options: { value: T; label: string; description?: string }[];
  onChange: (v: T) => void;
}) {
  const name = useId();
  return (
    <div role="radiogroup" aria-label={label} className="dock-choice">
      {options.map((o) => (
        <label key={o.value} className={o.value === value ? "on" : ""}>
          <input type="radio" name={name} checked={o.value === value} onChange={() => onChange(o.value)} />
          <span className="dock-choice-text">
            {o.label}
            {o.description && <small>{o.description}</small>}
          </span>
        </label>
      ))}
    </div>
  );
}

/** A choice too long for the popover's first page: opened by the `SettingsLink` with its id. */
export interface SettingsPage {
  id: string;
  title: string;
  /** `done` closes the settings. */
  content: (done: () => void) => ReactNode;
}

const OpenPage = createContext<(id: string) => void>(() => {});

/** What is chosen now, and the way to the page with the others. */
export function SettingsLink({ page, icon, label, description }: { page: string; icon: ReactNode; label: string; description?: string }) {
  const openPage = useContext(OpenPage);
  return (
    <button type="button" className="add-row dock-link" data-page={page} onClick={() => openPage(page)}>
      <span className="dock-choice-icon">{icon}</span>
      <span className="dock-choice-text">
        {label}
        {description && <small>{description}</small>}
      </span>
      <ChevronRightIcon size={14} />
    </button>
  );
}

export function WebSearchSetting({ on, onChange }: { on: boolean; onChange: (v: boolean) => void }) {
  const t = useT();
  return (
    <SettingsSection title={t("composer.search")}>
      <SettingsSwitch icon={<GlobeIcon size={16} />} label={t("composer.webSearch")} description={t("composer.webSearchHint")} checked={on} onChange={onChange} />
    </SettingsSection>
  );
}

export function PolicySetting({ policy, onPolicy }: { policy: ApprovalPolicy; onPolicy: (p: ApprovalPolicy) => void }) {
  const t = useT();
  return (
    <SettingsSection title={t("policy.label")}>
      <SettingsChoice
        label={t("policy.label")}
        value={policy}
        options={APPROVAL_POLICIES.map((p) => ({ value: p.value, label: t(p.label), description: t(p.hint) }))}
        onChange={(p) => p !== policy && onPolicy(p)}
      />
    </SettingsSection>
  );
}

/** The composer's `⚙`: tools, preset, web search and approval, with the number of tools on. */
export function ComposerSettings({ count, status, pages = [], children }: { count: number; status?: string; pages?: SettingsPage[]; children: ReactNode }) {
  const t = useT();
  const reduced = useReducedMotion() ?? false;
  const [open, setOpen] = useState(false);
  const [pageId, setPageId] = useState<string | null>(null);
  const page = pages.find((p) => p.id === pageId);
  const body = useRef<HTMLDivElement>(null);
  const button = useRef<HTMLButtonElement>(null);
  const close = () => {
    setOpen(false);
    button.current?.focus();
  };
  const back = () => {
    const from = pageId;
    setPageId(null);
    // The first page comes in once this one has left.
    window.setTimeout(() => body.current?.querySelector<HTMLElement>(`[data-page="${from}"]`)?.focus(), 160);
  };
  /** Pages slide towards where they are: deeper ones come from the right. */
  const slide = (x: number) => ({
    initial: reduced ? (false as const) : { opacity: 0, x },
    animate: { opacity: 1, x: 0, transition: fade },
    exit: reduced ? undefined : { opacity: 0, x, transition: { duration: 0.09 } },
  });
  const label = [t("composer.settings"), count > 0 && t("composer.settingsOn", { count }), status].filter(Boolean).join(" · ");
  return (
    <>
      <button ref={button} type="button" className={`tool-btn icon ${open ? "open" : ""}`} aria-haspopup="dialog" aria-expanded={open} aria-label={label} title={label} onClick={() => (open ? close() : (setPageId(null), setOpen(true)))}>
        <SettingsIcon size={15} />
        {count > 0 && <span className="tools-count">{count}</span>}
      </button>
      <Popover anchor={button} open={open} onClose={close} placement="top" role="dialog" className="tools-pop">
        <div ref={body}>
          <AutoHeight>
            <AnimatePresence mode="wait" initial={false}>
              {page ? (
                <motion.div key={page.id} className="dock-page" {...slide(16)}>
                  <button type="button" className="dock-page-head" aria-label={t("common.back")} title={t("common.back")} onClick={back}>
                    <ChevronLeftIcon size={14} />
                    {page.title}
                  </button>
                  {page.content(close)}
                </motion.div>
              ) : (
                <motion.div key="first" className="dock-settings" {...slide(-16)}>
                  <OpenPage value={setPageId}>{children}</OpenPage>
                </motion.div>
              )}
            </AnimatePresence>
          </AutoHeight>
        </div>
      </Popover>
    </>
  );
}

/** Something other than the default is on: says so in the toolbar, and a click undoes it. */
export interface StatePillProps {
  id: string;
  icon: ReactNode;
  label: string;
  /** What a click does. */
  hint: string;
  disabled?: boolean;
  onClear: () => void;
}

export function StatePill({ icon, label, hint, disabled, onClear }: Omit<StatePillProps, "id">) {
  const reduced = useReducedMotion() ?? false;
  return (
    <motion.span className="dock-pill-fold" {...foldWidth(reduced)}>
      <motion.button type="button" className="dock-pill" disabled={disabled} aria-label={hint} title={hint} onClick={onClear} whileTap={tap}>
        <span className="dock-pill-icon">{icon}</span>
        <span className="dock-pill-label">{label}</span>
        <XIcon size={12} stroke={2} />
      </motion.button>
    </motion.span>
  );
}

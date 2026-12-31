import { useId, type ReactNode } from "react";

/** One setting: its title and hint on the left, the control on the right. */
export function Row({ title, hint, children }: { title: string; hint: string; children: ReactNode }) {
  return (
    <div className="setting-row">
      <div className="setting-text">
        <div className="setting-title">{title}</div>
        <div className="setting-hint">{hint}</div>
      </div>
      {children}
    </div>
  );
}

/** Settings of one kind under a title; a line stands between the groups, not between their rows. */
export function SettingsGroup({ title, className = "", children }: { title: string; className?: string; children: ReactNode }) {
  const id = useId();
  return (
    <section className={`setting-group ${className}`} aria-labelledby={id}>
      <h2 id={id}>{title}</h2>
      {children}
    </section>
  );
}

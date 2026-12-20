import type { ReactNode } from "react";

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

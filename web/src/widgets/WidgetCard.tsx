import { createContext, useContext, type ReactNode } from "react";
import { WidgetShare } from "./WidgetShare";

/** Set inside panels and steps: widgets there are blocks of their card, not cards of their own. */
export const NestedContext = createContext(false);

/**
 * Set where a card becomes a picture (sharing): nobody can open, choose or send anything there, so
 * a widget shows all it holds and leaves out what only works by hand.
 */
export const StaticContext = createContext(false);

/** Shared frame of every widget. */
export function WidgetCard({ title, kind, status, pending, children }: { title?: string; kind: string; status?: ReactNode; /** Waiting for the user's decision. */ pending?: boolean; children: ReactNode }) {
  const nested = useContext(NestedContext);
  if (nested)
    return (
      <div className={`widget-block widget-${kind}`}>
        {(title || status) && (
          <header className="widget-block-head">
            {title && <h5>{title}</h5>}
            <span className="spacer" />
            {status}
          </header>
        )}
        {children}
      </div>
    );
  return (
    <section className={`widget widget-card widget-${kind}`} data-pending={pending ? "" : undefined}>
      {(title || status) && (
        <header className="widget-head">
          {title && <h4>{title}</h4>}
          <span className="spacer" />
          {status}
          <WidgetShare />
        </header>
      )}
      {!(title || status) && <WidgetShare />}
      <div className="widget-body">{children}</div>
    </section>
  );
}

export function Done({ children }: { children: ReactNode }) {
  return <span className="pill ok">✓ {children}</span>;
}

import { motion, useReducedMotion } from "motion/react";
import { Fragment, useEffect, useId, useRef, useState, type ReactNode } from "react";
import type { LibraryTree } from "../../api";
import { ChevronRightIcon, FolderIcon, LayersIcon, PinIcon } from "../../brand/Icons";
import { Collapse } from "../../components/ui";
import { useT } from "../../i18n";
import { sameScope, type LibraryScope } from "../../lib/libraryScope";
import { unfold } from "../../lib/motion";
import { NotebookGlyph } from "./notebookIcons";

/** The notebooks and sections beside the items of `LibraryQuickPicker`, in the order of `LibraryNav`. */
export function LibraryQuickNav({ tree, scope, onScope }: { tree: LibraryTree | null; scope: LibraryScope; onScope: (scope: LibraryScope) => void }) {
  const t = useT();
  const reduced = useReducedMotion();
  const group = useId();
  const box = useRef<HTMLDivElement>(null);
  const [folded, setFolded] = useState<ReadonlySet<string>>(new Set());
  const inbox = tree?.notebooks.find((n) => n.is_inbox);
  const notebooks = (tree?.notebooks ?? []).filter((n) => !n.is_inbox);

  const fold = (id: string, on: boolean) =>
    setFolded((cur) => {
      const next = new Set(cur);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });

  // The section of the open item can be far down.
  const loaded = !!tree;
  useEffect(() => {
    box.current?.querySelector(".model-source.on")?.scrollIntoView({ block: "nearest" });
  }, [loaded, scope]);

  const row = (to: LibraryScope, icon: ReactNode, name: string, count: number | undefined, className = "") => {
    const on = sameScope(scope, to);
    return (
      <button type="button" className={`model-source ${on ? "on" : ""} ${className}`} aria-current={on || undefined} title={name} onClick={() => onScope(to)}>
        {on && <motion.span className="model-source-mark" layoutId={`scope-${group}`} transition={reduced ? { duration: 0 } : unfold} />}
        {icon}
        <span className="lib-quick-scope">{name}</span>
        {count !== undefined && <span className="lib-nav-count">{count}</span>}
      </button>
    );
  };

  return (
    <div ref={box} className="model-pop-side" role="navigation" aria-label={t("lib.notebooks")}>
      {row({ mode: "all" }, <LayersIcon size={14} />, t("lib.view.all"), tree?.total_items)}
      {row({ mode: "pinned" }, <PinIcon size={14} />, t("lib.view.pinned"), tree?.pinned_items)}
      {row({ mode: "inbox" }, <FolderIcon size={14} />, t("lib.view.inbox"), inbox?.item_count)}
      {notebooks.length > 0 && <div className="pop-section-head">{t("lib.notebooks")}</div>}
      {notebooks.map((nb) => {
        const open = !folded.has(nb.id);
        return (
          <Fragment key={nb.id}>
            <div className="lib-quick-nb">
              {nb.sections.length > 0 && (
                <button type="button" className={`lib-quick-fold ${open ? "open" : ""}`} aria-expanded={open} aria-label={nb.name} onClick={() => fold(nb.id, open)}>
                  <ChevronRightIcon size={12} />
                </button>
              )}
              {row({ mode: "notebook", notebookId: nb.id }, <NotebookGlyph icon={nb.icon} color={nb.color} size={13} />, nb.name, nb.item_count)}
            </div>
            <Collapse open={open}>
              <div className="lib-quick-secs">
                {nb.sections.map((s) => (
                  <Fragment key={s.id}>
                    {row({ mode: "section", notebookId: nb.id, sectionId: s.id }, <span className="lib-sec-dot" style={{ background: s.color || nb.color || "var(--accent)" }} />, s.name, s.item_count)}
                  </Fragment>
                ))}
              </div>
            </Collapse>
          </Fragment>
        );
      })}
    </div>
  );
}

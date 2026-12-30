import type { LibraryTree } from "../../api";
import { ArrowLeftIcon, CheckIcon, ChevronRightIcon } from "../../brand/Icons";
import { useT } from "../../i18n";
import { NotebookGlyph } from "./notebookIcons";

interface Props {
  tree: LibraryTree | null;
  /** The notebook whose sections are listed; the notebooks themselves when null. */
  notebookId: string | null;
  onNotebook: (id: string | null) => void;
  /** Where the items are now. */
  sectionId?: string;
  /** Back from the list of notebooks to the menu this one belongs to. */
  onBack?: () => void;
  onPick: (sectionId: string, label: string) => void;
}

/**
 * "Move to…": the notebooks, and behind each its sections. One page at a time; the menu around it
 * holds which one, and slides from one to the next (`SlideSwap`).
 */
export function LibraryMoveMenu({ tree, notebookId, onNotebook, sectionId, onBack, onPick }: Props) {
  const t = useT();
  const notebooks = tree?.notebooks ?? [];
  const notebook = notebooks.find((n) => n.id === notebookId);
  const back = notebookId ? () => onNotebook(null) : onBack;

  return (
    <div className="menu-list lib-menu-page">
      {back && (
        <>
          <button type="button" role="menuitem" className="menu-item lib-menu-back" onClick={back}>
            <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
            <span className="menu-item-label">{notebookId ? (notebook?.name ?? t("lib.notebooks")) : t("lib.moveTo")}</span>
          </button>
          <div className="lib-ctx-divider" />
        </>
      )}
      <div className="lib-menu-scroll">
        {notebookId
          ? notebook?.sections.map((sec) => (
              <button
                key={sec.id}
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => onPick(sec.id, `${notebook.name} / ${sec.name}`)}
              >
                <span className="lib-sec-dot" style={{ background: sec.color || notebook.color || "var(--accent)" }} />
                <span className="menu-item-label">{sec.name}</span>
                {sec.id === sectionId && <CheckIcon size={13} />}
              </button>
            ))
          : notebooks.map((nb) => {
              const only = nb.sections.length === 1 ? nb.sections[0] : null;
              return (
                <button
                  key={nb.id}
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => (only ? onPick(only.id, nb.is_inbox ? nb.name : `${nb.name} / ${only.name}`) : onNotebook(nb.id))}
                >
                  <NotebookGlyph icon={nb.icon} color={nb.color} size={13} />
                  <span className="menu-item-label">{nb.name}</span>
                  {!only && <ChevronRightIcon size={13} />}
                </button>
              );
            })}
      </div>
    </div>
  );
}

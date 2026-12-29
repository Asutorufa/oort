import { useState } from "react";
import { errorText, library, type LibraryTree } from "../../api";
import { ChevronRightIcon, FolderIcon, LayersIcon, PinIcon, PlusIcon, TrashIcon } from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { useT } from "../../i18n";

export type LibraryScope =
  | { mode: "all" }
  | { mode: "pinned" }
  | { mode: "inbox" }
  | { mode: "recent" }
  | { mode: "notebook"; notebookId: string }
  | { mode: "section"; notebookId: string; sectionId: string };

const SECTION_COLORS = ["#6366f1", "#10b981", "#f59e0b", "#ec4899", "#3b82f6", "#8b5cf6", "#14b8a6"];
export const DRAG_MIME = "application/x-oort-library-items";

interface Props {
  tree: LibraryTree | null;
  scope: LibraryScope;
  onSelectScope: (scope: LibraryScope) => void;
  onReloadTree: () => void;
  onDropItems: (itemIds: string[], sectionId: string, sectionLabel: string) => void;
}

export function LibraryNav({ tree, scope, onSelectScope, onReloadTree, onDropItems }: Props) {
  const t = useT();
  const toast = useToast();
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [dragOverSec, setDragOverSec] = useState<string | null>(null);
  const [creatingNb, setCreatingNb] = useState(false);
  const [newNbName, setNewNbName] = useState("");
  const [creatingSecFor, setCreatingSecFor] = useState<string | null>(null);
  const [newSecName, setNewSecName] = useState("");
  const [confirmDelete, setConfirmDelete] = useState<
    { kind: "notebook"; id: string; name: string } | { kind: "section"; id: string; name: string } | null
  >(null);

  const isExpanded = (id: string) => expanded[id] !== false;
  const toggleExpanded = (id: string) => setExpanded((prev) => ({ ...prev, [id]: !isExpanded(id) }));

  const handleCreateNotebook = async () => {
    const name = newNbName.trim();
    if (!name) {
      setCreatingNb(false);
      return;
    }
    try {
      const color = SECTION_COLORS[(tree?.notebooks.length ?? 0) % SECTION_COLORS.length];
      const created = await library.createNotebook({ name, color });
      setNewNbName("");
      setCreatingNb(false);
      onReloadTree();
      onSelectScope({ mode: "notebook", notebookId: created.id });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleCreateSection = async (notebookId: string, existingCount: number) => {
    const name = newSecName.trim();
    if (!name) {
      setCreatingSecFor(null);
      return;
    }
    try {
      const color = SECTION_COLORS[existingCount % SECTION_COLORS.length];
      const created = await library.createSection({ notebook_id: notebookId, name, color });
      setNewSecName("");
      setCreatingSecFor(null);
      setExpanded((prev) => ({ ...prev, [notebookId]: true }));
      onReloadTree();
      onSelectScope({ mode: "section", notebookId, sectionId: created.id });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleConfirmDelete = async () => {
    if (!confirmDelete) return;
    try {
      if (confirmDelete.kind === "notebook") {
        await library.deleteNotebook(confirmDelete.id);
        if (
          (scope.mode === "notebook" || scope.mode === "section") &&
          scope.notebookId === confirmDelete.id
        ) {
          onSelectScope({ mode: "all" });
        }
      } else {
        await library.deleteSection(confirmDelete.id);
        if (scope.mode === "section" && scope.sectionId === confirmDelete.id) {
          onSelectScope({ mode: "all" });
        }
      }
      onReloadTree();
    } catch (e) {
      toast(errorText(e), "error");
    } finally {
      setConfirmDelete(null);
    }
  };

  const inboxNb = tree?.notebooks.find((n) => n.is_inbox);
  const inboxSectionId = inboxNb?.sections[0]?.id ?? "inbox-general";
  const userNotebooks = (tree?.notebooks ?? []).filter((n) => !n.is_inbox);

  const dropHandlers = (sectionId: string, label: string) => ({
    onDragOver: (e: React.DragEvent) => {
      if (!e.dataTransfer.types.includes(DRAG_MIME)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      if (dragOverSec !== sectionId) setDragOverSec(sectionId);
    },
    onDragLeave: () => {
      if (dragOverSec === sectionId) setDragOverSec(null);
    },
    onDrop: (e: React.DragEvent) => {
      e.preventDefault();
      setDragOverSec(null);
      const raw = e.dataTransfer.getData(DRAG_MIME);
      if (!raw) return;
      try {
        const ids = JSON.parse(raw) as string[];
        if (Array.isArray(ids) && ids.length > 0) {
          onDropItems(ids, sectionId, label);
        }
      } catch {
        // ignore invalid payload
      }
    },
  });

  return (
    <aside className="lib-nav" aria-label={t("lib.title")}>
      <div className="lib-nav-head">
        <span className="lib-nav-title">{t("lib.title")}</span>
      </div>

      <div className="lib-nav-scroll">
        <div className="lib-nav-group">
          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "all" ? "active" : ""}`}
            onClick={() => onSelectScope({ mode: "all" })}
          >
            <LayersIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.all")}</span>
            <span className="lib-nav-count">{tree?.total_items ?? 0}</span>
          </button>

          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "pinned" ? "active" : ""}`}
            onClick={() => onSelectScope({ mode: "pinned" })}
          >
            <PinIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.pinned")}</span>
            <span className="lib-nav-count">{tree?.pinned_items ?? 0}</span>
          </button>

          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "inbox" ? "active" : ""} ${dragOverSec === inboxSectionId ? "drop-target" : ""}`}
            onClick={() => onSelectScope({ mode: "inbox" })}
            {...dropHandlers(inboxSectionId, t("lib.view.inbox"))}
          >
            <FolderIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.inbox")}</span>
            <span className="lib-nav-count">{inboxNb?.item_count ?? 0}</span>
          </button>

          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "recent" ? "active" : ""}`}
            onClick={() => onSelectScope({ mode: "recent" })}
          >
            <LayersIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.recentCanvases")}</span>
            <span className="lib-nav-count">{tree?.recent_canvases_count ?? 0}</span>
          </button>
        </div>

        <div className="lib-nav-heading">
          <span>{t("lib.notebooks")}</span>
          <button
            type="button"
            className="lib-row-act"
            title={t("lib.newNotebook")}
            aria-label={t("lib.newNotebook")}
            onClick={() => {
              setCreatingNb(true);
              setNewNbName("");
            }}
          >
            <PlusIcon size={13} />
          </button>
        </div>

        {creatingNb && (
          <div className="lib-inline-create">
            <input
              autoFocus
              value={newNbName}
              placeholder={t("lib.notebookPlaceholder")}
              onChange={(e) => setNewNbName(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void handleCreateNotebook();
                if (e.key === "Escape") setCreatingNb(false);
              }}
              onBlur={() => void handleCreateNotebook()}
            />
          </div>
        )}

        <div className="lib-nav-group">
          {userNotebooks.map((nb) => {
            const open = isExpanded(nb.id);
            const nbActive = scope.mode === "notebook" && scope.notebookId === nb.id;
            return (
              <div key={nb.id} className="lib-nb-block">
                <div className="lib-nb-row">
                  <button
                    type="button"
                    className={`lib-nav-btn ${nbActive ? "active" : ""}`}
                    onClick={() => onSelectScope({ mode: "notebook", notebookId: nb.id })}
                  >
                    <span
                      style={{
                        display: "inline-flex",
                        transform: open ? "rotate(90deg)" : "none",
                        transition: "transform 120ms ease",
                      }}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleExpanded(nb.id);
                      }}
                    >
                      <ChevronRightIcon size={12} />
                    </span>
                    <span className="lib-sec-dot" style={{ background: nb.color || "var(--accent)" }} />
                    <span className="lib-nav-btn-label">{nb.name}</span>
                    <span className="lib-nav-count">{nb.item_count}</span>
                  </button>
                  <div className="lib-nb-actions">
                    <button
                      type="button"
                      className="lib-row-act"
                      title={t("lib.newSection")}
                      aria-label={t("lib.newSection")}
                      onClick={() => {
                        setCreatingSecFor(nb.id);
                        setNewSecName("");
                        setExpanded((prev) => ({ ...prev, [nb.id]: true }));
                      }}
                    >
                      <PlusIcon size={12} />
                    </button>
                    <button
                      type="button"
                      className="lib-row-act is-danger"
                      title={t("lib.deleteNotebook")}
                      aria-label={t("lib.deleteNotebook")}
                      onClick={() => setConfirmDelete({ kind: "notebook", id: nb.id, name: nb.name })}
                    >
                      <TrashIcon size={12} />
                    </button>
                  </div>
                </div>

                {open && (
                  <div className="lib-sec-list">
                    {nb.sections.map((sec) => {
                      const secActive = scope.mode === "section" && scope.sectionId === sec.id;
                      return (
                        <div key={sec.id} className="lib-sec-row">
                          <button
                            type="button"
                            className={`lib-nav-btn ${secActive ? "active" : ""} ${dragOverSec === sec.id ? "drop-target" : ""}`}
                            onClick={() => onSelectScope({ mode: "section", notebookId: nb.id, sectionId: sec.id })}
                            {...dropHandlers(sec.id, `${nb.name} / ${sec.name}`)}
                          >
                            <span
                              className="lib-sec-dot"
                              style={{ background: sec.color || nb.color || "var(--accent)" }}
                            />
                            <span className="lib-nav-btn-label">{sec.name}</span>
                            <span className="lib-nav-count">{sec.item_count}</span>
                          </button>
                          {!sec.is_default && (
                            <div className="lib-nb-actions">
                              <button
                                type="button"
                                className="lib-row-act is-danger"
                                title={t("lib.deleteSection")}
                                aria-label={t("lib.deleteSection")}
                                onClick={() => setConfirmDelete({ kind: "section", id: sec.id, name: sec.name })}
                              >
                                <TrashIcon size={11} />
                              </button>
                            </div>
                          )}
                        </div>
                      );
                    })}
                    {creatingSecFor === nb.id && (
                      <div className="lib-inline-create">
                        <input
                          autoFocus
                          value={newSecName}
                          placeholder={t("lib.sectionPlaceholder")}
                          onChange={(e) => setNewSecName(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") void handleCreateSection(nb.id, nb.sections.length);
                            if (e.key === "Escape") setCreatingSecFor(null);
                          }}
                          onBlur={() => void handleCreateSection(nb.id, nb.sections.length)}
                        />
                      </div>
                    )}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      </div>

      {confirmDelete && (
        <ConfirmModal
          title={confirmDelete.kind === "notebook" ? t("lib.deleteNotebook") : t("lib.deleteSection")}
          body={
            confirmDelete.kind === "notebook"
              ? t("lib.deleteNotebookConfirm", { name: confirmDelete.name })
              : t("lib.deleteSectionConfirm", { name: confirmDelete.name })
          }
          confirmLabel={t("common.delete")}
          cancelLabel={t("common.cancel")}
          danger
          onConfirm={() => void handleConfirmDelete()}
          onClose={() => setConfirmDelete(null)}
        />
      )}
    </aside>
  );
}

import { AnimatePresence, LayoutGroup, motion } from "motion/react";
import { useState, type Ref } from "react";
import { errorText, library, type LibraryTree } from "../../api";
import {
  ChevronRightIcon,
  FolderIcon,
  LayersIcon,
  PencilIcon,
  PinIcon,
  PlusIcon,
  TrashIcon,
  XIcon,
} from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { Collapse } from "../../components/ui";
import { useT } from "../../i18n";
import { glide, unfold } from "../../lib/motion";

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
  navRef?: Ref<HTMLElement>;
  tree: LibraryTree | null;
  scope: LibraryScope;
  onSelectScope: (scope: LibraryScope, trigger?: HTMLElement | null) => void;
  onReloadTree: () => void;
  onDropItems: (itemIds: string[], sectionId: string, sectionLabel: string) => void;
  onCloseMobile?: () => void;
}

export function LibraryNav({ navRef, tree, scope, onSelectScope, onReloadTree, onDropItems, onCloseMobile }: Props) {
  const t = useT();
  const toast = useToast();
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [dragOverSec, setDragOverSec] = useState<string | null>(null);
  const [creatingNb, setCreatingNb] = useState(false);
  const [newNbName, setNewNbName] = useState("");
  const [creatingSecFor, setCreatingSecFor] = useState<string | null>(null);
  const [newSecName, setNewSecName] = useState("");
  const [renaming, setRenaming] = useState<
    { kind: "notebook" | "section"; id: string; value: string } | null
  >(null);
  const [confirmDelete, setConfirmDelete] = useState<
    { kind: "notebook"; id: string; name: string } | { kind: "section"; id: string; name: string } | null
  >(null);

  const isExpanded = (id: string) => expanded[id] !== false;
  const toggleExpanded = (id: string) => setExpanded((prev) => ({ ...prev, [id]: !isExpanded(id) }));

  const pickScope = (next: LibraryScope, trigger?: HTMLElement | null) => {
    onSelectScope(next, trigger ?? null);
  };

  const handleCreateNotebook = async () => {
    if (!creatingNb) return;
    const name = newNbName.trim();
    setCreatingNb(false);
    if (!name) return;
    try {
      const color = SECTION_COLORS[(tree?.notebooks.length ?? 0) % SECTION_COLORS.length];
      const created = await library.createNotebook({ name, color });
      setNewNbName("");
      onReloadTree();
      const firstSec = created.sections[0];
      if (firstSec) {
        pickScope({ mode: "section", notebookId: created.id, sectionId: firstSec.id });
      } else {
        pickScope({ mode: "notebook", notebookId: created.id });
      }
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleCreateSection = async (notebookId: string, existingCount: number) => {
    if (creatingSecFor !== notebookId) return;
    const name = newSecName.trim();
    setCreatingSecFor(null);
    if (!name) return;
    try {
      const color = SECTION_COLORS[existingCount % SECTION_COLORS.length];
      const created = await library.createSection({ notebook_id: notebookId, name, color });
      setNewSecName("");
      setExpanded((prev) => ({ ...prev, [notebookId]: true }));
      onReloadTree();
      pickScope({ mode: "section", notebookId, sectionId: created.id });
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleRenameSubmit = async () => {
    if (!renaming) return;
    const { kind, id, value } = renaming;
    setRenaming(null);
    const trimmed = value.trim();
    if (!trimmed) return;
    try {
      if (kind === "notebook") {
        await library.updateNotebook(id, { name: trimmed });
      } else {
        await library.updateSection(id, { name: trimmed });
      }
      onReloadTree();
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

  const dropHandlers = (sectionId: string, label: string, key = sectionId) => ({
    onDragOver: (e: React.DragEvent) => {
      if (!e.dataTransfer.types.includes(DRAG_MIME)) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      if (dragOverSec !== key) setDragOverSec(key);
    },
    onDragLeave: () => {
      if (dragOverSec === key) setDragOverSec(null);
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
    <aside ref={navRef} className="lib-nav" aria-label={t("lib.title")}>
      <div className="lib-nav-head">
        <span className="lib-nav-title">{t("lib.title")}</span>
        {onCloseMobile && (
          <button
            type="button"
            className="lib-row-act lib-mobile-close"
            aria-label={t("common.close")}
            onClick={onCloseMobile}
          >
            <XIcon size={14} />
          </button>
        )}
      </div>

      <LayoutGroup id="lib-nav">
      <div className="lib-nav-scroll">
        <div className="lib-nav-group">
          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "all" ? "active" : ""}`}
            aria-current={scope.mode === "all" ? "page" : undefined}
            onClick={(e) => pickScope({ mode: "all" }, e.currentTarget)}
          >
            {scope.mode === "all" && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
            <LayersIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.all")}</span>
            <span className="lib-nav-count">{tree?.total_items ?? 0}</span>
          </button>

          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "pinned" ? "active" : ""}`}
            aria-current={scope.mode === "pinned" ? "page" : undefined}
            onClick={(e) => pickScope({ mode: "pinned" }, e.currentTarget)}
          >
            {scope.mode === "pinned" && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
            <PinIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.pinned")}</span>
            <span className="lib-nav-count">{tree?.pinned_items ?? 0}</span>
          </button>

          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "inbox" ? "active" : ""} ${dragOverSec === inboxSectionId ? "drop-target" : ""}`}
            aria-current={scope.mode === "inbox" ? "page" : undefined}
            onClick={(e) => pickScope({ mode: "inbox" }, e.currentTarget)}
            {...dropHandlers(inboxSectionId, t("lib.view.inbox"))}
          >
            {scope.mode === "inbox" && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
            <FolderIcon size={14} />
            <span className="lib-nav-btn-label">{t("lib.view.inbox")}</span>
            <span className="lib-nav-count">{inboxNb?.item_count ?? 0}</span>
          </button>

          <button
            type="button"
            className={`lib-nav-btn ${scope.mode === "recent" ? "active" : ""}`}
            aria-current={scope.mode === "recent" ? "page" : undefined}
            onClick={(e) => pickScope({ mode: "recent" }, e.currentTarget)}
          >
            {scope.mode === "recent" && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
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

        <Collapse open={creatingNb}>
          <div className="lib-inline-create">
            <input
              autoFocus={creatingNb}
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
        </Collapse>

        <div className="lib-nav-group">
          {userNotebooks.map((nb) => {
            const open = isExpanded(nb.id);
            const nbActive = scope.mode === "notebook" && scope.notebookId === nb.id;
            const defaultSec = nb.sections[0];
            const isRenamingNb = renaming?.kind === "notebook" && renaming.id === nb.id;
            return (
              <div key={nb.id} className="lib-nb-block">
                {isRenamingNb ? (
                  <div className="lib-inline-create">
                    <input
                      autoFocus
                      value={renaming.value}
                      onChange={(e) => setRenaming({ ...renaming, value: e.target.value })}
                      onKeyDown={(e) => {
                        if (e.key === "Enter") void handleRenameSubmit();
                        if (e.key === "Escape") setRenaming(null);
                      }}
                      onBlur={() => void handleRenameSubmit()}
                    />
                  </div>
                ) : (
                  <div className="lib-nb-row">
                    <button
                      type="button"
                      className={`lib-nav-btn ${nbActive ? "active" : ""} ${dragOverSec === `nb:${nb.id}` ? "drop-target" : ""}`}
                      aria-expanded={open}
                      aria-current={nbActive ? "page" : undefined}
                      onClick={() => toggleExpanded(nb.id)}
                      onDoubleClick={() => setRenaming({ kind: "notebook", id: nb.id, value: nb.name })}
                      {...(defaultSec
                        ? dropHandlers(defaultSec.id, `${nb.name} / ${defaultSec.name}`, `nb:${nb.id}`)
                        : {})}
                    >
                      {nbActive && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
                      <motion.span
                        style={{ display: "inline-flex" }}
                        aria-hidden="true"
                        initial={false}
                        animate={{ rotate: open ? 90 : 0 }}
                        transition={unfold}
                      >
                        <ChevronRightIcon size={12} />
                      </motion.span>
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
                        className="lib-row-act"
                        title={t("lib.rename")}
                        aria-label={t("lib.rename")}
                        onClick={() => setRenaming({ kind: "notebook", id: nb.id, value: nb.name })}
                      >
                        <PencilIcon size={11} />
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
                )}

                <Collapse open={open}>
                  <div className="lib-sec-list">
                    {nb.sections.map((sec) => {
                      const secActive = scope.mode === "section" && scope.sectionId === sec.id;
                      const isRenamingSec = renaming?.kind === "section" && renaming.id === sec.id;
                      if (isRenamingSec) {
                        return (
                          <div key={sec.id} className="lib-inline-create">
                            <input
                              autoFocus
                              value={renaming.value}
                              onChange={(e) => setRenaming({ ...renaming, value: e.target.value })}
                              onKeyDown={(e) => {
                                if (e.key === "Enter") void handleRenameSubmit();
                                if (e.key === "Escape") setRenaming(null);
                              }}
                              onBlur={() => void handleRenameSubmit()}
                            />
                          </div>
                        );
                      }
                      return (
                        <div key={sec.id} className="lib-sec-row">
                          <button
                            type="button"
                            className={`lib-nav-btn ${secActive ? "active" : ""} ${dragOverSec === sec.id ? "drop-target" : ""}`}
                            aria-current={secActive ? "page" : undefined}
                            onClick={(e) => pickScope({ mode: "section", notebookId: nb.id, sectionId: sec.id }, e.currentTarget)}
                            onDoubleClick={() => setRenaming({ kind: "section", id: sec.id, value: sec.name })}
                            {...dropHandlers(sec.id, `${nb.name} / ${sec.name}`)}
                          >
                            {secActive && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
                            <span
                              className="lib-sec-dot"
                              style={{ background: sec.color || nb.color || "var(--accent)" }}
                            />
                            <span className="lib-nav-btn-label">{sec.name}</span>
                            <span className="lib-nav-count">{sec.item_count}</span>
                          </button>
                          <div className="lib-nb-actions">
                            <button
                              type="button"
                              className="lib-row-act"
                              title={t("lib.rename")}
                              aria-label={t("lib.rename")}
                              onClick={() => setRenaming({ kind: "section", id: sec.id, value: sec.name })}
                            >
                              <PencilIcon size={11} />
                            </button>
                            {!sec.is_default && (
                              <button
                                type="button"
                                className="lib-row-act is-danger"
                                title={t("lib.deleteSection")}
                                aria-label={t("lib.deleteSection")}
                                onClick={() => setConfirmDelete({ kind: "section", id: sec.id, name: sec.name })}
                              >
                                <TrashIcon size={11} />
                              </button>
                            )}
                          </div>
                        </div>
                      );
                    })}
                    <Collapse open={creatingSecFor === nb.id}>
                      <div className="lib-inline-create">
                        <input
                          autoFocus={creatingSecFor === nb.id}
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
                    </Collapse>
                  </div>
                </Collapse>
              </div>
            );
          })}
        </div>
      </div>
      </LayoutGroup>

      <AnimatePresence>
        {confirmDelete && (
          <ConfirmModal
            key={`${confirmDelete.kind}-${confirmDelete.id}`}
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
      </AnimatePresence>
    </aside>
  );
}

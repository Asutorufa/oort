import { AnimatePresence, LayoutGroup, motion, useReducedMotion } from "motion/react";
import { useState, type Ref } from "react";
import { createPortal } from "react-dom";
import { errorText, library, type LibraryTree } from "../../api";
import {
  ArrowLeftIcon,
  CheckIcon,
  ChevronRightIcon,
  FolderIcon,
  LayersIcon,
  MoreIcon,
  PaletteIcon,
  PencilIcon,
  PinIcon,
  PlusIcon,
  TrashIcon,
  XIcon,
} from "../../brand/Icons";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { Collapse, SlideSwap } from "../../components/ui";
import { useContextMenu } from "../../components/workspace/workbench/useContextMenu";
import { useT } from "../../i18n";
import { glide, grow, unfold } from "../../lib/motion";
import { useScopeLook } from "../../theme/ThemeProvider";
import { LIBRARY_COLORS, NOTEBOOK_ICONS, NotebookGlyph } from "./notebookIcons";

export type LibraryScope =
  | { mode: "all" }
  | { mode: "pinned" }
  | { mode: "inbox" }
  | { mode: "recent" }
  | { mode: "notebook"; notebookId: string }
  | { mode: "section"; notebookId: string; sectionId: string };

export const DRAG_MIME = "application/x-oort-library-items";

type NavCtxState =
  | { x: number; y: number; kind: "notebook"; notebookId: string; page: "main" | "appearance" }
  | { x: number; y: number; kind: "section"; notebookId: string; sectionId: string; page: "main" | "appearance" };

interface Props {
  navRef?: Ref<HTMLElement>;
  collapsed?: boolean;
  tree: LibraryTree | null;
  scope: LibraryScope;
  onSelectScope: (scope: LibraryScope, trigger?: HTMLElement | null) => void;
  onReloadTree: () => void;
  onDropItems: (itemIds: string[], sectionId: string, sectionLabel: string) => void;
  onCloseMobile?: () => void;
}

export function LibraryNav({ navRef, collapsed = false, tree, scope, onSelectScope, onReloadTree, onDropItems, onCloseMobile }: Props) {
  const t = useT();
  const toast = useToast();
  const reduced = useReducedMotion();
  const look = useScopeLook();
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
  const { menu: ctxMenu, setMenu: setCtxMenu, ref: ctxRef } = useContextMenu<NavCtxState>();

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
      const color = LIBRARY_COLORS[(tree?.notebooks.length ?? 0) % LIBRARY_COLORS.length];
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
      const color = LIBRARY_COLORS[existingCount % LIBRARY_COLORS.length];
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

  const handleUpdateNotebookStyle = async (id: string, patch: { color?: string; icon?: string }) => {
    try {
      await library.updateNotebook(id, patch);
      onReloadTree();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleUpdateSectionColor = async (id: string, color: string) => {
    try {
      await library.updateSection(id, { color });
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

  const ctxNotebook = ctxMenu ? (userNotebooks.find((n) => n.id === ctxMenu.notebookId) ?? null) : null;
  const ctxSection =
    ctxMenu?.kind === "section" && ctxNotebook
      ? (ctxNotebook.sections.find((s) => s.id === ctxMenu.sectionId) ?? null)
      : null;

  const openNotebookMenu = (x: number, y: number, notebookId: string) => {
    setCtxMenu({ x, y, kind: "notebook", notebookId, page: "main" });
  };

  const openSectionMenu = (x: number, y: number, notebookId: string, sectionId: string) => {
    setCtxMenu({ x, y, kind: "section", notebookId, sectionId, page: "main" });
  };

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

  const activeColor =
    ctxMenu?.kind === "notebook"
      ? (ctxNotebook?.color || "")
      : (ctxSection?.color || ctxNotebook?.color || "");
  const activeIcon = ctxMenu?.kind === "notebook" ? (ctxNotebook?.icon?.trim() ?? "") : "";
  const isPresetColor = LIBRARY_COLORS.some((c) => c.toLowerCase() === activeColor.toLowerCase());

  return (
    <aside ref={navRef} className="lib-nav" aria-label={t("lib.title")} inert={collapsed || undefined}>
      <div className="lib-nav-inner">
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
              const isCtxTarget = ctxMenu?.kind === "notebook" && ctxMenu.notebookId === nb.id;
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
                        className={`lib-nav-btn ${nbActive ? "active" : ""} ${isCtxTarget ? "ctx-target" : ""} ${dragOverSec === `nb:${nb.id}` ? "drop-target" : ""}`}
                        aria-expanded={open}
                        aria-current={nbActive ? "page" : undefined}
                        onClick={() => toggleExpanded(nb.id)}
                        onContextMenu={(e) => {
                          e.preventDefault();
                          openNotebookMenu(e.clientX, e.clientY, nb.id);
                        }}
                        {...(defaultSec
                          ? dropHandlers(defaultSec.id, `${nb.name} / ${defaultSec.name}`, `nb:${nb.id}`)
                          : {})}
                      >
                        {nbActive && <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />}
                        <motion.span
                          className="lib-nb-chev"
                          aria-hidden="true"
                          initial={false}
                          animate={{ rotate: open ? 90 : 0 }}
                          transition={unfold}
                        >
                          <ChevronRightIcon size={12} />
                        </motion.span>
                        <NotebookGlyph icon={nb.icon} color={nb.color} size={13} />
                        <span className="lib-nav-btn-label">{nb.name}</span>
                        <span className="lib-nav-count">{nb.item_count}</span>
                      </button>
                      <button
                        type="button"
                        className="lib-row-act lib-touch-more"
                        aria-label={t("lib.more")}
                        onClick={(e) => {
                          const r = e.currentTarget.getBoundingClientRect();
                          openNotebookMenu(r.right, r.bottom + 4, nb.id);
                        }}
                      >
                        <MoreIcon size={13} />
                      </button>
                    </div>
                  )}

                  <Collapse open={open}>
                    <div className="lib-sec-list">
                      {nb.sections.map((sec) => {
                        const secActive = scope.mode === "section" && scope.sectionId === sec.id;
                        const isSecCtxTarget = ctxMenu?.kind === "section" && ctxMenu.sectionId === sec.id;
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
                              className={`lib-nav-btn ${secActive ? "active" : ""} ${isSecCtxTarget ? "ctx-target" : ""} ${dragOverSec === sec.id ? "drop-target" : ""}`}
                              aria-current={secActive ? "page" : undefined}
                              onClick={(e) => pickScope({ mode: "section", notebookId: nb.id, sectionId: sec.id }, e.currentTarget)}
                              onContextMenu={(e) => {
                                e.preventDefault();
                                openSectionMenu(e.clientX, e.clientY, nb.id, sec.id);
                              }}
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
                            <button
                              type="button"
                              className="lib-row-act lib-touch-more"
                              aria-label={t("lib.more")}
                              onClick={(e) => {
                                const r = e.currentTarget.getBoundingClientRect();
                                openSectionMenu(r.right, r.bottom + 4, nb.id, sec.id);
                              }}
                            >
                              <MoreIcon size={13} />
                            </button>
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
      </div>

      {createPortal(
        <AnimatePresence>
          {ctxMenu && ctxNotebook && (ctxMenu.kind === "notebook" || ctxSection) && (
            <motion.div
              key="lib-nav-ctx-menu"
              ref={ctxRef}
              className="menu-pop lib-ctx-menu lib-slide-pop"
              {...look}
              role="menu"
              style={{ left: ctxMenu.x, top: ctxMenu.y, transformOrigin: "0 0" }}
              variants={reduced ? undefined : grow}
              initial={reduced ? false : "hidden"}
              animate={reduced ? undefined : "shown"}
              exit={reduced ? undefined : "exit"}
              onPointerDown={(e) => e.stopPropagation()}
              onContextMenu={(e) => e.preventDefault()}
            >
              <SlideSwap id={`${ctxMenu.kind}:${ctxMenu.page}`} at={ctxMenu.page === "appearance" ? 1 : 0}>
                {ctxMenu.page === "main" ? (
                  <div className="menu-list">
                    {ctxMenu.kind === "notebook" && (
                      <button
                        type="button"
                        role="menuitem"
                        className="menu-item"
                        onClick={() => {
                          const nbId = ctxNotebook.id;
                          setCtxMenu(null);
                          setCreatingSecFor(nbId);
                          setNewSecName("");
                          setExpanded((prev) => ({ ...prev, [nbId]: true }));
                        }}
                      >
                        <span className="menu-item-icon"><PlusIcon size={14} /></span>
                        <span className="menu-item-label">{t("lib.newSection")}</span>
                      </button>
                    )}
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      onClick={() =>
                        setCtxMenu((prev) => (prev ? { ...prev, page: "appearance" } : null))
                      }
                    >
                      <span className="menu-item-icon"><PaletteIcon size={14} /></span>
                      <span className="menu-item-label">
                        {ctxMenu.kind === "notebook" ? t("lib.customize") : t("lib.color")}
                      </span>
                      <ChevronRightIcon size={13} />
                    </button>
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item"
                      onClick={() => {
                        if (ctxMenu.kind === "notebook") {
                          setRenaming({ kind: "notebook", id: ctxNotebook.id, value: ctxNotebook.name });
                        } else if (ctxSection) {
                          setRenaming({ kind: "section", id: ctxSection.id, value: ctxSection.name });
                        }
                        setCtxMenu(null);
                      }}
                    >
                      <span className="menu-item-icon"><PencilIcon size={14} /></span>
                      <span className="menu-item-label">{t("lib.rename")}</span>
                    </button>
                    {(ctxMenu.kind === "notebook" || (ctxSection && !ctxSection.is_default)) && (
                      <>
                        <div className="lib-ctx-divider" />
                        <button
                          type="button"
                          role="menuitem"
                          className="menu-item danger-item"
                          onClick={() => {
                            if (ctxMenu.kind === "notebook") {
                              setConfirmDelete({ kind: "notebook", id: ctxNotebook.id, name: ctxNotebook.name });
                            } else if (ctxSection) {
                              setConfirmDelete({ kind: "section", id: ctxSection.id, name: ctxSection.name });
                            }
                            setCtxMenu(null);
                          }}
                        >
                          <span className="menu-item-icon"><TrashIcon size={14} /></span>
                          <span className="menu-item-label">
                            {ctxMenu.kind === "notebook" ? t("lib.deleteNotebook") : t("lib.deleteSection")}
                          </span>
                        </button>
                      </>
                    )}
                  </div>
                ) : (
                  <div className="menu-list lib-appear-menu">
                    <button
                      type="button"
                      role="menuitem"
                      className="menu-item lib-ver-back"
                      onClick={() => setCtxMenu((prev) => (prev ? { ...prev, page: "main" } : null))}
                    >
                      <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
                      <span className="menu-item-label">
                        {ctxMenu.kind === "notebook" ? t("lib.customize") : t("lib.color")}
                      </span>
                    </button>
                    <div className="lib-ctx-divider" />

                    <div className="lib-appear-section">
                      <div className="lib-appear-label">{t("lib.color")}</div>
                      <div className="lib-swatch-grid">
                        {LIBRARY_COLORS.map((c) => {
                          const selected = activeColor.toLowerCase() === c.toLowerCase();
                          return (
                            <button
                              key={c}
                              type="button"
                              className={`lib-swatch-btn ${selected ? "selected" : ""}`}
                              style={{ background: c }}
                              aria-label={c}
                              aria-pressed={selected}
                              onClick={() => {
                                if (ctxMenu.kind === "notebook") {
                                  void handleUpdateNotebookStyle(ctxNotebook.id, { color: c });
                                } else if (ctxSection) {
                                  void handleUpdateSectionColor(ctxSection.id, c);
                                }
                              }}
                            >
                              {selected && <CheckIcon size={11} />}
                            </button>
                          );
                        })}
                        <label
                          className={`lib-swatch-btn lib-swatch-custom ${activeColor && !isPresetColor ? "selected" : ""}`}
                          style={activeColor && !isPresetColor ? { background: activeColor } : undefined}
                          title={t("lib.customColor")}
                        >
                          <PaletteIcon size={11} />
                          <input
                            type="color"
                            value={/^#[0-9a-fA-F]{6}$/.test(activeColor) ? activeColor : "#6366f1"}
                            aria-label={t("lib.customColor")}
                            onChange={(e) => {
                              const next = e.target.value;
                              if (ctxMenu.kind === "notebook") {
                                void handleUpdateNotebookStyle(ctxNotebook.id, { color: next });
                              } else if (ctxSection) {
                                void handleUpdateSectionColor(ctxSection.id, next);
                              }
                            }}
                          />
                        </label>
                      </div>
                    </div>

                    {ctxMenu.kind === "notebook" && (
                      <div className="lib-appear-section">
                        <div className="lib-appear-label">{t("lib.icon")}</div>
                        <div className="lib-icon-grid">
                          {NOTEBOOK_ICONS.map((opt) => {
                            const selected = activeIcon === opt.id;
                            return (
                              <button
                                key={opt.id || "dot"}
                                type="button"
                                className={`lib-icon-pick ${selected ? "selected" : ""}`}
                                title={opt.label}
                                aria-label={opt.label}
                                aria-pressed={selected}
                                onClick={() => void handleUpdateNotebookStyle(ctxNotebook.id, { icon: opt.id })}
                              >
                                <NotebookGlyph icon={opt.id} color={selected ? activeColor : undefined} size={14} />
                              </button>
                            );
                          })}
                        </div>
                      </div>
                    )}
                  </div>
                )}
              </SlideSwap>
            </motion.div>
          )}
        </AnimatePresence>,
        document.body,
      )}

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

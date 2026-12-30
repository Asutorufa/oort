import { AnimatePresence, LayoutGroup, motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
import { errorText, library, type LibrarySection, type LibraryTree } from "../../api";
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
import { Collapse, Fold, Rolling, SlideSwap } from "../../components/ui";
import { useContextMenu } from "../../components/workspace/workbench/useContextMenu";
import { useT } from "../../i18n";
import { glide, grow, snappy, unfold } from "../../lib/motion";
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
  onDropItems: (itemIds: string[], sectionId: string, sectionLabel: string) => void;
  onCloseMobile?: () => void;
}

/** The name of a new or renamed notebook or section: Enter or leaving it takes the name, Esc does not. */
function NameField({ initial = "", placeholder, onDone }: { initial?: string; placeholder?: string; onDone: (name: string | null) => void }) {
  const [value, setValue] = useState(initial);
  // The field also loses the focus as it closes.
  const done = useRef(false);
  const finish = (name: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(name);
  };
  return (
    <div className="lib-inline-create">
      <input
        autoFocus
        value={value}
        placeholder={placeholder}
        // Opened again while it was still closing.
        onFocus={() => {
          done.current = false;
        }}
        onChange={(e) => setValue(e.target.value)}
        onKeyDown={(e) => {
          // Enter also picks the candidate of an input method.
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Enter") finish(value.trim() || null);
          if (e.key === "Escape") finish(null);
        }}
        onBlur={() => finish(value.trim() || null)}
      />
    </div>
  );
}

/** Any color. The picker reports every step of a drag; only where it comes to rest is saved. */
function CustomColor({ color, custom, onPick }: { color: string; custom: boolean; onPick: (color: string) => void }) {
  const t = useT();
  const [draft, setDraft] = useState<string | null>(null);
  const pick = useRef(onPick);
  pick.current = onPick;
  useEffect(() => {
    if (draft === null) return;
    const timer = window.setTimeout(() => {
      pick.current(draft);
      setDraft(null);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [draft]);
  const shown = draft ?? color;
  const selected = custom || draft !== null;
  return (
    <label
      className={`lib-swatch-btn lib-swatch-custom ${selected ? "selected" : ""}`}
      style={selected ? { background: shown } : undefined}
      title={t("lib.customColor")}
    >
      <PaletteIcon size={11} />
      <input
        type="color"
        value={/^#[0-9a-fA-F]{6}$/.test(shown) ? shown : "#6366f1"}
        aria-label={t("lib.customColor")}
        onChange={(e) => setDraft(e.target.value)}
      />
    </label>
  );
}

const Tick = ({ on }: { on: boolean }) => (
  <AnimatePresence initial={false}>
    {on && (
      <motion.span className="lib-swatch-tick" initial={{ scale: 0 }} animate={{ scale: 1 }} exit={{ scale: 0 }} transition={snappy}>
        <CheckIcon size={11} />
      </motion.span>
    )}
  </AnimatePresence>
);
const Highlight = () => <motion.span layoutId="lib-nav-active" className="lib-nav-highlight" transition={glide} />;
/** Rolls when it changes; empty until the tree is loaded. */
const Count = ({ n }: { n?: number }) => n !== undefined && <Rolling className="lib-nav-count" text={String(n)} at={n} />;

export function LibraryNav({ navRef, collapsed = false, tree, scope, onSelectScope, onDropItems, onCloseMobile }: Props) {
  const t = useT();
  const toast = useToast();
  const reduced = useReducedMotion();
  const look = useScopeLook();
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  const [dragOverSec, setDragOverSec] = useState<string | null>(null);
  const [creatingNb, setCreatingNb] = useState(false);
  const [creatingSecFor, setCreatingSecFor] = useState<string | null>(null);
  const [renaming, setRenaming] = useState<
    { kind: "notebook" | "section"; id: string } | null
  >(null);
  const [confirmDelete, setConfirmDelete] = useState<
    { kind: "notebook"; id: string; name: string } | { kind: "section"; id: string; name: string } | null
  >(null);
  const { menu: ctxMenu, setMenu: setCtxMenu, ref: ctxRef } = useContextMenu<NavCtxState>();

  const isExpanded = (id: string) => expanded[id] !== false;
  const toggleExpanded = (id: string) => setExpanded((prev) => ({ ...prev, [id]: !isExpanded(id) }));

  const attempt = async (act: () => Promise<unknown>) => {
    try {
      await act();
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleCreateNotebook = (name: string | null) => {
    setCreatingNb(false);
    if (!name) return;
    void attempt(async () => {
      const color = LIBRARY_COLORS[(tree?.notebooks.length ?? 0) % LIBRARY_COLORS.length];
      const { id, sections } = await library.createNotebook({ name, color });
      onSelectScope(sections[0] ? { mode: "section", notebookId: id, sectionId: sections[0].id } : { mode: "notebook", notebookId: id });
    });
  };

  const handleCreateSection = (notebookId: string, existing: LibrarySection[], name: string | null) => {
    setCreatingSecFor(null);
    if (!name) return;
    void attempt(async () => {
      const color = LIBRARY_COLORS[existing.length % LIBRARY_COLORS.length];
      const created = await library.createSection({ notebook_id: notebookId, name, color });
      onSelectScope({ mode: "section", notebookId, sectionId: created.id });
    });
  };

  const handleRename = (before: string, name: string | null) => {
    setRenaming(null);
    if (!renaming || !name || name === before) return;
    const { kind, id } = renaming;
    void attempt(() => (kind === "notebook" ? library.updateNotebook(id, { name }) : library.updateSection(id, { name })));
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
  const setColor = (color: string) => {
    if (ctxMenu?.kind === "notebook") void attempt(() => library.updateNotebook(ctxMenu.notebookId, { color }));
    else if (ctxMenu) void attempt(() => library.updateSection(ctxMenu.sectionId, { color }));
  };
  const activeIcon = ctxMenu?.kind === "notebook" ? (ctxNotebook?.icon?.trim() ?? "") : "";
  const isPresetColor = LIBRARY_COLORS.some((c) => c.toLowerCase() === activeColor.toLowerCase());

  const view = (mode: "all" | "pinned" | "inbox" | "recent", icon: ReactNode, label: string, count: number | undefined, extra = {}, className = "") => (
    <button
      type="button"
      className={`lib-nav-btn ${scope.mode === mode ? "active" : ""} ${className}`}
      aria-current={scope.mode === mode ? "page" : undefined}
      onClick={(e) => onSelectScope({ mode }, e.currentTarget)}
      {...extra}
    >
      {scope.mode === mode && <Highlight />}
      {icon}
      <span className="lib-nav-btn-label">{label}</span>
      <Count n={count} />
    </button>
  );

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
            {view("all", <LayersIcon size={14} />, t("lib.view.all"), tree?.total_items)}
            {view("pinned", <PinIcon size={14} />, t("lib.view.pinned"), tree?.pinned_items)}
            {view(
              "inbox",
              <FolderIcon size={14} />,
              t("lib.view.inbox"),
              inboxNb?.item_count,
              dropHandlers(inboxSectionId, t("lib.view.inbox")),
              dragOverSec === inboxSectionId ? "drop-target" : "",
            )}
            {view("recent", <LayersIcon size={14} />, t("lib.view.recentCanvases"), tree?.recent_canvases_count)}
          </div>

          <div className="lib-nav-heading">
            <span>{t("lib.notebooks")}</span>
            <button
              type="button"
              className="lib-row-act"
              title={t("lib.newNotebook")}
              aria-label={t("lib.newNotebook")}
              onClick={() => setCreatingNb(true)}
            >
              <PlusIcon size={13} />
            </button>
          </div>

          <Collapse open={creatingNb}>
            <NameField placeholder={t("lib.notebookPlaceholder")} onDone={handleCreateNotebook} />
          </Collapse>

          <div className="lib-nav-group">
            {/* The first notebooks are simply there; only later ones fold in. */}
            <AnimatePresence key={tree ? "tree" : "none"} initial={false}>
              {userNotebooks.map((nb) => {
                const open = isExpanded(nb.id);
                const nbActive = scope.mode === "notebook" && scope.notebookId === nb.id;
                const isCtxTarget = ctxMenu?.kind === "notebook" && ctxMenu.notebookId === nb.id;
                const defaultSec = nb.sections[0];
                const isRenamingNb = renaming?.kind === "notebook" && renaming.id === nb.id;
                return (
                  <Fold key={nb.id}>
                    <div className="lib-nb-block">
                      {isRenamingNb ? (
                        <NameField initial={nb.name} onDone={(name) => handleRename(nb.name, name)} />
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
                            {nbActive && <Highlight />}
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
                            <Count n={nb.item_count} />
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
                          <AnimatePresence initial={false}>
                            {nb.sections.map((sec) => {
                              const secActive = scope.mode === "section" && scope.sectionId === sec.id;
                              const isSecCtxTarget = ctxMenu?.kind === "section" && ctxMenu.sectionId === sec.id;
                              const isRenamingSec = renaming?.kind === "section" && renaming.id === sec.id;
                              return (
                                <Fold key={sec.id}>
                                  {isRenamingSec ? (
                                    <NameField initial={sec.name} onDone={(name) => handleRename(sec.name, name)} />
                                  ) : (
                                    <div className="lib-sec-row">
                                      <button
                                        type="button"
                                        className={`lib-nav-btn ${secActive ? "active" : ""} ${isSecCtxTarget ? "ctx-target" : ""} ${dragOverSec === sec.id ? "drop-target" : ""}`}
                                        aria-current={secActive ? "page" : undefined}
                                        onClick={(e) => onSelectScope({ mode: "section", notebookId: nb.id, sectionId: sec.id }, e.currentTarget)}
                                        onContextMenu={(e) => {
                                          e.preventDefault();
                                          openSectionMenu(e.clientX, e.clientY, nb.id, sec.id);
                                        }}
                                        {...dropHandlers(sec.id, `${nb.name} / ${sec.name}`)}
                                      >
                                        {secActive && <Highlight />}
                                        <span
                                          className="lib-sec-dot"
                                          style={{ background: sec.color || nb.color || "var(--accent)" }}
                                        />
                                        <span className="lib-nav-btn-label">{sec.name}</span>
                                        <Count n={sec.item_count} />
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
                                  )}
                                </Fold>
                              );
                            })}
                          </AnimatePresence>
                          <Collapse open={creatingSecFor === nb.id}>
                            <NameField
                              placeholder={t("lib.sectionPlaceholder")}
                              onDone={(name) => handleCreateSection(nb.id, nb.sections, name)}
                            />
                          </Collapse>
                        </div>
                      </Collapse>
                    </div>
                  </Fold>
                );
              })}
            </AnimatePresence>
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
                          setRenaming({ kind: "notebook", id: ctxNotebook.id });
                        } else if (ctxSection) {
                          setRenaming({ kind: "section", id: ctxSection.id });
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
                      className="menu-item lib-menu-back"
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
                              onClick={() => setColor(c)}
                            >
                              <Tick on={selected} />
                            </button>
                          );
                        })}
                        <CustomColor color={activeColor} custom={Boolean(activeColor) && !isPresetColor} onPick={setColor} />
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
                                onClick={() => void attempt(() => library.updateNotebook(ctxNotebook.id, { icon: opt.id }))}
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

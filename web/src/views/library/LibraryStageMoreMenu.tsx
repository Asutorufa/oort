import { useRef, useState } from "react";
import type { LibraryItemDetail, LibraryTree, LibraryVersionMeta } from "../../api";
import {
  ArrowLeftIcon,
  ChatBubbleIcon,
  CheckIcon,
  ChevronRightIcon,
  CopyIcon,
  FolderIcon,
  HistoryIcon,
  MoreIcon,
  PencilIcon,
  PinIcon,
  PlusIcon,
  TrashIcon,
} from "../../brand/Icons";
import { Popover, SlideSwap } from "../../components/ui";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { NotebookGlyph } from "./notebookIcons";

type MorePage = "main" | "versions" | "move-notebooks" | "move-sections";

interface Props {
  item: LibraryItemDetail;
  tree: LibraryTree | null;
  versions: LibraryVersionMeta[];
  viewingVersion: number | null;
  tagCount: number;
  embedded?: boolean;
  onEditInChat: () => void;
  onCopyLink: () => void;
  onTogglePin: () => void;
  onSelectVersion: (version: number) => void;
  onOpenTags: () => void;
  onAddSubpage?: (parent: LibraryItemDetail) => void;
  onMoveItem?: (id: string, sectionId: string, sectionLabel: string) => void;
  onRequestDelete: () => void;
}

export function LibraryStageMoreMenu({
  item,
  tree,
  versions,
  viewingVersion,
  tagCount,
  embedded = false,
  onEditInChat,
  onCopyLink,
  onTogglePin,
  onSelectVersion,
  onOpenTags,
  onAddSubpage,
  onMoveItem,
  onRequestDelete,
}: Props) {
  const t = useT();
  const [open, setOpen] = useState(false);
  const [page, setPage] = useState<MorePage>("main");
  const [moveNotebookId, setMoveNotebookId] = useState<string | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);

  const close = () => {
    setOpen(false);
    setPage("main");
    setMoveNotebookId(null);
  };

  return (
    <>
      <button
        ref={btnRef}
        type="button"
        className={`insp-icon ${open ? "on" : ""}`}
        title={t("lib.more")}
        aria-label={t("lib.more")}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => {
          setPage("main");
          setMoveNotebookId(null);
          setOpen((o) => !o);
        }}
      >
        <MoreIcon size={14} />
      </button>
      <Popover
        anchor={btnRef}
        open={open}
        onClose={close}
        placement="bottom"
        align="end"
        className="menu-pop lib-slide-pop"
        role="menu"
      >
        <SlideSwap
          id={`${page}:${moveNotebookId ?? ""}`}
          at={page === "move-sections" ? 2 : page === "main" ? 0 : 1}
        >
          {page === "main" ? (
            <div className="menu-list">
              {!embedded && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item lib-mobile-only"
                  onClick={() => {
                    close();
                    onEditInChat();
                  }}
                >
                  <span className="menu-item-icon"><ChatBubbleIcon size={14} /></span>
                  <span className="menu-item-label">{t("lib.editInChat")}</span>
                </button>
              )}
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  close();
                  onCopyLink();
                }}
              >
                <span className="menu-item-icon"><CopyIcon size={14} /></span>
                <span className="menu-item-label">{t("lib.copyLink")}</span>
              </button>
              <button
                type="button"
                role="menuitem"
                className={`menu-item ${embedded ? "" : "lib-mobile-only"}`}
                onClick={() => {
                  close();
                  onTogglePin();
                }}
              >
                <span className="menu-item-icon"><PinIcon size={14} /></span>
                <span className="menu-item-label">{item.pinned ? t("lib.unpin") : t("lib.pin")}</span>
              </button>
              {onMoveItem && tree && tree.notebooks.length > 0 && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    setMoveNotebookId(null);
                    setPage("move-notebooks");
                  }}
                >
                  <span className="menu-item-icon"><FolderIcon size={14} /></span>
                  <span className="menu-item-label">{t("lib.moveTo")}</span>
                  <ChevronRightIcon size={13} />
                </button>
              )}
              {versions.length > 0 && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => setPage("versions")}
                >
                  <span className="menu-item-icon"><HistoryIcon size={14} /></span>
                  <span className="menu-item-label">
                    {t("lib.versions")} (v{viewingVersion ?? item.current_version})
                  </span>
                  <ChevronRightIcon size={13} />
                </button>
              )}
              <button
                type="button"
                role="menuitem"
                className="menu-item"
                onClick={() => {
                  close();
                  onOpenTags();
                }}
              >
                <span className="menu-item-icon"><PencilIcon size={14} /></span>
                <span className="menu-item-label">
                  {t("lib.editTags")}
                  {tagCount > 0 ? ` (${tagCount})` : ""}
                </span>
              </button>
              {!item.parent_id && onAddSubpage && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    close();
                    onAddSubpage(item);
                  }}
                >
                  <span className="menu-item-icon"><PlusIcon size={14} /></span>
                  <span className="menu-item-label">{t("lib.addSubpage")}</span>
                </button>
              )}
              {!embedded && item.source_session_id && (
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item"
                  onClick={() => {
                    close();
                    navigate("chat", item.source_session_id!);
                  }}
                >
                  <span className="menu-item-icon"><ChatBubbleIcon size={14} /></span>
                  <span className="menu-item-label">{t("lib.openChat")}</span>
                </button>
              )}
              <div className="lib-ctx-divider" />
              <button
                type="button"
                role="menuitem"
                className="menu-item danger-item"
                onClick={() => {
                  close();
                  onRequestDelete();
                }}
              >
                <span className="menu-item-icon"><TrashIcon size={14} /></span>
                <span className="menu-item-label">{t("lib.deleteItem")}</span>
              </button>
            </div>
          ) : page === "versions" ? (
            <div className="menu-list lib-ver-submenu">
              <button
                type="button"
                role="menuitem"
                className="menu-item lib-ver-back"
                onClick={() => setPage("main")}
              >
                <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
                <span className="menu-item-label">{t("lib.versions")}</span>
              </button>
              <div className="lib-ctx-divider" />
              <div className="lib-ver-list">
                {versions.map((v) => {
                  const active = (viewingVersion ?? item.current_version) === v.version;
                  return (
                    <button
                      key={v.version}
                      type="button"
                      role="menuitemradio"
                      aria-checked={active}
                      className={`menu-item ${active ? "active" : ""}`}
                      onClick={() => {
                        close();
                        onSelectVersion(v.version);
                      }}
                    >
                      <span className="menu-item-icon">
                        {active ? <CheckIcon size={13} /> : <HistoryIcon size={13} />}
                      </span>
                      <span className="menu-item-label">
                        v{v.version} · {v.author_kind === "agent" ? "AI" : "You"}
                        {v.summary ? ` — ${v.summary}` : ""}
                      </span>
                    </button>
                  );
                })}
              </div>
            </div>
          ) : page === "move-notebooks" ? (
            <div className="menu-list lib-ver-submenu">
              <button
                type="button"
                role="menuitem"
                className="menu-item lib-ver-back"
                onClick={() => setPage("main")}
              >
                <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
                <span className="menu-item-label">{t("lib.moveTo")}</span>
              </button>
              <div className="lib-ctx-divider" />
              <div className="lib-ver-list">
                {(tree?.notebooks ?? []).map((nb) => (
                  <button
                    key={nb.id}
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      if (nb.sections.length === 1) {
                        const only = nb.sections[0];
                        onMoveItem?.(item.id, only.id, nb.is_inbox ? nb.name : `${nb.name} / ${only.name}`);
                        close();
                      } else {
                        setMoveNotebookId(nb.id);
                        setPage("move-sections");
                      }
                    }}
                  >
                    <NotebookGlyph icon={nb.icon} color={nb.color} size={13} />
                    <span className="menu-item-label">{nb.name}</span>
                    {nb.sections.length > 1 && <ChevronRightIcon size={13} />}
                  </button>
                ))}
              </div>
            </div>
          ) : (
            (() => {
              const nb = (tree?.notebooks ?? []).find((n) => n.id === moveNotebookId);
              return (
                <div className="menu-list lib-ver-submenu">
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item lib-ver-back"
                    onClick={() => {
                      setMoveNotebookId(null);
                      setPage("move-notebooks");
                    }}
                  >
                    <span className="menu-item-icon"><ArrowLeftIcon size={13} /></span>
                    <span className="menu-item-label">{nb?.name ?? t("lib.notebooks")}</span>
                  </button>
                  <div className="lib-ctx-divider" />
                  <div className="lib-ver-list">
                    {(nb?.sections ?? []).map((sec) => (
                      <button
                        key={sec.id}
                        type="button"
                        role="menuitem"
                        className="menu-item"
                        onClick={() => {
                          onMoveItem?.(item.id, sec.id, `${nb?.name ?? ""} / ${sec.name}`);
                          close();
                        }}
                      >
                        <span
                          className="lib-sec-dot"
                          style={{ background: sec.color || nb?.color || "var(--accent)" }}
                        />
                        <span className="menu-item-label">{sec.name}</span>
                        {sec.id === item.section_id && <CheckIcon size={13} />}
                      </button>
                    ))}
                  </div>
                </div>
              );
            })()
          )}
        </SlideSwap>
      </Popover>
    </>
  );
}

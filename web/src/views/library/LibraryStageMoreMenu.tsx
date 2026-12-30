import { useRef, useState, type ReactNode } from "react";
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
import { LibraryMoveMenu } from "./LibraryMoveMenu";

type MorePage = "main" | "versions" | "move";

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

function Row({ icon, more, className = "", onClick, children }: { icon: ReactNode; more?: boolean; className?: string; onClick: () => void; children: ReactNode }) {
  return (
    <button type="button" role="menuitem" className={`menu-item ${className}`} onClick={onClick}>
      <span className="menu-item-icon">{icon}</span>
      <span className="menu-item-label">{children}</span>
      {more && <ChevronRightIcon size={13} />}
    </button>
  );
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
  const [notebookId, setNotebookId] = useState<string | null>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  const shown = viewingVersion ?? item.current_version;

  const show = (next: MorePage) => {
    setPage(next);
    setNotebookId(null);
  };
  const close = () => setOpen(false);
  /** Closes the menu and does what was picked. */
  const pick = (act: () => void) => () => {
    close();
    act();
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
          show("main");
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
        <SlideSwap id={`${page}:${notebookId ?? ""}`} at={page === "main" ? 0 : notebookId ? 2 : 1}>
          {page === "main" ? (
            <div className="menu-list">
              {!embedded && (
                <Row icon={<ChatBubbleIcon size={14} />} className="lib-mobile-only" onClick={pick(onEditInChat)}>
                  {t("lib.editInChat")}
                </Row>
              )}
              <Row icon={<CopyIcon size={14} />} onClick={pick(onCopyLink)}>
                {t("lib.copyLink")}
              </Row>
              <Row icon={<PinIcon size={14} />} className={embedded ? "" : "lib-mobile-only"} onClick={pick(onTogglePin)}>
                {item.pinned ? t("lib.unpin") : t("lib.pin")}
              </Row>
              {onMoveItem && tree && tree.notebooks.length > 0 && (
                <Row icon={<FolderIcon size={14} />} more onClick={() => show("move")}>
                  {t("lib.moveTo")}
                </Row>
              )}
              {versions.length > 0 && (
                <Row icon={<HistoryIcon size={14} />} more onClick={() => show("versions")}>
                  {t("lib.versions")} (v{shown})
                </Row>
              )}
              <Row icon={<PencilIcon size={14} />} onClick={pick(onOpenTags)}>
                {t("lib.editTags")}
                {tagCount > 0 ? ` (${tagCount})` : ""}
              </Row>
              {!item.parent_id && onAddSubpage && (
                <Row icon={<PlusIcon size={14} />} onClick={pick(() => onAddSubpage(item))}>
                  {t("lib.addSubpage")}
                </Row>
              )}
              {!embedded && item.source_session_id && (
                <Row icon={<ChatBubbleIcon size={14} />} onClick={pick(() => navigate("chat", item.source_session_id!))}>
                  {t("lib.openChat")}
                </Row>
              )}
              <div className="lib-ctx-divider" />
              <Row icon={<TrashIcon size={14} />} className="danger-item" onClick={pick(onRequestDelete)}>
                {t("lib.deleteItem")}
              </Row>
            </div>
          ) : page === "versions" ? (
            <div className="menu-list lib-menu-page">
              <Row icon={<ArrowLeftIcon size={13} />} className="lib-menu-back" onClick={() => show("main")}>
                {t("lib.versions")}
              </Row>
              <div className="lib-ctx-divider" />
              <div className="lib-menu-scroll">
                {versions.map((v) => (
                  <button
                    key={v.version}
                    type="button"
                    role="menuitemradio"
                    aria-checked={shown === v.version}
                    className={`menu-item ${shown === v.version ? "active" : ""}`}
                    onClick={pick(() => onSelectVersion(v.version))}
                  >
                    <span className="menu-item-icon">
                      {shown === v.version ? <CheckIcon size={13} /> : <HistoryIcon size={13} />}
                    </span>
                    <span className="menu-item-label">
                      v{v.version} · {t(v.author_kind === "agent" ? "lib.byAgent" : "lib.byUser")}
                      {v.summary ? ` — ${v.summary}` : ""}
                    </span>
                  </button>
                ))}
              </div>
            </div>
          ) : (
            <LibraryMoveMenu
              tree={tree}
              notebookId={notebookId}
              onNotebook={setNotebookId}
              sectionId={item.section_id}
              onBack={() => show("main")}
              onPick={(sectionId, label) => pick(() => onMoveItem?.(item.id, sectionId, label))()}
            />
          )}
        </SlideSwap>
      </Popover>
    </>
  );
}

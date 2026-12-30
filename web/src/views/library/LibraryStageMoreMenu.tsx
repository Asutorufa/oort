import { useRef, useState } from "react";
import type { LibraryItemDetail, LibraryTree, LibraryVersionMeta } from "../../api";
import {
  ArrowLeftIcon,
  ChatBubbleIcon,
  CheckIcon,
  CopyIcon,
  DiffIcon,
  ExternalLinkIcon,
  FolderIcon,
  HistoryIcon,
  MoreIcon,
  PencilIcon,
  PinIcon,
  PlusIcon,
  ShareIcon,
  TrashIcon,
} from "../../brand/Icons";
import { useCanvasShare, type CanvasShareTarget } from "../../components/share/useCanvasShare";
import { Popover, SlideSwap } from "../../components/ui";
import { MenuRow } from "../../components/ui/MenuRow";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { LibraryMoveMenu } from "./LibraryMoveMenu";

type MorePage = "main" | "versions" | "move" | "share";

interface Props {
  item: LibraryItemDetail;
  tree: LibraryTree | null;
  versions: LibraryVersionMeta[];
  viewingVersion: number | null;
  tagCount: number;
  embedded?: boolean;
  /** The bar has no room: what has a button there otherwise is in the menu. */
  compact: boolean;
  shareTarget: CanvasShareTarget;
  /** The changes are shown. */
  diff: boolean;
  /** Without an older version there is nothing to compare with. */
  onToggleDiff?: () => void;
  onOpenFullLibrary?: () => void;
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
  compact,
  shareTarget,
  diff,
  onToggleDiff,
  onOpenFullLibrary,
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
  const { busy: sharing, actions: shareActions } = useCanvasShare(shareTarget);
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
              {onOpenFullLibrary && (
                <MenuRow icon={<ExternalLinkIcon size={14} />} onClick={pick(onOpenFullLibrary)}>
                  {t("lib.openInFullLibrary")}
                </MenuRow>
              )}
              {compact && onToggleDiff && (
                <MenuRow icon={<DiffIcon size={14} />} onClick={pick(onToggleDiff)}>
                  {t(diff ? "lib.preview" : "lib.diff")}
                </MenuRow>
              )}
              {compact && !embedded && (
                <MenuRow icon={<ChatBubbleIcon size={14} />} onClick={pick(onEditInChat)}>
                  {t("lib.editInChat")}
                </MenuRow>
              )}
              <MenuRow icon={<CopyIcon size={14} />} onClick={pick(onCopyLink)}>
                {t("lib.copyLink")}
              </MenuRow>
              {compact && (
                <MenuRow icon={<ShareIcon size={14} />} more disabled={sharing || !shareTarget.content.trim()} onClick={() => show("share")}>
                  {t("share.canvas")}
                </MenuRow>
              )}
              {(embedded || compact) && (
                <MenuRow icon={<PinIcon size={14} />} onClick={pick(onTogglePin)}>
                  {item.pinned ? t("lib.unpin") : t("lib.pin")}
                </MenuRow>
              )}
              {onMoveItem && tree && tree.notebooks.length > 0 && (
                <MenuRow icon={<FolderIcon size={14} />} more onClick={() => show("move")}>
                  {t("lib.moveTo")}
                </MenuRow>
              )}
              {versions.length > 0 && (
                <MenuRow icon={<HistoryIcon size={14} />} more onClick={() => show("versions")}>
                  {t("lib.versions")} (v{shown})
                </MenuRow>
              )}
              <MenuRow icon={<PencilIcon size={14} />} onClick={pick(onOpenTags)}>
                {t("lib.editTags")}
                {tagCount > 0 ? ` (${tagCount})` : ""}
              </MenuRow>
              {!item.parent_id && onAddSubpage && (
                <MenuRow icon={<PlusIcon size={14} />} onClick={pick(() => onAddSubpage(item))}>
                  {t("lib.addSubpage")}
                </MenuRow>
              )}
              {!embedded && item.source_session_id && (
                <MenuRow icon={<ChatBubbleIcon size={14} />} onClick={pick(() => navigate("chat", item.source_session_id!))}>
                  {t("lib.openChat")}
                </MenuRow>
              )}
              <div className="lib-ctx-divider" />
              <MenuRow icon={<TrashIcon size={14} />} className="danger-item" onClick={pick(onRequestDelete)}>
                {t("lib.deleteItem")}
              </MenuRow>
            </div>
          ) : page === "share" ? (
            <div className="menu-list lib-menu-page">
              <MenuRow icon={<ArrowLeftIcon size={13} />} className="lib-menu-back" onClick={() => show("main")}>
                {t("share.canvas")}
              </MenuRow>
              <div className="lib-ctx-divider" />
              {shareActions.map((a) => (
                <MenuRow key={a.label} icon={a.icon} onClick={pick(() => void a.run())}>
                  {a.label}
                </MenuRow>
              ))}
            </div>
          ) : page === "versions" ? (
            <div className="menu-list lib-menu-page">
              <MenuRow icon={<ArrowLeftIcon size={13} />} className="lib-menu-back" onClick={() => show("main")}>
                {t("lib.versions")}
              </MenuRow>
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

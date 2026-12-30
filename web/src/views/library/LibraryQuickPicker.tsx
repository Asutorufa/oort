import { useEffect, useRef, useState, type KeyboardEvent, type RefObject } from "react";
import { getCachedLibraryItem, library, type LibraryItemSummary, type LibraryTree } from "../../api";
import { ArrowLeftIcon, CheckIcon, PinIcon, PlusIcon, SearchIcon, Spinner } from "../../brand/Icons";
import { Popover } from "../../components/ui";
import { useMediaQuery } from "../../hooks/useQuoteSelection";
import { useT } from "../../i18n";
import { formatLibraryExcerpt } from "../../lib/libraryExcerpt";
import { existingScope, newNoteSection, scopeOfItem, scopePath, type LibraryScope } from "../../lib/libraryScope";
import { LibraryQuickNav } from "./LibraryQuickNav";
import { SearchClear } from "./SearchClear";
import { useLibraryItems } from "./useLibrarySearch";

interface Props {
  anchor: RefObject<HTMLElement | null>;
  open: boolean;
  activeId?: string | null;
  align?: "start" | "end";
  onClose: () => void;
  onSelect: (id: string) => void;
  /** Without a section the note goes into the inbox. */
  onNewNote?: (sectionId?: string) => void;
}

/**
 * Opens an item of the Library (shared by ChatHeader and the embedded LibraryStage): browsed by
 * notebook and section, or found by typing, across all of them.
 */
export function LibraryQuickPicker({ open, onClose, anchor, align = "end", ...rest }: Props) {
  // Kept while it is closed, so that the next time it opens with something in it.
  const [tree, setTree] = useState<LibraryTree | null>(null);
  const [scope, setScope] = useState<LibraryScope>({ mode: "all" });
  // Esc leads back to the button; a click into a frame stays there.
  const dismiss = () => {
    if (!(document.activeElement instanceof HTMLIFrameElement)) anchor.current?.focus({ preventScroll: true });
    onClose();
  };
  return (
    <Popover anchor={anchor} open={open} onClose={dismiss} placement="bottom" align={align} className="menu-pop model-pop with-side lib-quick-pop" role="dialog">
      <Picker {...rest} onClose={onClose} tree={tree} setTree={setTree} scope={existingScope(tree, scope)} setScope={setScope} />
    </Popover>
  );
}

interface PickerProps extends Omit<Props, "open" | "anchor" | "align"> {
  tree: LibraryTree | null;
  setTree: (tree: LibraryTree) => void;
  scope: LibraryScope;
  setScope: (scope: LibraryScope) => void;
}

function Picker({ activeId = null, onClose, onSelect, onNewNote, tree, setTree, scope, setScope }: PickerProps) {
  const t = useT();
  const [query, setQuery] = useState("");
  const searching = query.trim() !== "";
  // One column at a time: the notebooks are a page of their own, behind the button over the items.
  const narrow = useMediaQuery("(max-width: 560px)");
  const [choosing, setChoosing] = useState(false);
  /** The user went somewhere: the open item no longer decides what is shown. */
  const moved = useRef(false);
  const { items, settled, more } = useLibraryItems(query, scope, { limit: 40, delay: 140 });
  const list = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  /** Enter came before the answer to what was typed: its first row opens as soon as it is there. */
  const [entered, setEntered] = useState(false);

  useEffect(() => {
    let gone = false;
    void library.tree().then((next) => !gone && setTree(next), () => {});
    if (activeId) {
      const cached = getCachedLibraryItem(activeId);
      if (cached) setScope(scopeOfItem(cached));
      else void library.getItem(activeId).then((it) => !gone && !moved.current && setScope(scopeOfItem(it)), () => {});
    }
    return () => {
      gone = true;
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (settled && !searching) list.current?.querySelector(".lib-quick-row.active")?.scrollIntoView({ block: "nearest" });
  }, [settled, searching, scope]);

  const pick = (id: string) => {
    onSelect(id);
    onClose();
  };
  useEffect(() => {
    if (!entered || !settled) return;
    setEntered(false);
    if (items?.length) pick(items[0].id);
  }, [entered, settled]); // eslint-disable-line react-hooks/exhaustive-deps

  const go = (to: LibraryScope) => {
    moved.current = true;
    setScope(to);
    setChoosing(false);
    list.current?.scrollTo({ top: 0 });
  };

  // ↑ and ↓ walk through the column the focus is in, ← and → change it.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.nativeEvent.isComposing) return;
    const at = document.activeElement as HTMLElement | null;
    const typing = at === field.current;
    const side = e.currentTarget.querySelector<HTMLElement>(".model-pop-side");
    const column = !typing && side?.contains(at) ? side : list.current;
    const rows = [...((column ?? side)?.querySelectorAll<HTMLElement>(".lib-quick-row, .model-source") ?? [])];
    const i = at ? rows.indexOf(at) : -1;
    let to: HTMLElement | null | undefined;
    if (e.key === "ArrowDown") to = rows[i + 1];
    else if (e.key === "ArrowUp" && !typing) to = i > 0 ? rows[i - 1] : field.current;
    else if (e.key === "ArrowLeft" && column === list.current && i >= 0) to = side?.querySelector<HTMLElement>(".model-source.on");
    else if (e.key === "ArrowRight" && column === side && i >= 0) to = list.current?.querySelector<HTMLElement>(".lib-quick-row");
    else return;
    if (!to) return;
    e.preventDefault();
    to.focus();
  };

  const path = scopePath(tree, scope);
  // The name of a notebook is not known before the tree is there.
  const place = path ?? t(scope.mode === "all" || scope.mode === "pinned" || scope.mode === "inbox" ? `lib.view.${scope.mode}` : "lib.notebooks");
  const nav = <LibraryQuickNav tree={tree} scope={scope} onScope={go} />;
  const showNav = !searching && (!narrow || choosing);
  const showItems = searching || !narrow || !choosing;

  return (
    <div className="lib-quick" onKeyDown={onKeyDown}>
      <div className="lib-quick-head">
        <div className="lib-search-box">
          <SearchIcon size={13} />
          <input
            ref={field}
            autoFocus
            type="text"
            className="lib-search-input"
            placeholder={t("lib.searchPlaceholder")}
            aria-label={t("lib.searchPlaceholder")}
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setEntered(false);
            }}
            onKeyDown={(e) => {
              // Enter also picks the candidate of an input method.
              if (e.key !== "Enter" || e.nativeEvent.isComposing) return;
              e.preventDefault();
              setEntered(true);
            }}
          />
          <SearchClear
            shown={query !== ""}
            onClear={() => {
              setQuery("");
              field.current?.focus();
            }}
          />
        </div>
      </div>

      <div className="model-pop-body">
        {showNav && nav}
        {showItems && (
          <div className="model-pop-main">
            {narrow && !searching && (
              <button type="button" className="lib-quick-back" onClick={() => setChoosing(true)}>
                <ArrowLeftIcon size={14} />
                <span>{place}</span>
              </button>
            )}
            <div ref={list} className="lib-quick-list" role="group" aria-label={searching ? t("lib.searchPlaceholder") : place} aria-busy={!settled}>
              {!items ? (
                <div className="lib-quick-empty">
                  <Spinner size={14} />
                </div>
              ) : items.length === 0 ? (
                <div className="lib-quick-empty">{t("lib.emptyList")}</div>
              ) : (
                items.map((it) => <Row key={it.id} item={it} active={it.id === activeId} scope={searching ? null : scope} onPick={pick} />)
              )}
              {more && (
                <button type="button" className="menu-item lib-quick-more" onClick={more}>
                  {t("lib.loadMore")}
                </button>
              )}
            </div>
          </div>
        )}
      </div>

      {onNewNote && (
        <div className="lib-quick-foot">
          <button
            type="button"
            className="menu-item"
            onClick={() => {
              onClose();
              onNewNote(searching ? undefined : newNoteSection(tree, scope));
            }}
          >
            <span className="menu-item-icon">
              <PlusIcon size={14} />
            </span>
            <span className="menu-item-label">{t("lib.newNote")}</span>
            {!searching && path && <span className="pop-tag">{path}</span>}
          </button>
        </div>
      )}
    </div>
  );
}

/** `scope`: what is shown, whose name every row would repeat; `null` for a search. */
function Row({ item, active, scope, onPick }: { item: LibraryItemSummary; active: boolean; scope: LibraryScope | null; onPick: (id: string) => void }) {
  const kind = item.kind === "markdown" ? null : item.kind.toUpperCase();
  const where = scope?.mode === "section" || scope?.mode === "inbox" ? null : scope?.mode === "notebook" ? item.section_name : `${item.notebook_name} / ${item.section_name}`;
  const parts = [where, formatLibraryExcerpt(item.kind, item.excerpt)].filter(Boolean);
  return (
    <button type="button" className={`lib-quick-row ${active ? "active" : ""}`} aria-current={active || undefined} title={item.title} onClick={() => onPick(item.id)}>
      <span className="lib-quick-row-main">
        <span className="lib-quick-row-title">
          {item.pinned && <PinIcon size={11} />}
          <span>{item.title}</span>
        </span>
        {(kind || parts.length > 0) && (
          <span className="lib-quick-row-sub">
            {kind && <span className="lib-item-kind">{kind}</span>}
            {parts.map((p, i) => (
              <span key={i}>
                {(kind || i > 0) && <span className="lib-meta-sep"> · </span>}
                {p}
              </span>
            ))}
          </span>
        )}
      </span>
      {active && (
        <span className="pop-check" aria-hidden="true">
          <CheckIcon size={14} stroke={2} />
        </span>
      )}
    </button>
  );
}

import { useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import {
  errorText,
  library,
  type LibraryItemDetail,
  type LibraryVersionMeta,
} from "../../api";
import {
  ArrowLeftIcon,
  ChatBubbleIcon,
  CheckIcon,
  ChevronRightIcon,
  HistoryIcon,
  MaximizeIcon,
  MinimizeIcon,
  MoreIcon,
  PencilIcon,
  PinIcon,
  PlusIcon,
  SidebarIcon,
  TrashIcon,
  XIcon,
} from "../../brand/Icons";
import { buildCanvasSrcdoc, type CanvasThemeTokens } from "../../components/canvas/srcdoc";
import { Markdown } from "../../components/chat/LazyMarkdown";
import { ConfirmModal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { CanvasShare } from "../../components/share/CanvasShare";
import { Popover } from "../../components/ui";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { NEW_DRAFT, updateDraft } from "../../lib/drafts";
import { loadMermaid } from "../../lib/mermaid";
import { token, useTheme, type ThemeName } from "../../theme/ThemeProvider";
import { CodeEditor } from "../../components/workspace/workbench/CodeEditor";

function extForKind(kind: LibraryItemDetail["kind"]): string {
  switch (kind) {
    case "html":
      return "html";
    case "svg":
      return "svg";
    case "mermaid":
      return "mmd";
    default:
      return "md";
  }
}

function readThemeTokens(mode: "light" | "dark", theme: ThemeName): CanvasThemeTokens {
  const dark = mode === "dark";
  return {
    bg: token("--bg-canvas", mode, theme) || (dark ? "#141416" : "#FFFFFF"),
    surface: token("--bg-surface", mode, theme) || (dark ? "#1A1A1D" : "#FAFAFB"),
    text: token("--text-primary", mode, theme) || (dark ? "#F4F4F5" : "#18181B"),
    textSecondary: token("--text-secondary", mode, theme) || (dark ? "#B4B4BC" : "#52525B"),
    textMuted: token("--text-muted", mode, theme) || (dark ? "#7A7A82" : "#8E8E93"),
    border: token("--border-default", mode, theme) || (dark ? "rgba(255,255,255,0.12)" : "rgba(0,0,0,0.12)"),
    accent: token("--accent", mode, theme) || (dark ? "#5FA987" : "#2F6B52"),
  };
}

interface Props {
  item: LibraryItemDetail | null;
  navCollapsed: boolean;
  maximized: boolean;
  onToggleNav: () => void;
  onToggleMaximize: () => void;
  onUpdated: (detail: LibraryItemDetail) => void;
  onDeleted: (id: string) => void;
  onAddSubpage: (parent: LibraryItemDetail) => void;
  onBackMobile: () => void;
}

export function LibraryStage({
  item,
  navCollapsed,
  maximized,
  onToggleNav,
  onToggleMaximize,
  onUpdated,
  onDeleted,
  onAddSubpage,
  onBackMobile,
}: Props) {
  const t = useT();
  const toast = useToast();
  const { mode, theme } = useTheme();
  const [editing, setEditing] = useState(false);
  const [title, setTitle] = useState("");
  const [content, setContent] = useState("");
  const [tagsText, setTagsText] = useState("");
  const [saveStatus, setSaveStatus] = useState<"idle" | "saving" | "saved">("idle");
  const [versions, setVersions] = useState<LibraryVersionMeta[]>([]);
  const [viewingVersion, setViewingVersion] = useState<number | null>(null);
  const [viewingContent, setViewingContent] = useState<string | null>(null);
  const [mermaidSvg, setMermaidSvg] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const [morePage, setMorePage] = useState<"main" | "versions">("main");
  const [tagsModalOpen, setTagsModalOpen] = useState(false);
  const [draftTags, setDraftTags] = useState<string[]>([]);
  const [tagDraftInput, setTagDraftInput] = useState("");
  const moreBtnRef = useRef<HTMLButtonElement>(null);
  const dirtyRef = useRef(false);
  const saveTimerRef = useRef<number | null>(null);
  const itemRef = useRef<LibraryItemDetail | null>(item);
  itemRef.current = item;

  const itemId = item?.id ?? null;
  const itemKind = item?.kind ?? null;
  const itemStateJson = item?.state_json ?? null;

  // Sync local buffer when switching items.
  useEffect(() => {
    if (saveTimerRef.current) {
      window.clearTimeout(saveTimerRef.current);
      saveTimerRef.current = null;
    }
    dirtyRef.current = false;
    setSaveStatus("idle");
    setViewingVersion(null);
    setViewingContent(null);
    const cur = itemRef.current;
    if (!itemId || !cur) {
      setTitle("");
      setContent("");
      setTagsText("");
      setVersions([]);
      setEditing(false);
      return;
    }
    setTitle(cur.title);
    setContent(cur.content);
    setTagsText(cur.tags.join(", "));
    // Default new empty markdown notes into edit mode; non-markdown into preview mode.
    setEditing(cur.kind === "markdown" && cur.content.trim().length === 0);
    void library
      .listVersions(itemId)
      .then(setVersions)
      .catch(() => setVersions([]));
  }, [itemId]);

  // Persist window.oort.saveState / handle window.oort.ask from HTML micro-app iframe.
  useEffect(() => {
    if (!itemId || itemKind !== "html") return;
    const onMsg = (e: MessageEvent) => {
      const d = e.data;
      if (!d || typeof d !== "object") return;
      if (d.type === "oort:canvas:save-state") {
        try {
          const serialized = JSON.stringify(d.data ?? null);
          void library.saveState(itemId, serialized);
        } catch {
          // ignore non-serializable payload
        }
      } else if (d.type === "oort:canvas:ask" && typeof d.prompt === "string" && d.prompt.trim()) {
        const ref = `library:${itemId}`;
        const prompt = d.prompt.trim();
        updateDraft(NEW_DRAFT, (cur) => ({
          text: prompt,
          mentions: cur.mentions.includes(ref) ? cur.mentions : [...cur.mentions, ref],
        }));
        navigate("chat", "new");
      }
    };
    window.addEventListener("message", onMsg);
    return () => window.removeEventListener("message", onMsg);
  }, [itemId, itemKind]);

  const activeContent = viewingContent ?? content;
  const deferredContent = useDeferredValue(activeContent);

  // Render Mermaid diagrams when previewing mermaid items.
  useEffect(() => {
    if (!itemId || itemKind !== "mermaid" || editing) {
      setMermaidSvg(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const m = await loadMermaid();
        const { svg } = await m.render(`lib-mmd-${itemId}-${Date.now()}`, deferredContent);
        if (!cancelled) setMermaidSvg(svg);
      } catch {
        if (!cancelled) setMermaidSvg(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [itemId, itemKind, editing, deferredContent, mode]);

  const flushSave = async (nextTitle: string, nextContent: string, nextTagsText: string) => {
    const cur = itemRef.current;
    if (!cur) return;
    setSaveStatus("saving");
    try {
      const parsedTags = nextTagsText
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const updated = await library.updateItem(cur.id, {
        title: nextTitle.trim() || cur.title,
        content: nextContent,
        tags: parsedTags,
      });
      dirtyRef.current = false;
      setSaveStatus("saved");
      onUpdated(updated);
    } catch (e) {
      setSaveStatus("idle");
      toast(errorText(e), "error");
    }
  };

  const scheduleAutosave = (nextTitle: string, nextContent: string, nextTagsText: string) => {
    dirtyRef.current = true;
    setSaveStatus("idle");
    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void flushSave(nextTitle, nextContent, nextTagsText);
    }, 800);
  };

  const parsedTags = useMemo(
    () =>
      tagsText
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean),
    [tagsText],
  );

  const initialAppState = useMemo(() => {
    if (!itemStateJson) return undefined;
    try {
      return JSON.parse(itemStateJson);
    } catch {
      return undefined;
    }
  }, [itemStateJson]);

  const iframeSrcdoc = useMemo(() => {
    if (itemKind !== "html" && itemKind !== "svg") return null;
    return buildCanvasSrcdoc({
      kind: itemKind,
      content: deferredContent,
      mode,
      tokens: readThemeTokens(mode, theme),
      initialState: initialAppState,
    });
  }, [itemKind, deferredContent, mode, theme, initialAppState]);

  if (!item) {
    return (
      <main className="lib-stage">
        <div className="lib-stage-bar">
          <div className="lib-stage-left">
            <button
              type="button"
              className={`btn-icon sm ${navCollapsed ? "on" : ""}`}
              title={t("lib.toggleNav")}
              aria-label={t("lib.toggleNav")}
              onClick={onToggleNav}
            >
              <SidebarIcon size={14} />
            </button>
          </div>
          <div className="lib-stage-right">
            <button
              type="button"
              className={`btn-icon sm ${maximized ? "on" : ""}`}
              title={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
              aria-label={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
              onClick={onToggleMaximize}
            >
              {maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />}
            </button>
          </div>
        </div>
        <div className="lib-empty">{t("lib.emptyStage")}</div>
      </main>
    );
  }

  const handleTogglePin = async () => {
    try {
      const updated = await library.updateItem(item.id, { pinned: !item.pinned });
      onUpdated(updated);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleSelectVersion = async (ver: number) => {
    if (ver === item.current_version) {
      setViewingVersion(null);
      setViewingContent(null);
      return;
    }
    try {
      const detail = await library.getVersion(item.id, ver);
      setViewingVersion(ver);
      setViewingContent(detail.content);
      setEditing(false);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleRestoreVersion = async (ver: number) => {
    try {
      const restored = await library.restoreVersion(item.id, ver);
      setViewingVersion(null);
      setViewingContent(null);
      setContent(restored.content);
      onUpdated(restored);
      toast(t("lib.restoredToast", { version: ver }));
      const list = await library.listVersions(item.id);
      setVersions(list);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleEditInChat = () => {
    const ref = `library:${item.id}`;
    updateDraft(NEW_DRAFT, (cur) => ({
      mentions: cur.mentions.includes(ref) ? cur.mentions : [...cur.mentions, ref],
    }));
    navigate("chat", "new");
  };

  const openTagsModal = () => {
    setDraftTags(parsedTags);
    setTagDraftInput("");
    setMoreOpen(false);
    setTagsModalOpen(true);
  };

  const commitDraftTag = () => {
    const parts = tagDraftInput
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (parts.length === 0) return;
    setDraftTags((prev) => {
      const next = [...prev];
      for (const p of parts) {
        if (!next.some((x) => x.toLowerCase() === p.toLowerCase())) next.push(p);
      }
      return next;
    });
    setTagDraftInput("");
  };

  const saveTagsModal = async () => {
    const extra = tagDraftInput
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    const merged = [...draftTags];
    for (const p of extra) {
      if (!merged.some((x) => x.toLowerCase() === p.toLowerCase())) merged.push(p);
    }
    const nextTagsText = merged.join(", ");
    setTagsText(nextTagsText);
    setTagsModalOpen(false);
    try {
      const updated = await library.updateItem(item.id, { tags: merged });
      onUpdated(updated);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  const handleDelete = async () => {
    try {
      await library.deleteItem(item.id);
      setConfirmDelete(false);
      onDeleted(item.id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  return (
    <main className="lib-stage">
      <div className="lib-stage-bar">
        <div className="lib-stage-left">
          <button
            type="button"
            className="btn ghost sm lib-mobile-back"
            onClick={onBackMobile}
          >
            <ArrowLeftIcon size={14} />
            <span>{t("lib.backToList")}</span>
          </button>

          <button
            type="button"
            className={`btn-icon sm ${navCollapsed && !maximized ? "on" : ""}`}
            title={t("lib.toggleNav")}
            aria-label={t("lib.toggleNav")}
            onClick={onToggleNav}
          >
            <SidebarIcon size={14} />
          </button>

          <input
            className="lib-title-inline"
            value={title}
            placeholder={t("lib.titlePlaceholder")}
            onChange={(e) => {
              const next = e.target.value;
              setTitle(next);
              scheduleAutosave(next, content, tagsText);
            }}
          />
        </div>

        <div className="lib-stage-right">
          {viewingVersion !== null && viewingVersion !== item.current_version && (
            <div className="lib-ver-pill">
              <span>v{viewingVersion}</span>
              <button
                type="button"
                className="btn primary xs"
                onClick={() => void handleRestoreVersion(viewingVersion)}
              >
                {t("lib.restoreVersion", { version: viewingVersion })}
              </button>
              <button
                type="button"
                className="btn ghost xs"
                onClick={() => {
                  setViewingVersion(null);
                  setViewingContent(null);
                }}
              >
                {t("lib.backToLatest")}
              </button>
            </div>
          )}

          {saveStatus === "saving" && <span className="lib-nav-count">{t("lib.saving")}</span>}
          {saveStatus === "saved" && <span className="lib-nav-count">{t("lib.saved")}</span>}

          <button
            type="button"
            className={`btn ghost sm ${editing ? "active" : ""}`}
            onClick={() => {
              setViewingVersion(null);
              setViewingContent(null);
              setEditing((v) => !v);
            }}
          >
            <PencilIcon size={13} />
            <span>{editing ? t("lib.preview") : t("lib.edit")}</span>
          </button>

          <button
            type="button"
            className="insp-icon"
            title={t("lib.editInChat")}
            aria-label={t("lib.editInChat")}
            onClick={handleEditInChat}
          >
            <ChatBubbleIcon size={14} />
          </button>

          <button
            type="button"
            className={`insp-icon ${item.pinned ? "on" : ""}`}
            title={item.pinned ? t("lib.unpin") : t("lib.pin")}
            aria-label={item.pinned ? t("lib.unpin") : t("lib.pin")}
            onClick={() => void handleTogglePin()}
          >
            <PinIcon size={14} />
          </button>

          <CanvasShare
            sessionId={item.source_session_id ?? ""}
            canvasId={item.id}
            version={viewingVersion ?? item.current_version}
            inline
            kind={item.kind}
            title={item.title}
            content={activeContent}
            disabled={!activeContent.trim()}
          />

          <button
            type="button"
            className={`insp-icon ${maximized ? "on" : ""}`}
            title={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
            aria-label={maximized ? t("lib.restoreLayout") : t("lib.maximize")}
            onClick={onToggleMaximize}
          >
            {maximized ? <MinimizeIcon size={14} /> : <MaximizeIcon size={14} />}
          </button>

          <button
            ref={moreBtnRef}
            type="button"
            className={`insp-icon ${moreOpen ? "on" : ""}`}
            title={t("lib.more")}
            aria-label={t("lib.more")}
            aria-haspopup="menu"
            aria-expanded={moreOpen}
            onClick={() => {
              setMorePage("main");
              setMoreOpen((o) => !o);
            }}
          >
            <MoreIcon size={14} />
          </button>
          <Popover
            anchor={moreBtnRef}
            open={moreOpen}
            onClose={() => {
              setMoreOpen(false);
              setMorePage("main");
            }}
            placement="bottom"
            align="end"
            className="menu-pop"
            role="menu"
          >
            {morePage === "main" ? (
              <div className="menu-list">
                {versions.length > 0 && (
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => setMorePage("versions")}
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
                  onClick={openTagsModal}
                >
                  <span className="menu-item-icon"><PencilIcon size={14} /></span>
                  <span className="menu-item-label">
                    {t("lib.editTags")}
                    {parsedTags.length > 0 ? ` (${parsedTags.length})` : ""}
                  </span>
                </button>
                {!item.parent_id && (
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      setMoreOpen(false);
                      onAddSubpage(item);
                    }}
                  >
                    <span className="menu-item-icon"><PlusIcon size={14} /></span>
                    <span className="menu-item-label">{t("lib.addSubpage")}</span>
                  </button>
                )}
                {item.source_session_id && (
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      setMoreOpen(false);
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
                    setMoreOpen(false);
                    setConfirmDelete(true);
                  }}
                >
                  <span className="menu-item-icon"><TrashIcon size={14} /></span>
                  <span className="menu-item-label">{t("lib.deleteItem")}</span>
                </button>
              </div>
            ) : (
              <div className="menu-list lib-ver-submenu">
                <button
                  type="button"
                  role="menuitem"
                  className="menu-item lib-ver-back"
                  onClick={() => setMorePage("main")}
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
                          setMoreOpen(false);
                          setMorePage("main");
                          void handleSelectVersion(v.version);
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
            )}
          </Popover>
        </div>
      </div>

      <div className="lib-stage-body">
        {editing ? (
          <CodeEditor
            viewKey={`library:${item.id}`}
            path={`${item.title || "note"}.${extForKind(item.kind)}`}
            value={content}
            onChange={(next) => {
              setContent(next);
              scheduleAutosave(title, next, tagsText);
            }}
            onSave={() => void flushSave(title, content, tagsText)}
          />
        ) : item.kind === "markdown" ? (
          <div className="lib-preview-wrap markdown">
            <Markdown text={deferredContent} />
          </div>
        ) : item.kind === "mermaid" ? (
          <div className="lib-svg-preview">
            {mermaidSvg ? (
              <div dangerouslySetInnerHTML={{ __html: mermaidSvg }} />
            ) : (
              <pre>{deferredContent}</pre>
            )}
          </div>
        ) : (
          <iframe
            key={`${item.id}-${viewingVersion ?? item.current_version}`}
            className="lib-iframe"
            sandbox="allow-scripts"
            title={item.title}
            srcDoc={iframeSrcdoc ?? ""}
          />
        )}
      </div>

      {tagsModalOpen && (
        <div
          className="modal-backdrop"
          onClick={() => setTagsModalOpen(false)}
        >
          <div
            className="modal-card lib-tags-modal"
            role="dialog"
            aria-modal="true"
            aria-label={t("lib.editTags")}
            onClick={(e) => e.stopPropagation()}
          >
            <div className="lib-tags-modal-head">
              <h3>{t("lib.editTags")}</h3>
              <button
                type="button"
                className="insp-icon"
                aria-label={t("common.cancel")}
                onClick={() => setTagsModalOpen(false)}
              >
                <XIcon size={14} />
              </button>
            </div>
            <div className="lib-tags-modal-chips">
              {draftTags.map((tag) => (
                <span key={tag} className="lib-tag-chip removable">
                  #{tag}
                  <button
                    type="button"
                    aria-label={t("common.delete")}
                    onClick={() => setDraftTags((prev) => prev.filter((x) => x !== tag))}
                  >
                    <XIcon size={11} />
                  </button>
                </span>
              ))}
            </div>
            <input
              autoFocus
              className="lib-tags-modal-input"
              value={tagDraftInput}
              placeholder={t("lib.addTagPlaceholder")}
              onChange={(e) => setTagDraftInput(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === ",") {
                  e.preventDefault();
                  commitDraftTag();
                } else if (e.key === "Escape") {
                  setTagsModalOpen(false);
                }
              }}
            />
            <div className="lib-tags-modal-foot">
              <button type="button" className="btn ghost sm" onClick={() => setTagsModalOpen(false)}>
                {t("common.cancel")}
              </button>
              <button type="button" className="btn primary sm" onClick={() => void saveTagsModal()}>
                {t("lib.save")}
              </button>
            </div>
          </div>
        </div>
      )}

      {confirmDelete && (
        <ConfirmModal
          title={t("lib.deleteItem")}
          body={t("lib.deleteItemConfirm", { title: item.title })}
          confirmLabel={t("common.delete")}
          cancelLabel={t("common.cancel")}
          danger
          onConfirm={() => void handleDelete()}
          onClose={() => setConfirmDelete(false)}
        />
      )}
    </main>
  );
}

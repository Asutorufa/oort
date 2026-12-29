import { AnimatePresence, motion } from "motion/react";
import { useCallback, useDeferredValue, useEffect, useId, useMemo, useRef, useState, type Ref } from "react";
import {
  errorText,
  library,
  type LibraryItemDetail,
  type LibraryTree,
  type LibraryVersionMeta,
} from "../../api";
import {
  ArrowLeftIcon,
  ChatBubbleIcon,
  CheckIcon,
  ChevronRightIcon,
  FolderIcon,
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
import { ConfirmModal, Modal } from "../../components/common";
import { useToast } from "../../components/common/Toast";
import { CanvasShare } from "../../components/share/CanvasShare";
import { Popover, SegmentedControl, SlideSwap } from "../../components/ui";
import { CodeEditor } from "../../components/workspace/workbench/CodeEditor";
import { navigate } from "../../hooks/useHashRoute";
import { useT } from "../../i18n";
import { NEW_DRAFT, updateDraft } from "../../lib/drafts";
import { loadMermaid } from "../../lib/mermaid";
import { fade } from "../../lib/motion";
import { slidePane } from "../../lib/paneSlide";
import { token, useTheme, type ThemeName } from "../../theme/ThemeProvider";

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

interface PendingEdit {
  id: string;
  fallbackTitle: string;
  title: string;
  content: string;
  tagsText: string;
}

interface Props {
  stageRef?: Ref<HTMLElement>;
  item: LibraryItemDetail | null;
  tree: LibraryTree | null;
  navCollapsed: boolean;
  maximized: boolean;
  onToggleNav: () => void;
  onToggleMaximize: () => void;
  onUpdated: (detail: LibraryItemDetail) => void;
  onDeleted: (id: string) => void;
  onMoveItem: (id: string, sectionId: string, sectionLabel: string) => void;
  onAddSubpage: (parent: LibraryItemDetail) => void;
  onBackMobile: () => void;
}

export function LibraryStage({
  stageRef,
  item,
  tree,
  navCollapsed,
  maximized,
  onToggleNav,
  onToggleMaximize,
  onUpdated,
  onDeleted,
  onMoveItem,
  onAddSubpage,
  onBackMobile,
}: Props) {
  const t = useT();
  const toast = useToast();
  const reactId = useId().replace(/:/g, "");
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
  const [mermaidError, setMermaidError] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [moreOpen, setMoreOpen] = useState(false);
  const [morePage, setMorePage] = useState<"main" | "versions" | "move-notebooks" | "move-sections">("main");
  const [moveNotebookId, setMoveNotebookId] = useState<string | null>(null);
  const [tagsModalOpen, setTagsModalOpen] = useState(false);
  const [draftTags, setDraftTags] = useState<string[]>([]);
  const [tagDraftInput, setTagDraftInput] = useState("");
  const moreBtnRef = useRef<HTMLButtonElement>(null);
  const stageBodyRef = useRef<HTMLDivElement>(null);
  const pendingRef = useRef<PendingEdit | null>(null);
  const saveTimerRef = useRef<number | null>(null);
  const itemRef = useRef<LibraryItemDetail | null>(item);
  itemRef.current = item;

  const itemId = item?.id ?? null;
  const itemKind = item?.kind ?? null;
  const itemStateJson = item?.state_json ?? null;
  const themeTokens = useMemo(() => readThemeTokens(mode, theme), [mode, theme]);

  const flushPending = useCallback(
    async (explicit?: PendingEdit) => {
      if (saveTimerRef.current) {
        window.clearTimeout(saveTimerRef.current);
        saveTimerRef.current = null;
      }
      const target = explicit ?? pendingRef.current;
      pendingRef.current = null;
      if (!target) return;
      const isCurrent = itemRef.current?.id === target.id;
      if (isCurrent) setSaveStatus("saving");
      try {
        const parsedTags = target.tagsText
          .split(",")
          .map((s) => s.trim())
          .filter(Boolean);
        const updated = await library.updateItem(target.id, {
          title: target.title.trim() || target.fallbackTitle,
          content: target.content,
          tags: parsedTags,
        });
        if (itemRef.current?.id === target.id) {
          setSaveStatus("saved");
          onUpdated(updated);
        }
      } catch (e) {
        if (itemRef.current?.id === target.id) setSaveStatus("idle");
        toast(errorText(e), "error");
      }
    },
    [onUpdated, toast],
  );

  // Flush any pending unsaved edit when switching items or unmounting so no keystrokes are lost.
  useEffect(() => {
    return () => {
      if (pendingRef.current) void flushPending();
    };
  }, [itemId, flushPending]);

  // Sync local buffer when switching items.
  useEffect(() => {
    setSaveStatus("idle");
    setViewingVersion(null);
    setViewingContent(null);
    setMoreOpen(false);
    setMorePage("main");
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

  // Compile Mermaid diagrams with Oort's theme tokens (matching CanvasPane).
  useEffect(() => {
    if (!itemId || itemKind !== "mermaid" || editing || !deferredContent.trim()) {
      setMermaidSvg(null);
      setMermaidError(null);
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const m = await loadMermaid();
        if (cancelled) return;
        m.initialize({
          startOnLoad: false,
          securityLevel: "strict",
          suppressErrorRendering: true,
          theme: "base",
          themeVariables: {
            background: themeTokens.bg,
            edgeLabelBackground: themeTokens.bg,
            darkMode: mode === "dark",
            primaryColor: themeTokens.surface,
            primaryTextColor: themeTokens.text,
            primaryBorderColor: themeTokens.border,
            lineColor: themeTokens.textMuted,
            textColor: themeTokens.text,
            mainBkg: themeTokens.surface,
            nodeBorder: themeTokens.border,
            activeTaskBkgColor: themeTokens.accent,
            activeTaskBorderColor: themeTokens.accent,
          },
        });
        await m.parse(deferredContent);
        const { svg } = await m.render(`lib_mmd_${reactId}_${Date.now()}`, deferredContent);
        if (!cancelled) {
          setMermaidSvg(svg);
          setMermaidError(null);
        }
      } catch (e) {
        if (!cancelled) {
          setMermaidSvg(null);
          setMermaidError(errorText(e));
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [itemId, itemKind, editing, deferredContent, mode, themeTokens, reactId]);

  const scheduleAutosave = (nextTitle: string, nextContent: string, nextTagsText: string) => {
    const cur = itemRef.current;
    if (!cur) return;
    pendingRef.current = {
      id: cur.id,
      fallbackTitle: cur.title,
      title: nextTitle,
      content: nextContent,
      tagsText: nextTagsText,
    };
    setSaveStatus("idle");
    if (saveTimerRef.current) window.clearTimeout(saveTimerRef.current);
    saveTimerRef.current = window.setTimeout(() => {
      saveTimerRef.current = null;
      void flushPending();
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
    if (itemKind !== "html" && itemKind !== "svg" && itemKind !== "mermaid") return null;
    return buildCanvasSrcdoc({
      kind: itemKind,
      content: deferredContent,
      mode,
      tokens: themeTokens,
      initialState: initialAppState,
      mermaidSvg: itemKind === "mermaid" ? mermaidSvg : null,
      mermaidError: itemKind === "mermaid" ? mermaidError : null,
    });
  }, [itemKind, deferredContent, mode, themeTokens, initialAppState, mermaidSvg, mermaidError]);

  if (!item) {
    return (
      <main ref={stageRef} className="lib-stage">
        <div className="lib-stage-bar">
          <div className="lib-stage-left">
            <button
              type="button"
              className={`insp-icon ${navCollapsed ? "on" : ""}`}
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
              className={`insp-icon ${maximized ? "on" : ""}`}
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
    const prevVer = viewingVersion ?? item.current_version;
    if (ver === prevVer) return;
    const side = ver > prevVer ? "above" : "below";
    if (ver === item.current_version) {
      slidePane({
        pane: () => stageBodyRef.current,
        side: () => side,
        back: "--bg-canvas",
        change: () => {
          setViewingVersion(null);
          setViewingContent(null);
        },
      });
      return;
    }
    try {
      const detail = await library.getVersion(item.id, ver);
      slidePane({
        pane: () => stageBodyRef.current,
        side: () => side,
        back: "--bg-canvas",
        change: () => {
          setViewingVersion(ver);
          setViewingContent(detail.content);
          setEditing(false);
        },
      });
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
    setMorePage("main");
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
      pendingRef.current = null;
      await library.deleteItem(item.id);
      setConfirmDelete(false);
      onDeleted(item.id);
    } catch (e) {
      toast(errorText(e), "error");
    }
  };

  return (
    <main ref={stageRef} className="lib-stage">
      <div className="lib-stage-bar">
        <div className="lib-stage-left">
          <button
            type="button"
            className="insp-icon lib-mobile-back"
            title={t("lib.backToList")}
            aria-label={t("lib.backToList")}
            onClick={onBackMobile}
          >
            <ArrowLeftIcon size={16} />
          </button>

          <button
            type="button"
            className={`insp-icon lib-desktop-only ${navCollapsed && !maximized ? "on" : ""}`}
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
          <AnimatePresence>
            {viewingVersion !== null && viewingVersion !== item.current_version && (
              <motion.div
                key="ver-pill"
                className="lib-ver-pill"
                initial={{ opacity: 0, scale: 0.96 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={{ opacity: 0, scale: 0.96 }}
                transition={fade}
              >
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
                    slidePane({
                      pane: () => stageBodyRef.current,
                      side: () => "above",
                      back: "--bg-canvas",
                      change: () => {
                        setViewingVersion(null);
                        setViewingContent(null);
                      },
                    });
                  }}
                >
                  {t("lib.backToLatest")}
                </button>
              </motion.div>
            )}
          </AnimatePresence>

          {saveStatus === "saving" && <span className="lib-nav-count lib-desktop-only">{t("lib.saving")}</span>}
          {saveStatus === "saved" && <span className="lib-nav-count lib-desktop-only">{t("lib.saved")}</span>}

          <SegmentedControl<"preview" | "edit">
            value={editing ? "edit" : "preview"}
            options={[
              { value: "preview", label: t("lib.preview") },
              { value: "edit", label: t("lib.edit") },
            ]}
            onChange={(modeVal) => {
              const nextEditing = modeVal === "edit";
              if (nextEditing === editing) return;
              slidePane({
                pane: () => stageBodyRef.current,
                side: () => (nextEditing ? "right" : "left"),
                back: "--bg-canvas",
                change: () => {
                  if (nextEditing) {
                    setViewingVersion(null);
                    setViewingContent(null);
                  }
                  setEditing(nextEditing);
                },
              });
            }}
            ariaLabel={t("lib.edit")}
          />

          <button
            type="button"
            className="insp-icon lib-desktop-only"
            title={t("lib.editInChat")}
            aria-label={t("lib.editInChat")}
            onClick={handleEditInChat}
          >
            <ChatBubbleIcon size={14} />
          </button>

          <button
            type="button"
            className={`insp-icon lib-desktop-only ${item.pinned ? "on" : ""}`}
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
            className={`insp-icon lib-desktop-only ${maximized ? "on" : ""}`}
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
              setMoveNotebookId(null);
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
              setMoveNotebookId(null);
            }}
            placement="bottom"
            align="end"
            className="menu-pop lib-slide-pop"
            role="menu"
          >
            <SlideSwap
              id={`${morePage}:${moveNotebookId ?? ""}`}
              at={morePage === "move-sections" ? 2 : morePage === "main" ? 0 : 1}
            >
              {morePage === "main" ? (
                <div className="menu-list">
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item lib-mobile-only"
                    onClick={() => {
                      setMoreOpen(false);
                      handleEditInChat();
                    }}
                  >
                    <span className="menu-item-icon"><ChatBubbleIcon size={14} /></span>
                    <span className="menu-item-label">{t("lib.editInChat")}</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item lib-mobile-only"
                    onClick={() => {
                      setMoreOpen(false);
                      void handleTogglePin();
                    }}
                  >
                    <span className="menu-item-icon"><PinIcon size={14} /></span>
                    <span className="menu-item-label">{item.pinned ? t("lib.unpin") : t("lib.pin")}</span>
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item"
                    onClick={() => {
                      setMoveNotebookId(null);
                      setMorePage("move-notebooks");
                    }}
                  >
                    <span className="menu-item-icon"><FolderIcon size={14} /></span>
                    <span className="menu-item-label">{t("lib.moveTo")}</span>
                    <ChevronRightIcon size={13} />
                  </button>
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
              ) : morePage === "versions" ? (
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
              ) : morePage === "move-notebooks" ? (
                <div className="menu-list lib-ver-submenu">
                  <button
                    type="button"
                    role="menuitem"
                    className="menu-item lib-ver-back"
                    onClick={() => setMorePage("main")}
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
                            onMoveItem(item.id, only.id, nb.is_inbox ? nb.name : `${nb.name} / ${only.name}`);
                            setMoreOpen(false);
                            setMorePage("main");
                          } else {
                            setMoveNotebookId(nb.id);
                            setMorePage("move-sections");
                          }
                        }}
                      >
                        <span className="lib-sec-dot" style={{ background: nb.color || "var(--accent)" }} />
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
                          setMorePage("move-notebooks");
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
                              onMoveItem(item.id, sec.id, `${nb?.name ?? ""} / ${sec.name}`);
                              setMoreOpen(false);
                              setMorePage("main");
                              setMoveNotebookId(null);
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
        </div>
      </div>

      <div ref={stageBodyRef} className="lib-stage-body">
        {editing ? (
          <CodeEditor
            viewKey={`library:${item.id}`}
            path={`${item.title || "note"}.${extForKind(item.kind)}`}
            value={content}
            onChange={(next) => {
              setContent(next);
              scheduleAutosave(title, next, tagsText);
            }}
            onSave={() =>
              void flushPending({
                id: item.id,
                fallbackTitle: item.title,
                title,
                content,
                tagsText,
              })
            }
          />
        ) : item.kind === "markdown" ? (
          <div className="lib-preview-wrap markdown">
            <Markdown text={deferredContent} />
          </div>
        ) : (
          <iframe
            key={`${item.id}-${viewingVersion ?? item.current_version}-${mode}-${theme}`}
            className="lib-iframe"
            sandbox="allow-scripts"
            title={item.title}
            srcDoc={iframeSrcdoc ?? ""}
          />
        )}
      </div>

      <AnimatePresence>
        {tagsModalOpen && (
          <Modal
            key="tags-modal"
            title={t("lib.editTags")}
            size="sm"
            onClose={() => setTagsModalOpen(false)}
          >
            <div className="lib-tags-modal-body">
              {draftTags.length > 0 && (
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
              )}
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
                  }
                }}
              />
              <div className="modal-actions">
                <button type="button" className="btn ghost" onClick={() => setTagsModalOpen(false)}>
                  {t("common.cancel")}
                </button>
                <button type="button" className="btn primary" onClick={() => void saveTagsModal()}>
                  {t("lib.save")}
                </button>
              </div>
            </div>
          </Modal>
        )}

        {confirmDelete && (
          <ConfirmModal
            key="delete-item"
            title={t("lib.deleteItem")}
            body={t("lib.deleteItemConfirm", { title: item.title })}
            confirmLabel={t("common.delete")}
            cancelLabel={t("common.cancel")}
            danger
            onConfirm={() => void handleDelete()}
            onClose={() => setConfirmDelete(false)}
          />
        )}
      </AnimatePresence>
    </main>
  );
}

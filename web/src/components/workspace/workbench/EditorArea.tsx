import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { DefinitionLocation, EtagConflictPayload } from "../../../api/workspaceWorkbench";
import { useT } from "../../../i18n";
import { ArrowLeftIcon, ArrowRightIcon, EyeIcon, SearchIcon, Spinner, XIcon } from "../../../brand/Icons";
import { ImageZoomControls, useImageZoom } from "../../common/useImageZoom";
import { collapse, fade, instantCollapse } from "../../../lib/motion";
import { useTabDrag } from "../../../lib/useTabDrag";
import { CodeEditor, type CodeEditorHandle, type EditorSelectionRange, type GotoDefinitionRequest } from "./CodeEditor";
import { formatBytes, languageLabelFor } from "./diffUtils";
import { FileNodeIcon } from "./treeIcons";

export interface OpenEditorTab {
  key: string;
  root: string;
  worktreeId?: string;
  path: string;
  content: string;
  savedContent: string;
  etag: string;
  sizeBytes: number;
  isBinary: boolean;
  truncated: boolean;
  readOnly: boolean;
  imageDataUrl?: string;
  conflict?: EtagConflictPayload | null;
  /** True when an inactive clean tab's body was evicted to bound memory; reloaded on select. */
  evicted?: boolean;
  lastUsedAt?: number;
}

interface EditorAreaProps {
  tabs: OpenEditorTab[];
  activeKey: string | null;
  saving: boolean;
  onSelectTab: (key: string) => void;
  onCloseTab: (key: string) => void;
  onReorderTab?: (key: string, toIndex: number) => void;
  onChangeContent: (key: string, next: string) => void;
  onSave: (key: string, forceOverwrite?: boolean) => void;
  onReload: (key: string) => void;
  onCompareDiff: (tab: OpenEditorTab) => void;
  onQuoteSelection: (tab: OpenEditorTab, sel: EditorSelectionRange) => void;
  onGotoDefinition?: (tab: OpenEditorTab, req: GotoDefinitionRequest) => void;
  definitions?: { items: DefinitionLocation[]; anchorLine: number } | null;
  onPickDefinition?: (loc: DefinitionLocation) => void;
  onDismissDefinitions?: () => void;
  resolvingDef?: boolean;
  canNavBack?: boolean;
  canNavForward?: boolean;
  onNavBack?: () => void;
  onNavForward?: () => void;
  jumpRequest?: { tabKey: string; line: number; col: number; seq: number } | null;
  /** Rendered at the start of the tab bar (e.g. the "expand file list" button). */
  leading?: ReactNode;
}

export function EditorArea({
  tabs,
  activeKey,
  saving,
  onSelectTab,
  onCloseTab,
  onReorderTab,
  onChangeContent,
  onSave,
  onReload,
  onCompareDiff,
  onQuoteSelection,
  onGotoDefinition,
  definitions,
  onPickDefinition,
  onDismissDefinitions,
  resolvingDef = false,
  canNavBack = false,
  canNavForward = false,
  onNavBack,
  onNavForward,
  jumpRequest,
  leading,
}: EditorAreaProps) {
  const t = useT();
  const reduced = useReducedMotion();
  const bannerCollapse = reduced ? instantCollapse : collapse;
  const cmRef = useRef<CodeEditorHandle>(null);
  const tabsRef = useRef<HTMLDivElement>(null);
  const [cursor, setCursor] = useState({ line: 1, col: 1 });
  const [mdPreview, setMdPreview] = useState(false);

  const active = tabs.find((tab) => tab.key === activeKey) ?? null;
  const activeTabKey = active?.key ?? null;
  const tabIds = useMemo(() => tabs.map((tab) => tab.key), [tabs]);
  const { dragging, tabProps } = useTabDrag(
    tabIds,
    (id, to) => onReorderTab?.(id, to),
    ".wb-tab-close",
  );
  const imgZoom = useImageZoom(activeTabKey ?? "");
  const [imgDim, setImgDim] = useState<string | null>(null);

  useEffect(() => {
    setImgDim(null);
  }, [activeTabKey]);

  useEffect(() => {
    const el = tabsRef.current?.querySelector<HTMLElement>(".wb-tab.active");
    el?.scrollIntoView({ inline: "nearest", block: "nearest" });
  }, [activeTabKey]);

  useEffect(() => {
    if (!jumpRequest || jumpRequest.tabKey !== activeTabKey) return;
    const id = requestAnimationFrame(() => {
      cmRef.current?.jumpToLine(jumpRequest.line, jumpRequest.col);
    });
    return () => cancelAnimationFrame(id);
  }, [jumpRequest, activeTabKey]);

  if (!active) {
    return (
      <div className="wb-editor-area">
        {leading && <div className="wb-tab-bar">{leading}</div>}
        <div className="wb-editor-empty">{t("wb.noFileOpen")}</div>
      </div>
    );
  }

  const isDirty = active.content !== active.savedContent;
  const isMarkdown = active.path.toLowerCase().endsWith(".md") || active.path.toLowerCase().endsWith(".markdown");

  return (
    <div className="wb-editor-area">
      <div className="wb-tab-bar">
        {leading && <div className="wb-tab-leading">{leading}</div>}
        <div
          ref={tabsRef}
          className="wb-tabs"
          onWheel={(e) => {
            if (e.deltaY !== 0 && Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
              e.currentTarget.scrollLeft += e.deltaY;
            }
          }}
        >
          {tabs.map((tab) => {
            const dirty = tab.content !== tab.savedContent;
            const fileName = tab.path.split("/").pop() ?? tab.path;
            const isActive = tab.key === active.key;
            return (
              <div
                key={tab.key}
                {...(onReorderTab ? tabProps(tab.key) : undefined)}
                className={`wb-tab ${isActive ? "active" : ""} ${dirty ? "is-dirty" : ""} ${dragging === tab.key ? "dragging" : ""}`}
                title={tab.path}
                onAuxClick={(e) => {
                  if (e.button === 1) {
                    e.preventDefault();
                    onCloseTab(tab.key);
                  }
                }}
              >
                <button type="button" className="wb-tab-btn mono" onClick={() => onSelectTab(tab.key)}>
                  <FileNodeIcon name={fileName} />
                  <span className="wb-tab-label">{fileName}</span>
                </button>
                <button
                  type="button"
                  className="wb-tab-close"
                  aria-label="Close tab"
                  onClick={() => onCloseTab(tab.key)}
                >
                  {dirty && <span className="wb-dirty-dot" title={t("wb.unsaved")} />}
                  <span className="wb-tab-close-x" aria-hidden="true">
                    <XIcon size={12} />
                  </span>
                </button>
              </div>
            );
          })}
        </div>
        <div className="wb-editor-actions">
          <AnimatePresence initial={false}>
            {!active.readOnly && !active.isBinary && (isDirty || saving) && (
              <motion.button
                key="save"
                type="button"
                className="wb-tab-save-btn"
                disabled={!isDirty || saving}
                title={t("wb.save")}
                onClick={() => onSave(active.key)}
                initial={reduced ? false : { opacity: 0, scale: 0.94 }}
                animate={{ opacity: 1, scale: 1 }}
                exit={reduced ? undefined : { opacity: 0, scale: 0.94 }}
                transition={reduced ? { duration: 0 } : { duration: 0.14 }}
              >
                {saving && <Spinner size={11} />}
                <span>{saving ? t("wb.saving") : t("wb.save")}</span>
              </motion.button>
            )}
          </AnimatePresence>
          {isMarkdown && !active.isBinary && (
            <button
              type="button"
              className={`wb-icon-btn ${mdPreview ? "active" : ""}`}
              title={mdPreview ? t("wb.code") : t("wb.preview")}
              aria-label={mdPreview ? t("wb.code") : t("wb.preview")}
              aria-pressed={mdPreview}
              onClick={() => setMdPreview((v) => !v)}
            >
              <EyeIcon size={14} />
            </button>
          )}
          {(canNavBack || canNavForward) && (
            <>
              <button
                type="button"
                className="wb-icon-btn"
                disabled={!canNavBack}
                title={t("wb.navBack")}
                aria-label={t("wb.navBack")}
                onClick={onNavBack}
              >
                <ArrowLeftIcon size={13} />
              </button>
              <button
                type="button"
                className="wb-icon-btn"
                disabled={!canNavForward}
                title={t("wb.navForward")}
                aria-label={t("wb.navForward")}
                onClick={onNavForward}
              >
                <ArrowRightIcon size={13} />
              </button>
            </>
          )}
          {resolvingDef && <Spinner size={12} />}
          {!active.isBinary && !mdPreview && (
            <button
              type="button"
              className="wb-icon-btn"
              title={t("wb.find")}
              aria-label={t("wb.find")}
              onClick={() => cmRef.current?.openSearch()}
            >
              <SearchIcon size={14} />
            </button>
          )}
        </div>
      </div>

      <AnimatePresence initial={false}>
        {active.conflict && (
          <motion.div
            key="conflict"
            className="wb-conflict-banner"
            variants={bannerCollapse}
            initial="closed"
            animate="open"
            exit="closed"
            style={{ overflow: "hidden" }}
          >
            <span className="wb-conflict-msg">
              {t("wb.etagConflict", { etag: active.conflict.current_etag.slice(0, 7) })}
            </span>
            <div className="wb-conflict-actions">
              <button type="button" className="wb-btn-outline" onClick={() => onReload(active.key)}>
                {t("wb.reload")}
              </button>
              <button type="button" className="wb-btn-outline" onClick={() => onCompareDiff(active)}>
                {t("wb.compareDiff")}
              </button>
              <button type="button" className="wb-btn-primary" onClick={() => onSave(active.key, true)}>
                {t("wb.overwrite")}
              </button>
            </div>
          </motion.div>
        )}
      </AnimatePresence>

      <AnimatePresence initial={false}>
        {active.truncated && (
          <motion.div
            key="truncated"
            className="wb-info-banner"
            variants={bannerCollapse}
            initial="closed"
            animate="open"
            exit="closed"
            style={{ overflow: "hidden" }}
          >
            {t("wb.truncatedNotice")}
          </motion.div>
        )}
      </AnimatePresence>

      <motion.div
        key={`${active.key}:${mdPreview ? "md" : "code"}`}
        className="wb-editor-body"
        initial={reduced ? false : { opacity: 0, y: 3 }}
        animate={{ opacity: 1, y: 0 }}
        transition={reduced ? { duration: 0 } : fade}
      >
        {active.imageDataUrl && active.isBinary ? (
          <div
            ref={imgZoom.stageRef}
            className={`wb-image-preview ${imgZoom.scale > 1 ? "is-zoomed" : ""} ${imgZoom.dragging ? "is-dragging" : ""}`}
            onDoubleClick={imgZoom.toggleDoubleClick}
            onPointerDown={imgZoom.onPointerDown}
            onPointerMove={imgZoom.onPointerMove}
            onPointerUp={imgZoom.onPointerUp}
            onPointerCancel={imgZoom.onPointerCancel}
          >
            <img
              src={active.imageDataUrl}
              alt={active.path}
              draggable={false}
              style={imgZoom.imgStyle}
              onLoad={(e) => setImgDim(`${e.currentTarget.naturalWidth} × ${e.currentTarget.naturalHeight}`)}
            />
            <div className="wb-image-toolbar" onPointerDown={(e) => e.stopPropagation()} onDoubleClick={(e) => e.stopPropagation()}>
              {imgDim && <span className="wb-image-dim mono">{imgDim}</span>}
              <ImageZoomControls
                scale={imgZoom.scale}
                canZoomIn={imgZoom.canZoomIn}
                canZoomOut={imgZoom.canZoomOut}
                onZoomIn={imgZoom.zoomIn}
                onZoomOut={imgZoom.zoomOut}
                onReset={imgZoom.reset}
              />
            </div>
          </div>
        ) : active.isBinary ? (
          <div className="wb-editor-empty">{t("wb.binaryNotice")}</div>
        ) : mdPreview && isMarkdown ? (
          <div className="wb-md-preview md">
            <ReactMarkdown remarkPlugins={[remarkGfm]}>{active.content}</ReactMarkdown>
          </div>
        ) : (
          <CodeEditor
            ref={cmRef}
            viewKey={active.key}
            path={active.path}
            value={active.content}
            readOnly={active.readOnly}
            onChange={(next) => onChangeContent(active.key, next)}
            onSave={() => {
              if (!active.readOnly && isDirty) onSave(active.key);
            }}
            onCursorChange={setCursor}
            onQuoteSelection={(sel) => onQuoteSelection(active, sel)}
            onGotoDefinition={onGotoDefinition ? (req) => onGotoDefinition(active, req) : undefined}
            onNavBack={canNavBack ? onNavBack : undefined}
            onNavForward={canNavForward ? onNavForward : undefined}
            definitions={definitions}
            onPickDefinition={onPickDefinition}
            onDismissDefinitions={onDismissDefinitions}
          />
        )}
      </motion.div>

      <footer className="wb-editor-footer mono">
        <span>
          {languageLabelFor(active.path)} · UTF-8{active.readOnly ? ` · ${t("wb.readOnly")}` : ""}
        </span>
        <span>
          Ln {cursor.line}, Col {cursor.col} · {formatBytes(active.sizeBytes)}
        </span>
      </footer>
    </div>
  );
}

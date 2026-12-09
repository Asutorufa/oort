import { AnimatePresence, motion, useReducedMotion } from "motion/react";
import { useEffect, useRef, useState, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import remarkGfm from "remark-gfm";
import type { EtagConflictPayload } from "../../../api/workspaceWorkbench";
import { useT } from "../../../i18n";
import { collapse, fade, instantCollapse } from "../../../lib/motion";
import { CodeEditor, type CodeEditorHandle, type EditorSelectionRange } from "./CodeEditor";
import { formatBytes, languageLabelFor } from "./diffUtils";

export interface OpenEditorTab {
  key: string;
  root: string;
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
}

interface EditorAreaProps {
  tabs: OpenEditorTab[];
  activeKey: string | null;
  saving: boolean;
  onSelectTab: (key: string) => void;
  onCloseTab: (key: string) => void;
  onChangeContent: (key: string, next: string) => void;
  onSave: (key: string, forceOverwrite?: boolean) => void;
  onReload: (key: string) => void;
  onCompareDiff: (tab: OpenEditorTab) => void;
  onQuoteSelection: (tab: OpenEditorTab, sel: EditorSelectionRange) => void;
  /** Rendered at the start of the tab bar (e.g. the "expand file list" button). */
  leading?: ReactNode;
}

export function EditorArea({
  tabs,
  activeKey,
  saving,
  onSelectTab,
  onCloseTab,
  onChangeContent,
  onSave,
  onReload,
  onCompareDiff,
  onQuoteSelection,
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

  useEffect(() => {
    const el = tabsRef.current?.querySelector<HTMLElement>(".wb-tab.active");
    el?.scrollIntoView({ inline: "nearest", block: "nearest" });
  }, [activeTabKey]);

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
        {leading}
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
            return (
              <div
                key={tab.key}
                className={`wb-tab ${tab.key === active.key ? "active" : ""}`}
                title={tab.path}
              >
                <button type="button" className="wb-tab-btn mono" onClick={() => onSelectTab(tab.key)}>
                  <span>{fileName}</span>
                  {dirty && <span className="wb-dirty-dot" title={t("wb.unsaved")} />}
                </button>
                <button
                  type="button"
                  className="wb-tab-close"
                  aria-label="Close tab"
                  onClick={() => onCloseTab(tab.key)}
                >
                  ×
                </button>
              </div>
            );
          })}
        </div>
        <div className="wb-editor-actions">
          {isMarkdown && !active.isBinary && (
            <button
              type="button"
              className="wb-btn-outline"
              onClick={() => setMdPreview((v) => !v)}
            >
              {mdPreview ? t("wb.code") : t("wb.preview")}
            </button>
          )}
          {!active.isBinary && !mdPreview && (
            <button
              type="button"
              className="wb-btn-outline"
              onClick={() => cmRef.current?.openSearch()}
            >
              {t("wb.find")}
            </button>
          )}
          {!active.readOnly && !active.isBinary && (
            <button
              type="button"
              className="wb-btn-primary"
              disabled={!isDirty || saving}
              onClick={() => onSave(active.key)}
            >
              {saving ? t("wb.saving") : t("wb.save")}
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
          <div className="wb-image-preview">
            <img src={active.imageDataUrl} alt={active.path} />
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
            path={active.path}
            value={active.content}
            readOnly={active.readOnly}
            onChange={(next) => onChangeContent(active.key, next)}
            onSave={() => {
              if (!active.readOnly && isDirty) onSave(active.key);
            }}
            onCursorChange={setCursor}
            onQuoteSelection={(sel) => onQuoteSelection(active, sel)}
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
